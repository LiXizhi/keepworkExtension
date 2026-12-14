import AVFoundation
import Foundation
import MediaPlayer
import SwiftUI
import AIPetCore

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

    @Published var state: String = "idle"
    @Published var isActive: Bool = false
    @Published var isMuted: Bool = false
    @Published var isPaused: Bool = false
    @Published var statusLine: String = "点击开始实时语音通话（支持锁屏与切后台持续对话）"
    @Published var liveUserSubtitle: String = ""
    @Published var liveAssistantSubtitle: String = ""
    @Published var transcript: [TranscriptEntry] = []
    @Published var audioLevel: Double = 0
    @Published var outputLevel: Double = 0
    @Published var voiceID: String = BrandConfig.shared.realtimeDefaultVoice
    @Published var pendingMacApprovalNotice: String = ""

    /// Optional callback bridging realtime Function Calling requests to paired Mac (`mobile-relay`).
    var onExecuteMacTool: ((_ name: String, _ arguments: [String: Any]) async -> [String: Any])?

    private let arbiterOwnerID = "ios-realtime-\(UUID().uuidString)"
    private var authProvider: any RealtimeAuthProvider = KeepworkAuthBridge.activeRealtimeProvider()
    private var rustHandle: UInt64 = 0
    private var webSocketTask: URLSessionWebSocketTask?
    private var wsSession: URLSession?
    private var receiveTask: Task<Void, Never>?
    private var idleWatchdogTask: Task<Void, Never>?
    private var activeTicket: KeepworkAuthBridge.VoiceTicket?
    private var activeToken: String = ""
    private var lastVoiceActivityUptime: TimeInterval = 0

    private var audioEngine: AVAudioEngine?
    private var playerNode: AVAudioPlayerNode?
    private var playbackFormat: AVAudioFormat?
    private var captureConverter: AVAudioConverter?
    private var uplinkFormat: AVAudioFormat?
    private var playbackGeneration: UInt64 = 0
    private var bargeInSpeechFrames: Int = 0
    private var observers: [NSObjectProtocol] = []

    init() {
        installAudioNotifications()
        installRemoteMediaCommands()
    }

    deinit {
        for obs in observers { NotificationCenter.default.removeObserver(obs) }
    }

    private func monotonicNowMs() -> UInt64 {
        UInt64(max(0, ProcessInfo.processInfo.systemUptime * 1000.0))
    }

    func startCall(instructions: String = "", enableMacTools: Bool = true) async {
        guard !isActive else { return }
        let micGranted = await requestMicrophonePermission()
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
        guard !token.isEmpty else {
            VoiceArbiter.shared.release(mode: .realtimeCall, ownerID: arbiterOwnerID)
            statusLine = KeepworkAuthBridge.AuthError.missingToken.localizedDescription
            return
        }
        activeToken = token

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
            activeTicket = ticket

            // Initialize shared Rust protocol + billing guardrail + fencing state machine.
            let brand = BrandConfig.shared
            let cfgObj: [String: Any] = [
                "protocol": brand.realtimeProtocol,
                "model": "1.2.6.1",
                "voice": voiceID,
                "instructions": instructions,
                "enableMacTools": enableMacTools,
                "idleSilenceWarnSecs": brand.realtimeIdleSilenceWarnSecs,
                "idleSilencePauseSecs": brand.realtimeIdleSilencePauseSecs,
                "maxSessionMins": brand.realtimeMaxSessionMins,
                "startedAtMs": monotonicNowMs(),
            ]
            let cfgData = try JSONSerialization.data(withJSONObject: cfgObj)
            let cfgStr = String(data: cfgData, encoding: .utf8) ?? "{}"
            rustHandle = cfgStr.withCString { kw_realtime_create($0) }
            guard rustHandle != 0 else {
                throw KeepworkAuthBridge.AuthError.serverRejected("无法初始化共享语音核心")
            }

            try startFullDuplexAudioEngine()

            let config = URLSessionConfiguration.ephemeral
            config.waitsForConnectivity = false
            let session = URLSession(configuration: config)
            let ws = session.webSocketTask(with: ticket.wsURL)
            wsSession = session
            webSocketTask = ws
            isActive = true
            isPaused = false
            isMuted = false
            state = "starting"
            statusLine = "已连接实时语音网关，等待会话就绪…"
            updateLockScreenNowPlaying(active: true)
            ws.resume()
            startReceiveLoop(ws)
            startIdleWatchdog()
        } catch {
            statusLine = error.localizedDescription
            await stopCall()
        }
    }

    func stopCall(finalStatus: String? = nil) async {
        idleWatchdogTask?.cancel()
        idleWatchdogTask = nil
        if rustHandle != 0 {
            _ = feedLocalEvent(["type": "stop_by_user"])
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
        isActive = false
        isPaused = false
        state = "idle"
        audioLevel = 0
        outputLevel = 0
        liveUserSubtitle = ""
        liveAssistantSubtitle = ""
        if let finalStatus, !finalStatus.isEmpty {
            statusLine = finalStatus
        } else {
            statusLine = "通话已结束，麦克风已释放。"
        }
        updateLockScreenNowPlaying(active: false)
    }

    private func startIdleWatchdog() {
        idleWatchdogTask?.cancel()
        idleWatchdogTask = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(5))
                guard !Task.isCancelled, let self, self.isActive, !self.isPaused, self.rustHandle != 0 else {
                    continue
                }
                _ = self.feedLocalEvent(["type": "tick_idle", "nowMs": self.monotonicNowMs()])
            }
        }
    }

    func toggleMute() {
        guard isActive, rustHandle != 0 else { return }
        let next = !isMuted
        isMuted = next
        _ = feedLocalEvent(["type": "set_muted", "muted": next])
        statusLine = next ? "已静音（仍保持在线通话）" : "正在实时聆听（支持锁屏与开口打断）"
    }

    func triggerBargeIn() {
        guard isActive, rustHandle != 0 else { return }
        _ = feedLocalEvent(["type": "local_barge_in"])
    }

    func sendTextTurn(_ text: String) {
        let clean = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard isActive, rustHandle != 0, !clean.isEmpty else { return }
        transcript.append(TranscriptEntry(isUser: true, text: clean, roundID: transcript.count + 1))
        _ = feedLocalEvent(["type": "send_text", "text": clean])
    }

    func resumeAfterInterruption() {
        guard isActive, isPaused, rustHandle != 0 else { return }
        do {
            try startFullDuplexAudioEngine()
            isPaused = false
            _ = feedLocalEvent(["type": "resume_by_user"])
            statusLine = "已恢复实时语音通话"
        } catch {
            statusLine = "无法恢复麦克风：\(error.localizedDescription)"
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
        try session.setPreferredSampleRate(16000)
        try session.setPreferredIOBufferDuration(0.02)
        try session.setActive(true)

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

        let hwFormat = input.outputFormat(forBus: 0)
        let converter = AVAudioConverter(from: hwFormat, to: upFmt)

        audioEngine = engine
        playerNode = player
        playbackFormat = playFmt
        uplinkFormat = upFmt
        captureConverter = converter

        let handleCopy = rustHandle
        input.installTap(onBus: 0, bufferSize: 1024, format: hwFormat) { [weak self] buffer, _ in
            guard let self else { return }
            let rms = Self.computeRMS(buffer)
            guard let conv = converter,
                  let pcm16Data = Self.convertToPCM16k(buffer: buffer, converter: conv, targetFormat: upFmt) else {
                return
            }
            Task { @MainActor [weak self] in
                guard let self, self.isActive, !self.isPaused, self.rustHandle == handleCopy else { return }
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
                if kw_realtime_should_send_uplink(handleCopy) == 1 {
                    self.sendBinaryAudio(pcm16Data)
                }
            }
        }

        engine.prepare()
        try engine.start()
        player.play()
    }

    private func stopFullDuplexAudioEngine() {
        playerNode?.stop()
        if let engine = audioEngine {
            engine.inputNode.removeTap(onBus: 0)
            engine.stop()
        }
        audioEngine = nil
        playerNode = nil
        captureConverter = nil
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
    }

    private func flushPlayback(generation: UInt64) {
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
        guard generation == playbackGeneration,
              let data = Data(base64Encoded: b64),
              data.count >= 2,
              let player = playerNode,
              let fmt = playbackFormat else { return }
        let sampleCount = data.count / 2
        guard let buffer = AVAudioPCMBuffer(pcmFormat: fmt, frameCapacity: AVAudioFrameCount(sampleCount)),
              let ch = buffer.floatChannelData?[0] else { return }
        buffer.frameLength = AVAudioFrameCount(sampleCount)
        var peak: Float = 0
        data.withUnsafeBytes { raw in
            let int16Ptr = raw.bindMemory(to: Int16.self)
            for i in 0..<sampleCount {
                let sample = Float(Int16(littleEndian: int16Ptr[i])) / 32768.0
                ch[i] = sample
                let a = abs(sample)
                if a > peak { peak = a }
            }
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
                    guard let self else { return }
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
                    if self.isActive && !Task.isCancelled {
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
        applyRustEnvelope(String(cString: rawPtr))
        return true
    }

    private func applyRustEnvelope(_ jsonStr: String) {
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
                sendJSONFrame(frame)
            }
        }
        if let actions = obj["actions"] as? [[String: Any]] {
            for action in actions {
                handleRustAction(action)
            }
        }
    }

    private func handleRustAction(_ action: [String: Any]) {
        let kind = action["type"] as? String ?? ""
        switch kind {
        case "session_ready":
            statusLine = "实时语音通话中（锁屏/切后台保持监听，随时可插话打断）"
        case "stop_and_flush_playback":
            let gen = (action["generation"] as? NSNumber)?.uint64Value ?? (playbackGeneration + 1)
            flushPlayback(generation: gen)
        case "audio_pcm24k_b64":
            let gen = (action["generation"] as? NSNumber)?.uint64Value ?? playbackGeneration
            if let delta = action["delta"] as? String {
                playPCM24kBase64(delta, generation: gen)
            }
        case "playback_done":
            outputLevel = 0
        case "subtitle":
            let isUser = action["isUser"] as? Bool ?? false
            let definite = action["definite"] as? Bool ?? false
            let text = action["text"] as? String ?? ""
            let round = action["roundId"] as? Int ?? 0
            if isUser {
                liveUserSubtitle = definite ? "" : text
                if definite && !text.isEmpty {
                    transcript.append(TranscriptEntry(isUser: true, text: text, roundID: round))
                }
            } else {
                liveAssistantSubtitle = definite ? "" : text
                if definite && !text.isEmpty {
                    transcript.append(TranscriptEntry(isUser: false, text: text, roundID: round))
                }
            }
        case "mac_tool_call":
            let callID = action["call_id"] as? String ?? ""
            let name = action["name"] as? String ?? ""
            let args = action["arguments"] as? [String: Any] ?? [:]
            guard !callID.isEmpty, !name.isEmpty else { return }
            statusLine = "正在通过远程 Mac 执行 \(name)…"
            Task { [weak self] in
                guard let self else { return }
                let result: [String: Any]
                if let executor = self.onExecuteMacTool {
                    result = await executor(name, args)
                } else {
                    result = ["ok": false, "error": "尚未连接远程 Mac 中继，请先在远程控制台配对 Mac。"]
                }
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
            isPaused = true
            stopFullDuplexAudioEngine()
            statusLine = "通话已暂停，请点击「继续通话」恢复收音。"
        case "idle_silence_warning":
            let pauseIn = action["pauseInSecs"] as? Int ?? 60
            statusLine = "已持续静音较久，\(pauseIn) 秒内无语音将自动断开以节省通话额度。"
        case "idle_silence_paused":
            let idleSecs = action["idleSecs"] as? Int ?? BrandConfig.shared.realtimeIdleSilencePauseSecs
            Task { [weak self] in
                await self?.stopCall(finalStatus: "连续静音超过 \(idleSecs) 秒，已自动断开实时通话并释放麦克风。")
            }
        case "session_limit_warning":
            let remain = action["remainingSecs"] as? Int ?? 60
            statusLine = "本次实时通话即将达到时长上限，约 \(remain) 秒后自动结束。"
        case "session_limit_reached":
            let mins = action["maxSessionMins"] as? Int ?? BrandConfig.shared.realtimeMaxSessionMins
            Task { [weak self] in
                await self?.stopCall(finalStatus: "单次实时通话已达 \(mins) 分钟上限，已安全断开并释放麦克风。")
            }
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

    private func sendJSONFrame(_ dict: [String: Any]) {
        guard let ws = webSocketTask,
              let data = try? JSONSerialization.data(withJSONObject: dict),
              let text = String(data: data, encoding: .utf8) else { return }
        ws.send(.string(text)) { _ in }
    }

    private func sendBinaryAudio(_ pcm: Data) {
        guard let ws = webSocketTask else { return }
        ws.send(.data(pcm)) { _ in }
    }

    // MARK: - Audio Interruptions, Lock Screen Controls & Helpers

    private func installAudioNotifications() {
        let nc = NotificationCenter.default
        observers.append(
            nc.addObserver(forName: AVAudioSession.interruptionNotification, object: nil, queue: .main) { [weak self] note in
                guard let typeVal = note.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt,
                      let type = AVAudioSession.InterruptionType(rawValue: typeVal),
                      type == .began else { return }
                // Never auto-resume capture on .ended per voice lifecycle contract.
                Task { @MainActor [weak self] in
                    guard let self, self.isActive else { return }
                    _ = self.feedLocalEvent(["type": "pause_interruption", "reason": "audio_interruption"])
                }
            }
        )
        observers.append(
            nc.addObserver(forName: AVAudioSession.routeChangeNotification, object: nil, queue: .main) { [weak self] note in
                guard let reasonVal = note.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt,
                      AVAudioSession.RouteChangeReason(rawValue: reasonVal) == .oldDeviceUnavailable else { return }
                Task { @MainActor [weak self] in
                    guard let self, self.isActive else { return }
                    _ = self.feedLocalEvent(["type": "pause_interruption", "reason": "route_changed"])
                }
            }
        )
    }

    private func installRemoteMediaCommands() {
        let center = MPRemoteCommandCenter.shared()
        center.pauseCommand.addTarget { [weak self] _ in
            Task { @MainActor [weak self] in
                guard let self, self.isActive else { return }
                self.toggleMute()
            }
            return .success
        }
        center.stopCommand.addTarget { [weak self] _ in
            Task { @MainActor [weak self] in
                await self?.stopCall()
            }
            return .success
        }
    }

    private func updateLockScreenNowPlaying(active: Bool) {
        if active {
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
        let ratio = targetFormat.sampleRate / buffer.format.sampleRate
        let outCapacity = max(1, AVAudioFrameCount(Double(buffer.frameLength) * ratio) + 16)
        guard let outBuf = AVAudioPCMBuffer(pcmFormat: targetFormat, frameCapacity: outCapacity) else { return nil }
        var error: NSError?
        var consumed = false
        converter.convert(to: outBuf, error: &error) { _, outStatus in
            if consumed {
                outStatus.pointee = .noDataNow
                return nil
            }
            consumed = true
            outStatus.pointee = .haveData
            return buffer
        }
        if error != nil || outBuf.frameLength == 0 { return nil }
        let byteLen = Int(outBuf.frameLength) * MemoryLayout<Int16>.size
        guard let ptr = outBuf.int16ChannelData?[0] else { return nil }
        return Data(bytes: ptr, count: byteLen)
    }
}
