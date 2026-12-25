import AIPetCore
import Network
import PhotosUI
import ReplayKit
import SwiftUI

@MainActor
final class PhoneScreen: ObservableObject {
    enum Mode { case off, preparing, picker, live, photo }
    @Published private(set) var mode = Mode.off
    @Published private(set) var message = ""
    @Published private(set) var sending = false
    @Published private(set) var fresh = false
    private(set) var generation = UUID()
    private var listener: NWListener?
    private var connection: NWConnection?
    private var link: ScreenLink?
    private var frame: Data?
    private var sampledAt: TimeInterval = 0
    private var voiceAfter: TimeInterval = 0
    private var until: TimeInterval = 0
    private var deadline: Task<Void, Never>?
    private var expireFrame: Task<Void, Never>?
    private var upload: Task<String, Error>?
    private var requestID = UUID()
    private var accessGroup: String?

    var enabled: Bool { mode == .live || mode == .photo }
    var freshForVoice: Bool {
        fresh && (mode == .photo || (mode == .live && sampledAt > voiceAfter && ScreenLink.isFresh(captured: sampledAt)))
    }

    func voiceDidUnmute() {
        // Compare capture time, not arrival time. Keep the frame for explicit text requests.
        if mode == .live { voiceAfter = ScreenLink.now }
    }

    // Only inspect requested live frames. A black system surface is not a readable page.
    // This is a blank-image check, not a detector for credentials or protected content.
    private nonisolated static func readableLiveFrame(_ jpeg: Data) -> Bool {
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceThumbnailMaxPixelSize: 64
        ]
        guard let source = CGImageSourceCreateWithData(jpeg as CFData, nil),
              let preview = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else {
            return false
        }
        let w = preview.width, h = preview.height
        var pixels = [UInt8](repeating: 0, count: w * h * 4)
        return pixels.withUnsafeMutableBytes { (buffer: UnsafeMutableRawBufferPointer) -> Bool in
            guard let context = CGContext(data: buffer.baseAddress, width: w, height: h, bitsPerComponent: 8,
                                          bytesPerRow: w * 4, space: CGColorSpaceCreateDeviceRGB(),
                                          bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue) else { return false }
            context.draw(preview, in: CGRect(x: 0, y: 0, width: w, height: h))
            // One bright pixel can bleed across its entire JPEG block.
            var minX = w, minY = h, maxX = -1, maxY = -1
            for y in (h / 8)..<(h * 7 / 8) {
                for x in (w / 8)..<(w * 7 / 8) {
                    let p = (y * w + x) * 4
                    if max(buffer[p], buffer[p+1], buffer[p+2]) > 4 {
                        minX = min(minX, x)
                        maxX = max(maxX, x)
                        minY = min(minY, y)
                        maxY = max(maxY, y)
                        if max(maxX - minX, maxY - minY) >= 8 { return true }
                    }
                }
            }
            return false
        }
    }

    func label(muted: Bool) -> String {
        if sending { return "正在发送一张图" }
        switch mode {
        case .live:
            if muted { return "系统仍在共享 · 语音不发图" }
            return freshForVoice ? "共享中 · 提问时发图" : "共享中 · 等待新画面"
        case .photo: return "已选一张 · 2 分钟内有效"
        case .picker: return "等待系统授权或首帧"
        case .preparing: return "正在准备画面"
        case .off: return "看手机屏幕"
        }
    }

    func cancelObservation() {
        requestID = UUID()
        upload?.cancel()
        upload = nil
        if sending { sending = false }
    }

    func stop(_ reason: String = "") {
        generation = UUID()
        cancelObservation()
        deadline?.cancel()
        deadline = nil
        expireFrame?.cancel()
        expireFrame = nil
        listener?.cancel()
        listener = nil
        connection?.cancel()
        connection = nil
        if let accessGroup { ScreenLink.remove(group: accessGroup) }
        accessGroup = nil
        link = nil
        frame = nil
        fresh = false
        sampledAt = 0
        voiceAfter = 0
        until = 0
        mode = .off
        message = reason
    }

    private func setDeadline(_ seconds: TimeInterval) {
        deadline?.cancel()
        let end = ScreenLink.now + seconds
        let id = generation
        until = end
        deadline = Task { [weak self] in
            do { try await Task.sleep(for: .seconds(seconds)) } catch { return }
            guard let self, !Task.isCancelled, self.generation == id, self.until == end else { return }
            self.stop("本次共享已到期，请重新开启。")
        }
    }

    func prepareBroadcast() {
        guard mode == .off else { return }
        stop()
        guard let group = Bundle.main.object(forInfoDictionaryKey: "PhoneScreenAccessGroup") as? String,
              let bundleID = Bundle.main.bundleIdentifier, group.hasSuffix("." + bundleID + ".screen"),
              !group.contains("$(") else {
            message = "此版本没有共享签名，可改选截图。"
            return
        }
        do {
            let parameters = NWParameters.tcp
            parameters.requiredLocalEndpoint = .hostPort(host: "127.0.0.1", port: .any)
            let server = try NWListener(using: parameters)
            listener = server
            mode = .preparing
            setDeadline(ScreenLink.startWindow)
            server.stateUpdateHandler = { [weak self, weak server] state in
                Task { @MainActor in
                    guard let self, let server, self.listener === server else { return }
                    switch state {
                    case .ready:
                        guard self.link == nil, let port = server.port?.rawValue, port != 0 else {
                            self.stop("本机连接不可用，请改选截图。")
                            return
                        }
                        let ticket = ScreenLink(port: port)
                        guard ticket.publish(group: group) else {
                            self.stop("当前签名不支持共享，请改选截图。")
                            return
                        }
                        self.link = ticket
                        self.accessGroup = group
                        self.mode = .picker
                    case .failed: self.stop("本机连接不可用，请改选截图。")
                    default: break
                    }
                }
            }
            server.newConnectionHandler = { [weak self, weak server] channel in
                Task { @MainActor in
                    guard let self, let server, self.listener === server, self.link != nil,
                          self.connection == nil, self.mode == .picker else { channel.cancel(); return }
                    self.connection = channel
                    channel.start(queue: .main)
                    self.read(channel)
                }
            }
            server.start(queue: .main)
        } catch { stop("无法准备系统共享，请改选截图。") }
    }

    private func read(_ channel: NWConnection, length: Int? = nil) {
        let count = length ?? 4
        channel.receive(minimumIncompleteLength: count, maximumLength: count) { [weak self] data, _, closed, error in
            Task { @MainActor in
                guard let self, self.connection === channel else { return }
                guard !closed, error == nil, let data, data.count == count, ScreenLink.now < self.until else {
                    self.stop("屏幕共享已结束。")
                    return
                }
                if length == nil {
                    let size = data.withUnsafeBytes { Int($0.loadUnaligned(as: UInt32.self).bigEndian) }
                    guard (37...ScreenLink.maxBytes).contains(size) else { self.stop(); return }
                    self.read(channel, length: size)
                    return
                }
                guard let sample = self.link?.open(data, after: self.sampledAt) else {
                    self.stop("未收到有效的新画面，共享已停止。")
                    return
                }
                if self.mode == .picker {
                    self.listener?.cancel()
                    self.listener = nil
                    self.mode = .live
                    self.setDeadline(ScreenLink.maxDuration)
                }
                self.replaceLiveFrame(sample.jpeg, captured: sample.captured)
                self.read(channel)
            }
        }
    }

    private func replaceLiveFrame(_ jpeg: Data, captured: TimeInterval) {
        expireFrame?.cancel()
        let id = generation
        sampledAt = captured
        frame = jpeg
        if !fresh { fresh = true }
        // Capture only the timestamp and grant. Do not retain the previous JPEG in a timer.
        expireFrame = ScreenLink.scheduleExpiry(captured: captured) { [weak self] in
            guard let self, self.mode == .live, self.generation == id, self.sampledAt == captured else { return }
            self.frame = nil
            self.fresh = false
            self.expireFrame = nil
            // Keep sampledAt until teardown to reject replay of this frame.
        }
    }

    func select(_ item: PhotosPickerItem) async {
        guard mode == .off else { return }
        stop()
        let current = generation
        mode = .preparing
        let data = try? await item.loadTransferable(type: Data.self)
        guard current == generation, !Task.isCancelled else { return }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: 1440
        ]
        guard let data, data.count <= 32 * 1024 * 1024,
              let image = CGImageSourceCreateWithData(data as CFData, nil),
              let thumbnail = CGImageSourceCreateThumbnailAtIndex(image, 0, options as CFDictionary),
              let jpeg = UIImage(cgImage: thumbnail).jpegData(compressionQuality: 0.74),
              jpeg.count <= ScreenLink.maxBytes else {
            stop("无法读取图片，或图片过大，请选择另一张截图。")
            return
        }
        frame = jpeg
        fresh = true
        mode = .photo
        setDeadline(120)
    }

    /// Native text and voice share one cancellation boundary. Neither a model tool
    /// nor a web page can start a broadcast or read the Keychain rendezvous.
    func ask(token: String, question: String, role: String? = nil, history: [[String: String]] = []) async throws -> String {
        guard enabled, fresh, !sending, let frame, ScreenLink.now < until,
              role != nil || freshForVoice,
              mode == .photo || ScreenLink.isFresh(captured: sampledAt),
              !token.isEmpty, token == KeepworkAuthBridge.currentToken,
              UIApplication.shared.isProtectedDataAvailable else { throw CompanionText.Failure.invalid }
        let id = UUID()
        let captureTime = sampledAt
        let live = mode == .live
        requestID = id
        let body: Data
        if let role {
            body = try CompanionText.request(question: question, role: role, history: history, screenJPEG: frame)
        } else {
            body = try CompanionText.screenRequest(question: question, screenJPEG: frame)
        }
        try Task.checkCancellation()
        let task = Task {
            try Task.checkCancellation()
            if live {
                let readable = await Task.detached { Self.readableLiveFrame(frame) }.value
                try Task.checkCancellation()
                guard readable else { throw CompanionText.Failure.invalid }
            }
            let now = ScreenLink.now
            // Freshness must refer to the actual JPEG already encoded in body.
            guard self.requestID == id, self.enabled, self.fresh, now < self.until,
                  UIApplication.shared.isProtectedDataAvailable,
                  self.mode == .photo || (self.sampledAt == captureTime && ScreenLink.isFresh(captured: captureTime, now: now)),
                  role != nil || self.freshForVoice,
                  token == KeepworkAuthBridge.currentToken else { throw CancellationError() }
            return try await TextTurnClient.perform(token: token, body: body, vision: role == nil)
        }
        sending = true
        upload = task
        defer { if requestID == id { sending = false; upload = nil } }
        let answer = try await withTaskCancellationHandler { try await task.value } onCancel: { task.cancel() }
        guard requestID == id, !Task.isCancelled, ScreenLink.now < until, UIApplication.shared.isProtectedDataAvailable,
              token == KeepworkAuthBridge.currentToken else { throw CancellationError() }
        return answer
    }
}

private struct SystemScreenPicker: UIViewRepresentable {
    func makeUIView(context: Context) -> RPSystemBroadcastPickerView {
        let view = RPSystemBroadcastPickerView(frame: CGRect(x: 0, y: 0, width: 54, height: 54))
        view.preferredExtension = (Bundle.main.bundleIdentifier ?? "") + ".screen"
        view.showsMicrophoneButton = false
        return view
    }
    func updateUIView(_ uiView: RPSystemBroadcastPickerView, context: Context) {}
}

struct PhoneScreenBanner: View {
    @ObservedObject var screen: PhoneScreen
    var muted = false
    var body: some View {
        if screen.mode != .off {
            let photo = screen.mode == .photo
            let action = photo ? "移除截图" : screen.enabled ? "停止共享" : "取消"
            let generation = screen.generation
            Button {
                if screen.generation == generation { screen.stop() }
            } label: {
                Label(screen.label(muted: muted) + " · " + action,
                      systemImage: photo ? "xmark.circle.fill" : "stop.circle.fill")
                    .font(.footnote.bold()).foregroundStyle(.white).multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, 12).padding(.vertical, 8)
                    .frame(minHeight: 44)
                    .background(Color.red, in: RoundedRectangle(cornerRadius: 18))
                    .contentShape(Rectangle())
            }.buttonStyle(.plain).accessibilityIdentifier("phone-screen-stop")
        }
    }
}

struct PhoneScreenSheet: View {
    @ObservedObject var relay: RemoteRelayCoordinator
    @ObservedObject var engine: DoubaoRealtimeEngine
    @ObservedObject var screen: PhoneScreen
    @Environment(\.dismiss) private var dismiss
    @State private var item: PhotosPickerItem?

    var body: some View {
        NavigationStack {
            List {
                Section("选择画面") {
                    if !relay.isLoggedIn {
                        Text("请先登录，再开启屏幕共享。")
                    } else if !relay.nativeTextSupported {
                        Text("当前服务暂不支持看屏幕。")
                    } else if engine.isActive || engine.connecting || engine.isPaused || relay.resumeRequested {
                        Text("请先挂断，开启共享后再通话。")
                    } else if screen.mode == .picker {
                        HStack {
                            SystemScreenPicker().frame(width: 54, height: 54)
                            Text("点左侧录屏按钮，选择「白饭军团看屏幕」，再点「开始直播」。")
                        }
                    } else if screen.mode == .preparing {
                        ProgressView("正在准备…")
                    } else if screen.mode == .off {
                        PhotosPicker(selection: $item, matching: .images) {
                            Label("只选一张截图 · 2 分钟内有效", systemImage: "photo")
                        }.accessibilityIdentifier("phone-screen-photo")
                        #if !targetEnvironment(simulator)
                        Button { screen.prepareBroadcast() } label: {
                            Label("持续共享手机屏幕 · 最长 10 分钟", systemImage: "iphone")
                        }.accessibilityIdentifier("phone-screen-prepare")
                        Text("约每秒更新一次，本机内存只保留最新一张。新图会替换旧图，超过 2.5 秒或停止共享时自动清除。切到其他应用前请先开始语音。").font(.footnote)
                        #else
                        Text("持续共享需在真机上使用。").font(.footnote)
                        #endif
                    }
                    if !screen.message.isEmpty { Text(screen.message).foregroundStyle(.secondary) }
                }.disabled(relay.switching || relay.sendingText)
                if screen.mode != .off {
                    Button(screen.mode == .photo ? "移除截图" : "取消共享", role: .destructive) { screen.stop(); dismiss() }
                }
                Section("什么时候发图？") {
                    Text("语音需要看图时，或每次在通话外发送陪伴文字时，会把一张图和问题发给 Keepwork 云端模型。")
                    Label("避开密码、验证码和私人通知。已发送的内容无法撤回。", systemImage: "exclamationmark.shield")
                    DisclosureGroup("如何停止？") {
                        Text("点顶部的「移除截图」或「停止共享」。暂停通话、挂断或离开陪伴页也会停止。")
                        Text("静音会停止语音发图，系统仍可能更新画面。网页聊天和电脑任务不会自动附图。")
                    }
                }
            }
            .navigationTitle("看手机屏幕")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("关闭") { if !screen.enabled { screen.stop() }; dismiss() }
                }
            }
            .task(id: item) { if let item { await screen.select(item); self.item = nil } }
            .onChange(of: screen.mode) { _, _ in if screen.enabled { dismiss() } }
            .interactiveDismissDisabled(screen.mode != .off)
        }
    }
}

struct ClassicPhoneScreen: View {
    @ObservedObject var relay: RemoteRelayCoordinator
    @ObservedObject var engine: DoubaoRealtimeEngine
    @ObservedObject var screen: PhoneScreen
    @State private var show = false

    var body: some View {
        VStack(spacing: 8) {
            if screen.mode == .off {
                Button("看手机屏幕", systemImage: "iphone") { show = true }
                    .font(.footnote.bold())
                    .disabled(relay.switching || relay.sendingText)
                    .accessibilityIdentifier("phone-screen-open")
            } else {
                PhoneScreenBanner(screen: screen, muted: engine.isMuted)
                if engine.isActive {
                    Text("通话内打字只发文字。看图请取消静音后直接提问。")
                        .font(.caption).foregroundStyle(.secondary)
                }
                if screen.enabled && !engine.isActive && !engine.connecting {
                    HStack {
                        let generation = relay.switchID
                        TextField("问问这张截图", text: Binding(get: { relay.voiceDraft }, set: { value in
                            if generation == relay.switchID && !relay.switching { relay.saveVoiceDraft(value) }
                        })).textFieldStyle(.roundedBorder)
                        Button("发送") {
                            let grant = screen.generation
                            Task {
                                guard generation == relay.switchID, grant == screen.generation else { return }
                                await relay.sendCompanionText()
                            }
                        }.disabled(!screen.fresh || relay.voiceDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    }.disabled(relay.sendingText || relay.switching)
                }
            }
        }
        .sheet(isPresented: $show) {
            PhoneScreenSheet(relay: relay, engine: engine, screen: screen)
        }
    }
}
