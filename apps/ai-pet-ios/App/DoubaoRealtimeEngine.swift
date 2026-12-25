import AVFoundation
import Combine
import Foundation
import MediaPlayer
import SwiftUI
import AIPetCore

// AVAudioConverter pulls synchronously from the tap. Atomically vend its buffer only once.
private final class PCMInput: @unchecked Sendable {
    private let lock = NSLock()
    private var buffer: AVAudioPCMBuffer?
    init(_ input: AVAudioPCMBuffer) { buffer = input }
    func take() -> AVAudioPCMBuffer? {
        lock.lock()
        defer { lock.unlock() }
        defer { buffer = nil }
        return buffer
    }
}

private final class AudioObservers {
    var tokens: [NSObjectProtocol] = []
    var commands: [(MPRemoteCommand, Any)] = []
    deinit {
        for token in tokens { NotificationCenter.default.removeObserver(token) }
        for (command, token) in commands { command.removeTarget(token) }
    }
}

/// Full-duplex background-capable native iOS realtime voice engine connecting to the
/// brand-configured realtime gateway (`BrandConfig.shared.realtimeWSURL`).
///
/// - Audio I/O: AVAudioSession(.playAndRecord, mode: .voiceChat) with hardware VPIO echo cancellation.
/// - Background/Lock: Survives app switch and screen lock while call is active (`UIBackgroundModes: audio`).
/// - Protocol/Barge-in/Billing Guardrails/Tool Routing: Driven by shared Rust core (`kw_realtime_*`).
/// - Dual-Mode Mutual Exclusion: Coordinated through `VoiceArbiter.shared`.
@MainActor
final class DoubaoRealtimeEngine: ObservableObject {
    struct TranscriptEntry: Identifiable, Equatable {
        let id = UUID()
        let isUser: Bool
        let text: String
        let roundID: Int
    }

    let phoneScreen = PhoneScreen()
    private var screenID: UUID?
    private var screenTurn = UUID()
    private var screenTask: Task<Void, Never>?

    private func supersedeScreenTurn() {
        guard screenID != nil else { return }
        screenTurn = UUID()
        screenTask?.cancel()
        screenTask = nil
        phoneScreen.cancelObservation()
    }
    @Published var state: String = "idle"
    @Published var isActive: Bool = false
    @Published var isMuted: Bool = false {
        didSet {
            if oldValue != isMuted {
                if isMuted {
                    supersedeScreenTurn()
                } else if screenID == phoneScreen.generation {
                    phoneScreen.voiceDidUnmute()
                }
                muteChangedAt = mach_absolute_time()
                resetUplink()
                bargeInSpeechFrames = 0
                updateCaptureLimits()
                onMuteChanged?(isMuted)
            }
        }
    }
    @Published var isPaused: Bool = false {
        didSet {
            if oldValue != isPaused { updateCaptureLimits() }
        }
    }
    @Published var statusLine: String = "点击开始实时语音通话（支持锁屏与切后台持续对话）"
    @Published var liveUserSubtitle: String = ""
    @Published var liveAssistantSubtitle: String = ""
    @Published var transcript: [TranscriptEntry] = []
    @Published var audioLevel: Double = 0
    @Published var outputLevel: Double = 0
    @Published var voiceID: String = BrandConfig.shared.realtimeDefaultVoice
    @Published var pendingMacApprovalNotice: String = ""

    /// Optional callback bridging realtime Function Calling requests to paired Mac (`mobile-relay`).
    @Published private(set) var connecting = false
    @Published private(set) var ready = false
    /// Protocol readiness survives a pause. Capture readiness belongs to one installed tap.
    @Published private(set) var captureReady = false
    private var captureID = UUID()
    private var captureDeadline: Task<Void, Never>?
    private var configurationObserver: AnyCancellable?
    private var muteChangedAt: UInt64 = 0
    private var ownsAudioSession = false
    @Published private(set) var needsReconnect = false
    private var connection = UUID()
    private var writeTail: Task<Void, Never>?
    private var liveAssistantRound: Int?
    private var finalItems: Set<String> = []
    private var startMuted = false
    private var deadline: Task<Void, Never>?
    var onCaptureEnded: (() -> Void)?
    var onMediaStop: (() -> Void)?
    var onMuteChanged: ((Bool) -> Void)?
    var onExecuteMacTool: (@MainActor (_ name: String, _ arguments: [String: Any]) async -> [String: Any])?

    private let arbiterOwnerID = "ios-realtime-\(UUID().uuidString)"
    private var authProvider: any RealtimeAuthProvider = KeepworkAuthBridge.activeRealtimeProvider()
    private var rustHandle: UInt64 = 0
    private var webSocketTask: URLSessionWebSocketTask?
    private var wsSession: URLSession?
    private var receiveTask: Task<Void, Never>?
    private var idleWatchdogTask: Task<Void, Never>?
    private var callLimits: RealtimeCallLimits?
    private var activeTicket: KeepworkAuthBridge.VoiceTicket?
    private var activeToken: String = ""
    private var lastVoiceActivityUptime: TimeInterval = 0

    private var audioEngine: AVAudioEngine?
    private var playerNode: AVAudioPlayerNode?
    private var playbackFormat: AVAudioFormat?
    private var captureConverter: AVAudioConverter?
    private var uplinkFormat: AVAudioFormat?
    private var playbackGeneration: UInt64 = 0
    private var playbackPCM = RealtimePCMStream()
    private var bargeInSpeechFrames: Int = 0
    private let observers = AudioObservers()

    init() {
        installAudioNotifications()
    }

    private func monotonicNowMs() -> UInt64 {
        UInt64(max(0, ProcessInfo.processInfo.systemUptime * 1000.0))
    }

    func startCall(instructions: String = "", enableMacTools: Bool = false,
                   contextTurns: [[String: String]] = [], continuousChat: Bool,
                   muted: Bool = false, expectedToken: String) async {
        guard !isActive, !connecting else { return }
        connecting = true
        statusLine = "正在准备语音…"
        let generation = UUID()
        connection = generation
        startMuted = muted
        defer { if generation == connection { connecting = false } }
        let micGranted = await requestMicrophonePermission()
        guard connection == generation, !Task.isCancelled else { return }
        guard micGranted else {
            statusLine = "未获得麦克风权限，请在系统设置中允许\(BrandConfig.shared.displayName)使用麦克风。"
            return
        }

        // Enforce single audio owner: cleanly stop any active foreground dictation before starting call.
        _ = VoiceArbiter.shared.acquireRealtimeCall(ownerID: arbiterOwnerID) { [weak self] in
            guard let self, self.isActive else { return }
            _ = self.feedLocalEvent(["type": "pause_interruption", "reason": "switched_to_dictation"])
        }

        authProvider = KeepworkAuthBridge.activeRealtimeProvider()
        statusLine = "正在同步账号登录态并连接实时语音网关…"
        let token = await authProvider.resolveAccessToken()
        guard connection == generation else { return }
        guard !token.isEmpty, token == expectedToken, !Task.isCancelled else {
            VoiceArbiter.shared.release(mode: .realtimeCall, ownerID: arbiterOwnerID)
            statusLine = KeepworkAuthBridge.AuthError.missingToken.localizedDescription
            return
        }
        activeToken = token

        let issuer = authProvider
        let taskID = "ios-" + UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased()
        let roomID = "pet-" + taskID.prefix(12)
        do {
            let ticket = try await authProvider.startSession(
                token: token,
                taskID: taskID,
                roomID: String(roomID),
                voice: voiceID,
                instructions: instructions
            )
            guard connection == generation, !Task.isCancelled else {
                await issuer.stopSession(token: token, taskID: taskID, roomID: String(roomID))
                if connection == generation { await stopCall() }
                return
            }
            activeTicket = ticket

            // Only an explicit, current grant can add this tool to a new session.
            // A ticket may point to a different gateway. Never share with a fallback.
            screenID = nil
            if phoneScreen.enabled {
                guard CompanionText.trustedScreenSocket(ticket.wsURL), TextTurnClient.endpoint != nil else {
                    await stopCall(finalStatus: "当前语音服务不支持看屏幕。已停止共享，可重新开始普通通话。")
                    return
                }
                screenID = phoneScreen.generation
            }
            // Initialize shared Rust protocol + billing guardrail + fencing state machine.
            let brand = BrandConfig.shared
            let limits = RealtimeCallLimits(continuousChat: continuousChat,
                                            warnSecs: brand.realtimeIdleSilenceWarnSecs,
                                            pauseSecs: brand.realtimeIdleSilencePauseSecs,
                                            maxMins: brand.realtimeMaxSessionMins)
            let cfgObj: [String: Any] = [
                "contextTurns": contextTurns,
                "requireHistoryWriteAck": true,
                "emitTextSubtitle": true,
                "muted": startMuted,
                "protocol": brand.realtimeProtocol,
                "model": "1.2.6.1",
                "voice": voiceID,
                "instructions": instructions,
                "enableMacTools": enableMacTools,
                "enablePhoneScreen": screenID != nil,
                "idleSilenceWarnSecs": limits.idleSilenceWarnSecs,
                "idleSilencePauseSecs": limits.idleSilencePauseSecs,
                "maxSessionMins": limits.maxSessionMins,
                "startedAtMs": monotonicNowMs(),
            ]
            let cfgData = try JSONSerialization.data(withJSONObject: cfgObj)
            let cfgStr = String(data: cfgData, encoding: .utf8) ?? "{}"
            rustHandle = cfgStr.withCString { kw_realtime_create($0) }
            guard rustHandle != 0 else {
                throw KeepworkAuthBridge.AuthError.serverRejected("无法初始化共享语音核心")
            }

            let config = URLSessionConfiguration.ephemeral
            config.waitsForConnectivity = false
            let session = URLSession(configuration: config, delegate: screenID == nil ? nil : TextTurnClient(),
                                     delegateQueue: nil)
            let ws = session.webSocketTask(with: ticket.wsURL)
            wsSession = session
            webSocketTask = ws
            isActive = true
            isPaused = false
            ready = false
            isMuted = startMuted
            callLimits = limits
            updateCaptureLimits()
            playbackGeneration = 0
            finalItems.removeAll()
            needsReconnect = false
            state = "starting"
            statusLine = "已连接实时语音网关，等待会话就绪…"
            updateLockScreenNowPlaying(active: true)
            ws.resume()
            startReceiveLoop(ws)
            startIdleWatchdog()
            deadline = Task { [weak self] in
                try? await Task.sleep(for: .seconds(20))
                guard !Task.isCancelled, let self, self.connection == generation, !self.ready else { return }
                await self.stopCall(finalStatus: "语音或历史加载超时，可重试或仅聊天")
            }
        } catch {
            guard generation == connection else { return }
            await stopCall(finalStatus: error.localizedDescription)
        }
    }

    func stopCall(finalStatus: String? = nil) async {
        endCall(finalStatus: finalStatus)
    }

    func endCall(finalStatus: String? = nil) {
        // Target changes also run this cleanup while idle. Keep the current status in that case.
        let hadCall = isActive || connecting || isPaused
        supersedeScreenTurn()
        screenID = nil
        phoneScreen.stop()
        connection = UUID()
        onCaptureEnded?()
        onExecuteMacTool = nil
        connecting = false
        ready = false
        needsReconnect = false
        writeTail?.cancel()
        writeTail = nil
        deadline?.cancel()
        deadline = nil
        idleWatchdogTask?.cancel()
        idleWatchdogTask = nil
        callLimits = nil
        if rustHandle != 0 {
            kw_realtime_destroy(rustHandle)
            rustHandle = 0
        }
        receiveTask?.cancel()
        receiveTask = nil
        webSocketTask?.cancel(with: .normalClosure, reason: nil)
        webSocketTask = nil
        wsSession?.invalidateAndCancel()
        wsSession = nil
        stopFullDuplexAudioEngine()
        VoiceArbiter.shared.release(mode: .realtimeCall, ownerID: arbiterOwnerID)

        if let ticket = activeTicket {
            activeTicket = nil
            let token = activeToken
            let provider = authProvider
            Task.detached {
                await provider.stopSession(token: token, taskID: ticket.taskID, roomID: ticket.roomID)
            }
        }
        activeToken = ""
        isActive = false
        isPaused = false
        pendingMacApprovalNotice = ""
        state = "idle"
        audioLevel = 0
        outputLevel = 0
        liveUserSubtitle = ""
        liveAssistantSubtitle = ""
        liveAssistantRound = nil
        if let finalStatus, !finalStatus.isEmpty {
            statusLine = finalStatus
        } else if hadCall {
            statusLine = "通话已结束，麦克风已释放。"
        }
        updateLockScreenNowPlaying(active: false)
    }

    private func updateCaptureLimits() {
        callLimits?.captureChanged(paused: isPaused, muted: isMuted, at: ProcessInfo.processInfo.systemUptime)
    }

    private func startIdleWatchdog() {
        idleWatchdogTask?.cancel()
        idleWatchdogTask = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(5))
                guard !Task.isCancelled, let self, self.isActive, self.rustHandle != 0 else { return }
                if self.callLimits?.shouldRelease(at: ProcessInfo.processInfo.systemUptime) == true {
                    self.endCall(finalStatus: self.isPaused ? "暂停时间较长，已自动断开" : "静音时间较长，已自动断开")
                    return
                }
                _ = self.feedLocalEvent(["type": "tick_idle", "nowMs": self.monotonicNowMs()])
            }
        }
    }

    func pauseForSwitch() {
        if connecting || (isActive && !ready) { endCall(); return }
        guard isActive && !isPaused else { return }
        _ = feedLocalEvent(["type": "pause_interruption", "reason": "selecting_target"])
    }

    func toggleMute() {
        guard isActive, rustHandle != 0 else { return }
        let next = !isMuted
        isMuted = next
        _ = feedLocalEvent(["type": "set_muted", "muted": next])
        if !isPaused && captureReady {
            statusLine = next ? "已静音，长时间静音将自动断开" : "正在实时聆听（支持锁屏与开口打断）"
        }
    }

    func triggerBargeIn() {
        guard isActive, rustHandle != 0 else { return }
        _ = feedLocalEvent(["type": "local_barge_in"])
    }

    func sendTextTurn(_ text: String) {
        let clean = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard ready, !isPaused, isActive, rustHandle != 0, !clean.isEmpty else { return }
        _ = feedLocalEvent(["type": "send_text", "text": clean, "nowMs": monotonicNowMs()])
    }

    func resumeAfterInterruption() {
        guard isActive, ready, !needsReconnect, isPaused, rustHandle != 0,
              VoiceArbiter.shared.activeMode == .realtimeCall else { return }
        do {
            try startFullDuplexAudioEngine()
            isPaused = false
            _ = feedLocalEvent(["type": "resume_by_user"])
        } catch {
            endCall(finalStatus: "无法恢复录音，请检查麦克风后重试")
        }
    }

    // MARK: - Full-Duplex Hardware AEC Audio Engine

    private func startFullDuplexAudioEngine() throws {
        stopFullDuplexAudioEngine()

        let session = AVAudioSession.sharedInstance()
        try session.setCategory(
            .playAndRecord,
            mode: .voiceChat,
            options: [.defaultToSpeaker, .allowBluetooth, .allowBluetoothA2DP]
        )
        // Use the active route’s hardware rate. The uplink converter produces 16 kHz PCM.
        try session.setPreferredIOBufferDuration(0.02)
        try session.setActive(true)
        ownsAudioSession = true

        let engine = AVAudioEngine()
        let input = engine.inputNode
        // Enable Apple Voice-Processing I/O (hardware AEC + noise suppression) for real spoken barge-in.
        try? input.setVoiceProcessingEnabled(true)

        let player = AVAudioPlayerNode()
        engine.attach(player)
        guard let playFmt = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: 24000, channels: 1, interleaved: false),
              let upFmt = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 16000, channels: 1, interleaved: true) else {
            throw KeepworkAuthBridge.AuthError.serverRejected("无法创建音频格式")
        }
        engine.connect(player, to: engine.mainMixerNode, format: playFmt)

        let hardware = input.inputFormat(forBus: 0)
        let hwFormat = input.outputFormat(forBus: 0)
        guard hardware.sampleRate.isFinite, hardware.sampleRate > 0, hardware.channelCount > 0,
              hwFormat.sampleRate.isFinite, hwFormat.sampleRate > 0, hwFormat.channelCount > 0 else {
            throw KeepworkAuthBridge.AuthError.serverRejected("麦克风输入格式不可用")
        }
        let converter = AVAudioConverter(from: hwFormat, to: upFmt)
        guard converter != nil else {
            throw KeepworkAuthBridge.AuthError.serverRejected("无法创建麦克风音频转换器")
        }

        audioEngine = engine
        playerNode = player
        playbackFormat = playFmt
        uplinkFormat = upFmt
        captureConverter = converter

        let handleCopy = rustHandle
        let generation = connection
        let capture = captureID
        // AVAudioEngine invokes the tap on its audio thread, outside MainActor.
        input.installTap(onBus: 0, bufferSize: 1024, format: hwFormat) { @Sendable [weak self] buffer, time in
            guard let self else { return }
            // Ignore buffers spanning an unmute, including conversions still waiting for MainActor.
            let capturedAt = time.isHostTimeValid ? time.hostTime : mach_absolute_time()
            let rms = Self.computeRMS(buffer)
            guard let conv = converter,
                  let pcm16Data = Self.convertToPCM16k(buffer: buffer, converter: conv, targetFormat: upFmt) else {
                return
            }
            Task { @MainActor [weak self] in
                guard let self, self.connection == generation, self.ready, self.isActive, !self.isPaused, self.rustHandle == handleCopy else { return }
                guard self.captureID == capture, !pcm16Data.isEmpty else { return }
                if !self.captureReady {
                    self.captureDeadline?.cancel()
                    self.captureDeadline = nil
                    self.captureReady = true
                    self.statusLine = self.isMuted ? "已静音" : "正在听 · 可随时打断"
                }
                guard capturedAt >= self.muteChangedAt else { return }
                self.audioLevel = rms
                // Refresh idle-silence billing guardrail on active user voice (debounced 1s).
                if !self.isMuted && rms > 0.14 {
                    let now = ProcessInfo.processInfo.systemUptime
                    if now - self.lastVoiceActivityUptime >= 1.0 {
                        self.lastVoiceActivityUptime = now
                        _ = self.feedLocalEvent(["type": "voice_activity", "nowMs": self.monotonicNowMs()])
                    }
                }
                // Detect sustained user speech during assistant playback for hardware-AEC barge-in (~180ms).
                if self.state == "speaking" && !self.isMuted && rms > 0.24 {
                    self.bargeInSpeechFrames += 1
                    if self.bargeInSpeechFrames >= 3 {
                        self.bargeInSpeechFrames = 0
                        self.triggerBargeIn()
                    }
                } else {
                    self.bargeInSpeechFrames = 0
                }
                if !self.isMuted && kw_realtime_should_send_uplink(handleCopy) == 1 {
                    self.sendBinaryAudio(pcm16Data)
                }
            }
        }

        // Hardware changes can stop the engine without an audio interruption.
        // Never tear down the graph on the configuration notification's queue.
        configurationObserver = NotificationCenter.default
            .publisher(for: .AVAudioEngineConfigurationChange, object: engine)
            .sink { @Sendable [weak self] _ in
                Task { @MainActor [weak self] in
                    guard let self, self.connection == generation, self.captureID == capture,
                          self.isActive, !self.isPaused, self.audioEngine?.isRunning == false else { return }
                    _ = self.feedLocalEvent(["type": "pause_interruption", "reason": "audio_configuration_changed"])
                    guard self.isActive, self.connection == generation else { return }
                    if !self.isPaused || self.captureReady || self.audioEngine != nil || self.ownsAudioSession {
                        self.endCall(finalStatus: "音频设备已改变，收音已停止，请重试")
                    }
                }
            }
        engine.prepare()
        try engine.start()
        player.play()
        statusLine = "正在连接麦克风…"
        captureDeadline = Task { [weak self] in
            try? await Task.sleep(for: .seconds(3))
            guard !Task.isCancelled, let self, self.captureID == capture,
                  self.isActive, !self.isPaused, !self.captureReady else { return }
            self.endCall(finalStatus: "未收到麦克风音频，请检查输入设备后重试")
        }
    }

    private func stopFullDuplexAudioEngine() {
        playbackPCM.reset()
        captureID = UUID()
        resetUplink()
        configurationObserver = nil
        captureDeadline?.cancel()
        captureDeadline = nil
        captureReady = false
        audioLevel = 0
        bargeInSpeechFrames = 0
        playerNode?.stop()
        if let engine = audioEngine {
            engine.inputNode.removeTap(onBus: 0)
            engine.stop()
        }
        audioEngine = nil
        playerNode = nil
        captureConverter = nil
        guard ownsAudioSession else { return }
        ownsAudioSession = false
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
    }

    private func flushPlayback(generation: UInt64) {
        bargeInSpeechFrames = 0
        playbackPCM.reset()
        playbackGeneration = generation
        outputLevel = 0
        if let player = playerNode {
            player.stop()
            if audioEngine?.isRunning == true {
                player.play()
            }
        }
    }

    private func playPCM24kBase64(_ b64: String, generation: UInt64) {
        guard generation == playbackGeneration, isActive, ready, !isPaused,
              let data = Data(base64Encoded: b64), !data.isEmpty else { return }
        let samples = playbackPCM.decode(data)
        schedulePCM24k(samples)
    }

    private func schedulePCM24k(_ samples: [Float]) {
        guard !samples.isEmpty, isActive, ready, !isPaused,
              let player = playerNode, let fmt = playbackFormat,
              let frames = AVAudioFrameCount(exactly: samples.count),
              let buffer = AVAudioPCMBuffer(pcmFormat: fmt, frameCapacity: frames),
              let channel = buffer.floatChannelData?[0] else { return }
        buffer.frameLength = frames
        var peak: Float = 0
        for (index, sample) in samples.enumerated() {
            channel[index] = sample
            peak = max(peak, abs(sample))
        }
        outputLevel = min(1.0, Double(peak) * 1.4)
        if !player.isPlaying, audioEngine?.isRunning == true {
            player.play()
        }
        player.scheduleBuffer(buffer)
    }

    // MARK: - WebSocket & Rust Protocol Driver

    private func startReceiveLoop(_ ws: URLSessionWebSocketTask) {
        receiveTask?.cancel()
        receiveTask = Task { [weak self] in
            while !Task.isCancelled {
                do {
                    let message = try await ws.receive()
                    guard let self, self.webSocketTask === ws, !Task.isCancelled else { return }
                    switch message {
                    case .string(let text):
                        self.handleServerJSON(text)
                    case .data(let data):
                        if let text = String(data: data, encoding: .utf8) {
                            self.handleServerJSON(text)
                        }
                    @unknown default:
                        break
                    }
                } catch {
                    guard let self else { return }
                    if self.webSocketTask === ws && self.isActive && !Task.isCancelled {
                        self.needsReconnect = true
                        self.statusLine = "实时语音连接已断开：\(error.localizedDescription)"
                        self.isPaused = true
                        _ = self.feedLocalEvent(["type": "pause_interruption", "reason": "network_lost"])
                    }
                    return
                }
            }
        }
    }

    private func handleServerJSON(_ text: String) {
        guard rustHandle != 0 else { return }
        let rawPtr = text.withCString { kw_realtime_feed_server_json(rustHandle, $0) }
        guard let rawPtr else { return }
        defer { kw_extension_free(rawPtr) }
        let outStr = String(cString: rawPtr)
        applyRustEnvelope(outStr)
    }

    @discardableResult
    private func feedLocalEvent(_ event: [String: Any]) -> Bool {
        guard rustHandle != 0,
              let data = try? JSONSerialization.data(withJSONObject: event),
              let json = String(data: data, encoding: .utf8) else { return false }
        let rawPtr = json.withCString { kw_realtime_feed_local_event(rustHandle, $0) }
        guard let rawPtr else { return false }
        defer { kw_extension_free(rawPtr) }
        applyRustEnvelope(String(cString: rawPtr), screenGrant: event["type"] as? String == "phone_screen_result"
                          && phoneScreen.enabled ? phoneScreen.generation : nil)
        return true
    }

    private func applyRustEnvelope(_ jsonStr: String, screenGrant: UUID? = nil) {
        guard let data = jsonStr.data(using: .utf8),
              let obj = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] else { return }
        if let nextState = obj["state"] as? String {
            state = nextState
        }
        if let muted = obj["muted"] as? Bool {
            isMuted = muted
        }
        if let txList = obj["tx"] as? [[String: Any]] {
            for frame in txList {
                sendJSONFrame(frame, screenGrant: screenGrant)
            }
        }
        if let actions = obj["actions"] as? [[String: Any]] {
            for action in actions {
                handleRustAction(action)
            }
        }
        // A new user turn can discard an unfinished reply even without a subtitle action.
        // Process the old round's final action first when it arrives with a new envelope ID.
        if let round = obj["roundId"] as? Int { retireAssistantDraft(before: round) }
    }

    private func retireAssistantDraft(before round: Int? = nil) {
        guard !liveAssistantSubtitle.isEmpty else { return }
        if let round, liveAssistantRound == round { return }
        transcript.append(TranscriptEntry(isUser: false, text: liveAssistantSubtitle + "（已中断）", roundID: -1))
        liveAssistantSubtitle = ""
        liveAssistantRound = nil
    }

    private func handleRustAction(_ action: [String: Any]) {
        let kind = action["type"] as? String ?? ""
        switch kind {
        case "history_write_pending":
            statusLine = "正在接续已授权会话…"
            let tail = writeTail
            let generation = connection
            Task { [weak self] in
                await tail?.value
                guard let self, generation == self.connection, self.isActive, !self.isPaused else { return }
                _ = self.feedLocalEvent(["type": "history_write_complete"])
            }
        case "session_ready":
            guard !ready, isActive, !isPaused else { return }
            deadline?.cancel()
            do {
                try startFullDuplexAudioEngine()
                ready = true
            } catch {
                endCall(finalStatus: "无法启动录音，请检查麦克风")
            }
        case "stop_and_flush_playback":
            // Audio start, including repeated starts, also flushes the player.
            if action["reason"] != nil {
                supersedeScreenTurn()
                retireAssistantDraft()
            }
            liveUserSubtitle = ""
            let gen = (action["generation"] as? NSNumber)?.uint64Value ?? (playbackGeneration + 1)
            flushPlayback(generation: gen)
        case "audio_pcm24k_b64":
            let gen = (action["generation"] as? NSNumber)?.uint64Value ?? playbackGeneration
            if let delta = action["delta"] as? String {
                playPCM24kBase64(delta, generation: gen)
            }
        case "playback_done":
            bargeInSpeechFrames = 0
            let tail = playbackPCM.finish()
            schedulePCM24k(tail)
            outputLevel = 0
            if state == "listening", isActive, captureReady, !isMuted, !isPaused {
                statusLine = "正在听 · 可随时打断"
            }
        case "subtitle":
            if action["source"] as? String == "history" { return }
            if let item = action["itemId"] as? String, !item.isEmpty {
                if finalItems.contains(item) { return }
                if action["definite"] as? Bool == true { finalItems.insert(item) }
            }
            let isUser = action["isUser"] as? Bool ?? false
            let definite = action["definite"] as? Bool ?? false
            let text = action["text"] as? String ?? ""
            let round = action["roundId"] as? Int ?? 0
            if isUser {
                supersedeScreenTurn()
                retireAssistantDraft(before: round)
                liveUserSubtitle = definite ? "" : text
                if definite && !text.isEmpty {
                    transcript.append(TranscriptEntry(isUser: true, text: text, roundID: round))
                }
            } else {
                liveAssistantRound = definite ? nil : round
                liveAssistantSubtitle = definite ? "" : text
                if definite && !text.isEmpty {
                    transcript.append(TranscriptEntry(isUser: false, text: text, roundID: round))
                }
            }
        case "phone_screen_call":
            guard let callID = action["call_id"] as? String, !callID.isEmpty,
                  let question = (action["arguments"] as? [String: Any])?["question"] as? String,
                  ready, isActive, !isPaused, !isMuted else { return }
            let call = connection
            let turn = screenTurn
            screenTask = Task { [weak self] in
                guard let self, self.connection == call, !self.isPaused, !self.isMuted,
                      self.screenTurn == turn, !Task.isCancelled else { return }
                var result = "手机屏幕共享已停止或没有可用的新画面。"
                if self.phoneScreen.generation == self.screenID, self.phoneScreen.freshForVoice,
                   CompanionText.trustedScreenRequest(self.webSocketTask?.currentRequest?.url, ticket: self.activeTicket?.wsURL) {
                    do {
                        result = try await self.phoneScreen.ask(token: self.activeToken, question: question)
                    } catch { result = "无法读取这次画面，可能已结束共享或看图服务暂不可用。" }
                }
                guard self.connection == call, !self.isPaused, !self.isMuted,
                      self.screenTurn == turn, !Task.isCancelled else { return }
                _ = self.feedLocalEvent(["type": "phone_screen_result", "call_id": callID, "text": result])
            }
        case "mac_tool_call":
            let callID = action["call_id"] as? String ?? ""
            let name = action["name"] as? String ?? ""
            let args = action["arguments"] as? [String: Any] ?? [:]
            guard !callID.isEmpty, !name.isEmpty else { return }
            guard ready, !isPaused else { return }
            statusLine = "正在核对电脑操作…"
            let generation = connection
            Task { [weak self] in
                guard let self, self.connection == generation, !self.isPaused else { return }
                let result: [String: Any]
                if let executor = self.onExecuteMacTool {
                    result = await executor(name, args)
                } else {
                    result = ["ok": false, "error": "尚未连接远程 Mac 中继，请先在远程控制台配对 Mac。"]
                }
                guard generation == self.connection, !self.isPaused else { return }
                if (result["status"] as? String) == "pending_approval" {
                    self.pendingMacApprovalNotice = (result["summary"] as? String) ?? "请在手机屏幕确认 Mac 操控审批"
                }
                _ = self.feedLocalEvent([
                    "type": "tool_result",
                    "call_id": callID,
                    "result": result,
                ])
            }
        case "pause_capture":
            supersedeScreenTurn()
            phoneScreen.stop()
            isPaused = true
            onCaptureEnded?()
            stopFullDuplexAudioEngine()
            statusLine = "通话已暂停，请点击「继续通话」恢复收音。"
        case "idle_silence_warning":
            let pauseIn = action["pauseInSecs"] as? Int ?? 60
            statusLine = "已持续静音较久，\(pauseIn) 秒内无语音将自动断开以节省通话额度。"
        case "idle_silence_paused":
            let idleSecs = action["idleSecs"] as? Int ?? BrandConfig.shared.realtimeIdleSilencePauseSecs
            endCall(finalStatus: "连续静音超过 \(idleSecs) 秒，已自动断开实时通话并释放麦克风。")
        case "session_limit_warning":
            let remain = action["remainingSecs"] as? Int ?? 60
            statusLine = "本次实时通话即将达到时长上限，约 \(remain) 秒后自动结束。"
        case "session_limit_reached":
            let mins = action["maxSessionMins"] as? Int ?? BrandConfig.shared.realtimeMaxSessionMins
            endCall(finalStatus: "单次实时通话已达 \(mins) 分钟上限，已安全断开并释放麦克风。")
        case "close_transport":
            let reason = action["reason"] as? String ?? ""
            if reason == "idle_silence" || reason == "max_session_reached" {
                webSocketTask?.cancel(with: .normalClosure, reason: nil)
                webSocketTask = nil
            }
        case "reconnect_tool_guard":
            pendingMacApprovalNotice = "网络重连前未完成的 Mac 操作已拦截，不会自动重放，请确认后重试。"
        case "error":
            let msg = action["message"] as? String ?? "实时语音异常"
            statusLine = "语音错误：\(msg)"
        default:
            break
        }
    }

    private func sendJSONFrame(_ dict: [String: Any], screenGrant: UUID? = nil) {
        guard let data = try? JSONSerialization.data(withJSONObject: dict) else {
            endCall(finalStatus: "语音消息编码失败")
            return
        }
        enqueue(.string(String(decoding: data, as: UTF8.self)), screenGrant: screenGrant)
    }

    private var screenUplink = ScreenVoiceUplink()
    private var pendingAudio: AudioPacket?

    /// Only adjacent audio still waiting for a previous write may be joined.
    /// Never delay a ready write or cross a control message or capture boundary.
    private final class AudioPacket {
        var pcm: Data
        init(_ pcm: Data) { self.pcm = pcm }
    }

    private func resetUplink() {
        screenUplink.reset()
        pendingAudio = nil
    }

    private func sendBinaryAudio(_ pcm: Data) {
        let sharing = screenID == phoneScreen.generation && phoneScreen.enabled
        guard screenUplink.shouldSend(pcm, screenActive: sharing) else { return }
        if sharing, let pendingAudio, pendingAudio.pcm.count + pcm.count <= 5_120 {
            // At most 160 ms of 16 kHz mono PCM16, in original capture order.
            pendingAudio.pcm.append(pcm)
            return
        }
        enqueue(.data(pcm))
    }

    private func enqueue(_ frame: URLSessionWebSocketTask.Message, screenGrant: UUID? = nil) {
        guard let ws = webSocketTask else { return }
        let packet: AudioPacket?
        if case .data(let pcm) = frame, screenID == phoneScreen.generation, phoneScreen.enabled {
            packet = AudioPacket(pcm)
        } else {
            packet = nil
        }
        pendingAudio = packet
        let previous = writeTail
        let capture = captureID
        let muteBoundary = muteChangedAt
        let turn = screenTurn
        writeTail = Task { [weak self] in
            await previous?.value
            guard let self, self.webSocketTask === ws, !Task.isCancelled else { return }
            if let packet, self.pendingAudio === packet { self.pendingAudio = nil }
            if let screenGrant {
                guard self.screenTurn == turn, self.phoneScreen.generation == screenGrant, self.screenID == screenGrant,
                      self.ready, !self.isMuted, !self.isPaused, self.muteChangedAt == muteBoundary,
                      self.activeToken == KeepworkAuthBridge.currentToken,
                      CompanionText.trustedScreenRequest(ws.currentRequest?.url, ticket: self.activeTicket?.wsURL) else { return }
            }
            if case .data = frame {
                guard self.ready, self.captureReady, !self.isPaused, !self.isMuted,
                      self.captureID == capture, self.muteChangedAt == muteBoundary else { return }
            }
            do { try await ws.send(packet.map { .data($0.pcm) } ?? frame) }
            catch {
                guard self.webSocketTask === ws else { return }
                self.endCall(finalStatus: "语音写入失败，请重试或仅聊天")
            }
        }
    }

    // MARK: - Audio Interruptions, Lock Screen Controls & Helpers

    private func installAudioNotifications() {
        let nc = NotificationCenter.default
        observers.tokens.append(
            nc.addObserver(forName: AVAudioSession.interruptionNotification, object: nil, queue: .main) { [weak self] note in
                guard let typeVal = note.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt,
                      let type = AVAudioSession.InterruptionType(rawValue: typeVal),
                      type == .began else { return }
                // Never auto-resume capture on .ended per voice lifecycle contract.
                Task { @MainActor [weak self] in
                    guard let self, self.isActive, !self.isPaused else { return }
                    _ = self.feedLocalEvent(["type": "pause_interruption", "reason": "audio_interruption"])
                }
            }
        )
        observers.tokens.append(
            nc.addObserver(forName: AVAudioSession.routeChangeNotification, object: nil, queue: .main) { [weak self] note in
                guard let reasonVal = note.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt,
                      AVAudioSession.RouteChangeReason(rawValue: reasonVal) == .oldDeviceUnavailable else { return }
                Task { @MainActor [weak self] in
                    guard let self, self.isActive, !self.isPaused else { return }
                    _ = self.feedLocalEvent(["type": "pause_interruption", "reason": "route_changed"])
                }
            }
        )
    }

    private func installRemoteMediaCommands() {
        let generation = connection
        let center = MPRemoteCommandCenter.shared()
        let pause = center.pauseCommand.addTarget { @Sendable [weak self] _ in
            Task { @MainActor [weak self] in
                guard let self, self.isActive, self.connection == generation else { return }
                if !self.isMuted { self.toggleMute() }
            }
            return .success
        }
        let stop = center.stopCommand.addTarget { @Sendable [weak self] _ in
            Task { @MainActor [weak self] in
                guard let self, self.isActive, self.connection == generation else { return }
                self.onMediaStop?()
                // Standalone engine or released UI owner.
                if self.connection == generation { self.endCall() }
            }
            return .success
        }
        observers.commands = [(center.pauseCommand, pause), (center.stopCommand, stop)]
    }

    private func updateLockScreenNowPlaying(active: Bool) {
        for (command, token) in observers.commands { command.removeTarget(token) }
        observers.commands.removeAll()
        if active {
            installRemoteMediaCommands()
            MPNowPlayingInfoCenter.default().nowPlayingInfo = [
                MPMediaItemPropertyTitle: "\(BrandConfig.shared.displayName) · 豆包实时语音",
                MPMediaItemPropertyArtist: "后台持续通话中",
                MPNowPlayingInfoPropertyIsLiveStream: true,
            ]
        } else {
            MPNowPlayingInfoCenter.default().nowPlayingInfo = nil
        }
    }

    private func requestMicrophonePermission() async -> Bool {
        if #available(iOS 17.0, *) {
            return await AVAudioApplication.requestRecordPermission()
        } else {
            return await withCheckedContinuation { cont in
                AVAudioSession.sharedInstance().requestRecordPermission { ok in cont.resume(returning: ok) }
            }
        }
    }

    private nonisolated static func computeRMS(_ buffer: AVAudioPCMBuffer) -> Double {
        guard let ch = buffer.floatChannelData?[0], buffer.frameLength > 0 else { return 0 }
        let count = Int(buffer.frameLength)
        var sum: Float = 0
        for i in 0..<count {
            let v = ch[i]
            sum += v * v
        }
        let rms = sqrt(sum / Float(count))
        let db = 20.0 * log10(max(Double(rms), 1e-6))
        return max(0.0, min(1.0, (db + 50.0) / 50.0))
    }

    private nonisolated static func convertToPCM16k(
        buffer: AVAudioPCMBuffer,
        converter: AVAudioConverter,
        targetFormat: AVAudioFormat
    ) -> Data? {
        guard buffer.frameLength > 0 else { return nil }
        let ratio = targetFormat.sampleRate / buffer.format.sampleRate
        let outCapacity = max(1, AVAudioFrameCount(Double(buffer.frameLength) * ratio) + 16)
        guard let outBuf = AVAudioPCMBuffer(pcmFormat: targetFormat, frameCapacity: outCapacity) else { return nil }
        var error: NSError?
        let source = PCMInput(buffer)
        converter.convert(to: outBuf, error: &error) { _, outStatus in
            let next = source.take()
            outStatus.pointee = next == nil ? .noDataNow : .haveData
            return next
        }
        if error != nil || outBuf.frameLength == 0 { return nil }
        let byteLen = Int(outBuf.frameLength) * MemoryLayout<Int16>.size
        guard let ptr = outBuf.int16ChannelData?[0] else { return nil }
        return Data(bytes: ptr, count: byteLen)
    }
}
