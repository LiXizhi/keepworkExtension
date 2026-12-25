import AVFAudio
import Foundation
import Speech
import AIPetCore

/// Thread-safe audio tap relay so real-time audio render callbacks never cross actor boundaries unsafely.
private final class SpeechAudioTapBox: @unchecked Sendable {
    let request: SFSpeechAudioBufferRecognitionRequest
    private var lastLevelDispatch: TimeInterval = 0
    private let onLevel: @Sendable (Double) -> Void

    init(request: SFSpeechAudioBufferRecognitionRequest, onLevel: @escaping @Sendable (Double) -> Void) {
        self.request = request
        self.onLevel = onLevel
    }

    func handleBuffer(_ buffer: AVAudioPCMBuffer) {
        request.append(buffer)
        let now = ProcessInfo.processInfo.systemUptime
        guard now - lastLevelDispatch >= 0.09 else { return }
        lastLevelDispatch = now
        let level = Self.computeNormalizedRMS(buffer)
        onLevel(level)
    }

    private static func computeNormalizedRMS(_ buffer: AVAudioPCMBuffer) -> Double {
        guard let channelData = buffer.floatChannelData else { return 0 }
        let frameCount = Int(buffer.frameLength)
        guard frameCount > 0 else { return 0 }
        let samples = channelData[0]
        var sum: Float = 0
        for i in 0..<frameCount {
            let s = samples[i]
            sum += s * s
        }
        let rms = sqrt(sum / Float(frameCount))
        let db = 20.0 * log10(max(Double(rms), 1e-6))
        return max(0, min(1, (db + 50.0) / 45.0))
    }
}

private final class SpeechSynthesizerBridge: NSObject, AVSpeechSynthesizerDelegate, @unchecked Sendable {
    var onFinished: (@MainActor () -> Void)?

    func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didFinish utterance: AVSpeechUtterance) {
        let cb = onFinished
        Task { @MainActor in cb?() }
    }

    func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didCancel utterance: AVSpeechUtterance) {
        let cb = onFinished
        Task { @MainActor in cb?() }
    }
}

private final class NotificationObserverBag: @unchecked Sendable {
    private let lock = NSLock()
    private var tokens: [NSObjectProtocol] = []

    func add(_ token: NSObjectProtocol) {
        lock.lock()
        tokens.append(token)
        lock.unlock()
    }

    deinit {
        lock.lock()
        let copy = tokens
        tokens.removeAll()
        lock.unlock()
        for token in copy {
            NotificationCenter.default.removeObserver(token)
        }
    }
}

/// Foreground-only continuous speech input & optional TTS reply controller for iOS 17+.
/// Enforces ContinuousVoicePolicy: never records in background and never auto-resumes after interruptions.
@MainActor
final class RemoteVoiceController: ObservableObject {
    @Published var policy = ContinuousVoicePolicy(continuousMode: true, autoSendMode: false)
    @Published var draft: String = ""
    @Published var partialTranscript: String = ""
    @Published var statusNote: String = "轻点「开始说话」启动连续语音输入（仅前台收音，切后台自动释放麦克风）"
    @Published var audioLevel: Double = 0
    @Published var autoSendCountdown: Int? = nil
    @Published var speakReplyEnabled: Bool = false
    @Published var isSpeakingReply: Bool = false

    var onDispatchDraft: ((String) -> Void)?
    var onListeningStateChanged: ((Bool) -> Void)?
    var canDispatchNow: (() -> Bool)?

    private let arbiterOwnerID = "ios-dictation-\(UUID().uuidString)"
    private let audioEngine = AVAudioEngine()
    private var recognizer: SFSpeechRecognizer?
    private var recognitionRequest: SFSpeechAudioBufferRecognitionRequest?
    private var recognitionTask: SFSpeechRecognitionTask?
    private let synthesizer = AVSpeechSynthesizer()
    private let synthBridge = SpeechSynthesizerBridge()

    private var silenceCommitTask: Task<Void, Never>?
    private var restartTask: Task<Void, Never>?
    private var autoSendTask: Task<Void, Never>?
    private var cycleID: Int = 0
    private var isForeground: Bool = true
    private var latestPartialForCycle: String = ""
    private var preferOnDevice: Bool = false
    private let observerBag = NotificationObserverBag()

    init() {
        recognizer = SFSpeechRecognizer(locale: Locale(identifier: "zh-CN")) ?? SFSpeechRecognizer()
        synthBridge.onFinished = { [weak self] in
            self?.isSpeakingReply = false
            self?.statusNote = "播报完成，轻点「开始说话」继续"
        }
        synthesizer.delegate = synthBridge
        installAudioSessionObservers()
    }

    var isListening: Bool {
        policy.state == .listening
    }

    func setContinuousMode(_ enabled: Bool) {
        policy.continuousMode = enabled
    }

    func setAutoSendMode(_ enabled: Bool) {
        policy.autoSendMode = enabled
        if !enabled { cancelAutoSend(resumeIfListening: true) }
    }

    func setDraftFromEditor(_ text: String) {
        draft = text
        policy.setDraft(text)
    }

    func clearDraft() {
        cancelAutoSend(resumeIfListening: true)
        draft = ""
        policy.clearDraft()
    }

    // A permission prompt can outlive its view, target or foreground session.
    func toggleListening(whileCurrent: () -> Bool) async {
        guard !Task.isCancelled, whileCurrent() else { return }
        cancelAutoSend(resumeIfListening: false)
        if isListening {
            stopByUser("已暂停收音，可直接微调或发送")
            return
        }
        if isSpeakingReply {
            stopSpeaking()
        }
        guard isForeground else {
            statusNote = "仅在前台可用连续语音输入"
            return
        }
        let micGranted = await requestMicPermission()
        guard !Task.isCancelled, isForeground, whileCurrent() else { return }
        guard micGranted else {
            _ = policy.startByUser(permissionGranted: false, recognizerAvailable: true, isForeground: isForeground)
            statusNote = "未授予麦克风权限，请在系统设置中开启或改用文字输入"
            return
        }
        let speechGranted = await requestSpeechPermission()
        guard !Task.isCancelled, isForeground, whileCurrent() else { return }
        guard speechGranted else {
            _ = policy.startByUser(permissionGranted: false, recognizerAvailable: true, isForeground: isForeground)
            statusNote = "未授予语音识别权限，请在系统设置中开启或改用文字输入"
            return
        }
        let available = recognizer?.isAvailable ?? false
        guard policy.startByUser(permissionGranted: true, recognizerAvailable: available, isForeground: isForeground) else {
            statusNote = "当前设备语音识别服务暂不可用，请稍后重试或直接打字"
            return
        }
        let arbitration = VoiceArbiter.shared.acquireDictation(
            ownerID: arbiterOwnerID,
            pauseRealtimeIfActive: false
        ) { [weak self] in
            self?.stopByUser("已切换至实时语音通话，连续听写已释放麦克风")
        }
        guard arbitration != .blockedByRealtimeCall else {
            policy.stopByUser()
            statusNote = "实时语音通话进行中，请先挂断通话后再启用连续听写"
            return
        }
        onListeningStateChanged?(true)
        statusNote = policy.continuousMode ? "连续收音中… 停顿 1.6 秒自动分段衔接" : "正在聆听…"
        beginRecognitionCycle()
    }

    private func finishListening() {
        VoiceArbiter.shared.release(mode: .dictation, ownerID: arbiterOwnerID)
        onListeningStateChanged?(false)
    }

    func stopByUser(_ note: String = "已停止收音") {
        cancelAutoSend(resumeIfListening: false)
        cycleID += 1
        teardownCapture()
        policy.stopByUser()
        partialTranscript = ""
        audioLevel = 0
        statusNote = note
        finishListening()
    }

    func handleSceneActive(_ active: Bool) {
        isForeground = active
        if !active {
            cancelAutoSend(resumeIfListening: false)
            if isListening || isSpeakingReply {
                cycleID += 1
                teardownCapture()
                stopSpeaking()
                policy.handleSceneInactive()
                partialTranscript = ""
                audioLevel = 0
                statusNote = "切到后台已自动释放麦克风，回到前台后请手动点击继续"
                finishListening()
            }
        } else {
            policy.handleRecoverySignal()
        }
    }

    func speakReplyIfEnabled(_ text: String) {
        guard speakReplyEnabled, isForeground else { return }
        let cleaned = sanitizeForSpeech(text)
        guard !cleaned.isEmpty else { return }
        if isListening {
            stopByUser("播报回复中…")
        }
        do {
            let session = AVAudioSession.sharedInstance()
            try session.setCategory(.playback, mode: .spokenAudio, options: [.duckOthers])
            try session.setActive(true)
            let utterance = AVSpeechUtterance(string: cleaned)
            utterance.voice = AVSpeechSynthesisVoice(language: "zh-CN")
            utterance.rate = AVSpeechUtteranceDefaultSpeechRate
            isSpeakingReply = true
            statusNote = "正在播报回复…（轻点「开始说话」可随时打断）"
            synthesizer.speak(utterance)
        } catch {
            isSpeakingReply = false
        }
    }

    func stopSpeaking() {
        if synthesizer.isSpeaking {
            synthesizer.stopSpeaking(at: .immediate)
        }
        isSpeakingReply = false
    }

    func cancelAutoSend(resumeIfListening: Bool) {
        autoSendTask?.cancel()
        autoSendTask = nil
        autoSendCountdown = nil
        if resumeIfListening && isListening && policy.continuousMode && recognitionTask == nil {
            scheduleNextCycle(delayMs: 300)
        }
    }

    func dispatchNowFromAutoSend() {
        autoSendTask?.cancel()
        autoSendTask = nil
        autoSendCountdown = nil
        let payload = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !payload.isEmpty else { return }
        if isListening {
            stopByUser("语音指令已派发")
        }
        draft = ""
        policy.clearDraft()
        onDispatchDraft?(payload)
    }

    // MARK: - Private Speech Engine Lifecycle

    private func beginRecognitionCycle() {
        guard isListening, isForeground, autoSendCountdown == nil else { return }
        teardownCapture()
        cycleID += 1
        let activeCycle = cycleID
        latestPartialForCycle = ""

        guard let recognizer, recognizer.isAvailable else {
            pauseDueTo(.unavailable, note: "系统语音识别暂不可用")
            return
        }

        do {
            let session = AVAudioSession.sharedInstance()
            try session.setCategory(.playAndRecord, mode: .default, options: [.defaultToSpeaker, .allowBluetooth, .duckOthers])
            try session.setActive(true)

            let request = SFSpeechAudioBufferRecognitionRequest()
            request.shouldReportPartialResults = true
            request.addsPunctuation = true
            if preferOnDevice && recognizer.supportsOnDeviceRecognition {
                request.requiresOnDeviceRecognition = true
            }
            recognitionRequest = request

            let inputNode = audioEngine.inputNode
            let format = inputNode.outputFormat(forBus: 0)
            guard format.sampleRate > 0 else {
                throw NSError(domain: "RemoteVoiceController", code: -1, userInfo: [NSLocalizedDescriptionKey: "未检测到有效音频输入设备"])
            }
            let box = SpeechAudioTapBox(request: request) { [weak self] level in
                Task { @MainActor [weak self] in
                    guard let self, self.cycleID == activeCycle, self.isListening else { return }
                    self.audioLevel = level
                }
            }
            inputNode.removeTap(onBus: 0)
            inputNode.installTap(onBus: 0, bufferSize: 1024, format: format) { @Sendable buffer, _ in
                box.handleBuffer(buffer)
            }
            audioEngine.prepare()
            try audioEngine.start()

            // Arm silence timeout if user says nothing for 10 seconds in this cycle.
            armSilenceCommitTimer(cycle: activeCycle, seconds: 10.0, hadSpeech: false)

            recognitionTask = recognizer.recognitionTask(with: request) { @Sendable [weak self] result, error in
                let text = result?.bestTranscription.formattedString ?? ""
                let isFinal = result?.isFinal ?? false
                let errDesc = error?.localizedDescription
                Task { @MainActor [weak self] in
                    self?.handleRecognitionCallback(cycle: activeCycle, text: text, isFinal: isFinal, errorDescription: errDesc)
                }
            }
        } catch {
            teardownCapture()
            pauseDueTo(.audioInterruption, note: "无法启动麦克风：\(error.localizedDescription)")
        }
    }

    private func handleRecognitionCallback(cycle: Int, text: String, isFinal: Bool, errorDescription: String?) {
        guard cycle == cycleID, isListening else { return }
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty {
            latestPartialForCycle = trimmed
            partialTranscript = trimmed
            // Reset 1.6s end-of-utterance silence timer after new speech arrives.
            armSilenceCommitTimer(cycle: cycle, seconds: 1.6, hadSpeech: true)
        }
        if isFinal {
            commitCycleUtterance(cycle: cycle, utterance: trimmed.isEmpty ? latestPartialForCycle : trimmed)
            return
        }
        if let errorDescription {
            if !latestPartialForCycle.isEmpty {
                commitCycleUtterance(cycle: cycle, utterance: latestPartialForCycle)
            } else if !preferOnDevice, let recognizer, recognizer.supportsOnDeviceRecognition {
                preferOnDevice = true
                statusNote = "已自动切换本机离线语音识别，请继续说话…"
                teardownCapture(deactivateSession: false)
                scheduleNextCycle(delayMs: 250)
            } else {
                handleCycleSilence(cycle: cycle, fallbackNote: "语音识别暂停：\(errorDescription)")
            }
        }
    }

    private func armSilenceCommitTimer(cycle: Int, seconds: Double, hadSpeech: Bool) {
        silenceCommitTask?.cancel()
        silenceCommitTask = Task { @MainActor [weak self] in
            do { try await Task.sleep(for: .seconds(seconds)) }
            catch { return }
            guard let self, self.cycleID == cycle, self.isListening else { return }
            if hadSpeech && !self.latestPartialForCycle.isEmpty {
                self.commitCycleUtterance(cycle: cycle, utterance: self.latestPartialForCycle)
            } else {
                self.handleCycleSilence(cycle: cycle, fallbackNote: nil)
            }
        }
    }

    private func commitCycleUtterance(cycle: Int, utterance: String) {
        guard cycle == cycleID, isListening else { return }
        cycleID += 1
        teardownCapture(deactivateSession: !policy.continuousMode)
        partialTranscript = ""
        audioLevel = 0
        latestPartialForCycle = ""

        let canDispatch = canDispatchNow?() ?? false
        let outcome = policy.acceptFinalUtterance(utterance, canDispatchNow: canDispatch)
        switch outcome {
        case .ignored:
            handleCycleSilence(cycle: cycleID, fallbackNote: nil)
        case .appendAndContinue(let updated):
            draft = updated
            statusNote = "已追加，继续聆听下一句…"
            scheduleNextCycle(delayMs: 320)
        case .appendAndIdle(let updated):
            draft = updated
            statusNote = "识别完成，可继续说话或发送"
            finishListening()
        case .scheduleAutoSend(let updated):
            draft = updated
            startAutoSendCountdown()
        }
    }

    private func handleCycleSilence(cycle: Int, fallbackNote: String?) {
        guard cycle == cycleID, isListening else { return }
        cycleID += 1
        teardownCapture()
        partialTranscript = ""
        audioLevel = 0

        if policy.recordSilenceTimeout() {
            statusNote = "等待说话中…（连续监听 \(policy.consecutiveSilence)/\(ContinuousVoicePolicy.maxConsecutiveSilence)）"
            scheduleNextCycle(delayMs: 320)
        } else {
            statusNote = fallbackNote ?? "连续静默已暂停收音，轻点「开始说话」继续"
            finishListening()
        }
    }

    private func startAutoSendCountdown() {
        autoSendTask?.cancel()
        autoSendCountdown = 2
        statusNote = "2 秒后自动发送给电脑…"
        autoSendTask = Task { @MainActor [weak self] in
            for remaining in stride(from: 2, through: 1, by: -1) {
                guard let self, !Task.isCancelled else { return }
                self.autoSendCountdown = remaining
                do { try await Task.sleep(for: .seconds(1)) }
                catch { return }
            }
            guard let self, !Task.isCancelled else { return }
            self.dispatchNowFromAutoSend()
        }
    }

    private func scheduleNextCycle(delayMs: UInt64) {
        restartTask?.cancel()
        restartTask = Task { @MainActor [weak self] in
            do { try await Task.sleep(for: .milliseconds(delayMs)) }
            catch { return }
            self?.beginRecognitionCycle()
        }
    }

    private func pauseDueTo(_ reason: ContinuousVoicePauseReason, note: String) {
        guard isListening || isSpeakingReply else { return }
        cancelAutoSend(resumeIfListening: false)
        cycleID += 1
        teardownCapture()
        policy.handleInterruption(reason)
        partialTranscript = ""
        audioLevel = 0
        statusNote = note
        finishListening()
    }

    private func teardownCapture(deactivateSession: Bool = true) {
        silenceCommitTask?.cancel()
        silenceCommitTask = nil
        restartTask?.cancel()
        restartTask = nil
        recognitionTask?.cancel()
        recognitionTask = nil
        recognitionRequest?.endAudio()
        recognitionRequest = nil
        if audioEngine.isRunning {
            audioEngine.stop()
        }
        audioEngine.inputNode.removeTap(onBus: 0)
        if deactivateSession {
            try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
        }
    }

    private func installAudioSessionObservers() {
        let nc = NotificationCenter.default
        let interruptObs = nc.addObserver(forName: AVAudioSession.interruptionNotification, object: nil, queue: .main) { [weak self] note in
            let typeRaw = note.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt
            let wasSuspended = (note.userInfo?[AVAudioSessionInterruptionWasSuspendedKey] as? Bool) ?? false
            Task { @MainActor [weak self] in
                guard let self, let typeRaw,
                      let type = AVAudioSession.InterruptionType(rawValue: typeRaw) else { return }
                if type == .began {
                    guard !wasSuspended && (self.isListening || self.isSpeakingReply) else { return }
                    self.pauseDueTo(.audioInterruption, note: "检测到通话或其他音频占用，已暂停收音（需手动恢复）")
                } else {
                    self.policy.handleRecoverySignal()
                }
            }
        }
        let routeObs = nc.addObserver(forName: AVAudioSession.routeChangeNotification, object: nil, queue: .main) { [weak self] note in
            let reasonRaw = note.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt
            Task { @MainActor [weak self] in
                guard let self, let reasonRaw,
                      let reason = AVAudioSession.RouteChangeReason(rawValue: reasonRaw) else { return }
                if reason == .oldDeviceUnavailable {
                    self.pauseDueTo(.routeChanged, note: "音频设备已断开，已暂停收音（需手动恢复）")
                }
            }
        }
        observerBag.add(interruptObs)
        observerBag.add(routeObs)
    }

    private func requestMicPermission() async -> Bool {
        switch AVAudioApplication.shared.recordPermission {
        case .granted: return true
        case .denied: return false
        case .undetermined: return await AVAudioApplication.requestRecordPermission()
        @unknown default: return false
        }
    }

    private func requestSpeechPermission() async -> Bool {
        switch SFSpeechRecognizer.authorizationStatus() {
        case .authorized: return true
        case .denied, .restricted: return false
        case .notDetermined:
            return await withCheckedContinuation { continuation in
                SFSpeechRecognizer.requestAuthorization { @Sendable status in
                    continuation.resume(returning: status == .authorized)
                }
            }
        @unknown default: return false
        }
    }

    private func sanitizeForSpeech(_ raw: String) -> String {
        let noCode = raw.replacingOccurrences(of: "```[\\s\\S]*?```", with: " 代码片段已略 ", options: .regularExpression)
        let compact = noCode.replacingOccurrences(of: "\\s+", with: " ", options: .regularExpression)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard compact.count > 180 else { return compact }
        return String(compact.prefix(179)) + "…"
    }
}
