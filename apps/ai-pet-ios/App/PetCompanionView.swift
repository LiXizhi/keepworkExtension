import SwiftUI
import ActivityKit
import ImageIO
import UIKit
import AIPetCore

@MainActor
final class PetCompanionModel: ObservableObject {
    @Published var activity: Activity<PetActivityAttributes>?
    @Published var status = "开启一段专注时光，让小伴陪着你。"
    @Published var busy = false
    @Published var messages: [String] = []

    func restore() async {
        let hadActivity = activity != nil || Activity<PetActivityAttributes>.activities.contains { !$0.attributes.isStandby && !$0.attributes.isRemoteTask }
        for item in Activity<PetActivityAttributes>.activities where !item.attributes.isStandby && !item.attributes.isRemoteTask {
            if item.content.state.endsAt <= Date() || item.content.state.ended {
                await item.end(nil, dismissalPolicy: .immediate)
            }
        }
        activity = Activity<PetActivityAttributes>.activities.first {
            !$0.attributes.isStandby && !$0.attributes.isRemoteTask && $0.activityState == .active && $0.content.state.endsAt > Date()
        }
        if activity != nil {
            status = "陪伴已开启。回到主屏幕查看灵动岛，锁屏查看陪伴卡片。"
        } else if hadActivity {
            status = "这段陪伴已结束，随时可以再来。"
        }
    }

    func start(minutes: Int) async {
        guard !busy else { return }
        busy = true
        defer { busy = false }
        await restore()
        guard activity == nil else { return }
        guard ActivityAuthorizationInfo().areActivitiesEnabled else {
            status = "实时活动未开启。可在系统设置中允许，或直接进入宠物聊天。"
            return
        }
        let now = Date()
        let state = PetActivityAttributes.ContentState(startedAt: now, endsAt: now.addingTimeInterval(Double(minutes * 60)), ended: false)
        do {
            activity = try Activity.request(
                attributes: PetActivityAttributes(petID: "dev-pet", sessionID: UUID().uuidString),
                content: ActivityContent(state: state, staleDate: state.endsAt), pushType: nil)
            status = "陪伴已开启。回到主屏幕查看灵动岛，锁屏查看陪伴卡片。"
        } catch {
            status = "暂时无法开启实时活动：\(error.localizedDescription)"
        }
    }

    func stop() async {
        guard !busy else { return }
        busy = true
        defer { busy = false }
        for item in Activity<PetActivityAttributes>.activities where !item.attributes.isStandby && !item.attributes.isRemoteTask {
            var state = item.content.state
            state.ended = true
            await item.end(ActivityContent(state: state, staleDate: nil), dismissalPolicy: .immediate)
        }
        activity = nil
        status = "这段陪伴已结束，随时可以再来。"
    }
}

struct PetCompanionView: View {
    @Binding var pendingLink: URL?
    @ObservedObject var relay: RemoteRelayCoordinator
    @StateObject private var model = PetCompanionModel()
    @Environment(\.scenePhase) private var scenePhase
    @State private var minutes = 25
    private enum Sheet: String, Identifiable { case chat, remote, tools, gallery; var id: String { rawValue } }
    @State private var sheet: Sheet?
    @State private var linkWarning = false
    private let ink = Color(red: 0.15, green: 0.23, blue: 0.22)

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 24) {
                    HStack {
                        Label(BrandConfig.shared.displayName, systemImage: "sparkle").font(.headline)
                        Spacer()

                    }
                    VStack(alignment: .leading, spacing: 8) {
                        Text("把陪伴，\n放在离你最近的地方。").font(.system(size: 32, weight: .bold, design: .rounded))
                        Text("\(FeiyuRole.displayName(relay.roleID)) · 你的 AI 桌宠搭子").foregroundStyle(.secondary)
                    }
                    PetAnimRotationView(relay: relay, compact: false)
                        .frame(maxWidth: .infinity)
                        .frame(height: 300)
                        .background(.white.opacity(0.65), in: RoundedRectangle(cornerRadius: 32))
                    Button { sheet = .remote } label: {
                        HStack(spacing: 12) {
                            VStack(alignment: .leading, spacing: 4) {
                                HStack(spacing: 6) {
                                    Label("远程电脑 & 灵动岛同步", systemImage: "desktopcomputer")
                                        .font(.headline)
                                    if let count = relay.snapshot?.pending.count, count > 0 {
                                        Text("⚠ \(count)")
                                            .font(.caption2.bold())
                                            .padding(.horizontal, 6)
                                            .padding(.vertical, 2)
                                            .background(Color.orange.opacity(0.2), in: Capsule())
                                            .foregroundStyle(.orange)
                                    }
                                }
                                Text(relay.activeHost == nil
                                     ? "配对 Tailscale 中继，派活给 Codex / Antigravity 并同步灵动岛"
                                     : "\(relay.activeHost?.label ?? "") · \(FeiyuRole.displayName(relay.roleID)) · \(relay.liveActivityActive ? "灵动岛同步中" : relay.statusMessage)")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                    .multilineTextAlignment(.leading)
                                    .lineLimit(2)
                            }
                            Spacer()
                            Image(systemName: "arrow.up.right")
                                .font(.headline)
                        }
                        .padding(18)
                        .background(.white, in: RoundedRectangle(cornerRadius: 22))
                    }
                    .accessibilityIdentifier("open-remote-console")
                    VStack(alignment: .leading, spacing: 16) {
                        Label("陪你专注一会儿", systemImage: "leaf.fill").font(.title3.bold())
                        Picker("陪伴时长", selection: $minutes) {
                            Text("25 分钟").tag(25)
                            Text("50 分钟").tag(50)
                        }.pickerStyle(.segmented).disabled(model.activity != nil)
                        if let activity = model.activity {
                            HStack {
                                Text("陪伴中")
                                Spacer()
                                Text(timerInterval: activity.content.state.startedAt...activity.content.state.endsAt, countsDown: true)
                                    .monospacedDigit().frame(width: 80)
                            }.font(.headline)
                            Button("结束陪伴") { Task { await model.stop() } }
                                .buttonStyle(.bordered).accessibilityIdentifier("end-companion")
                        } else {
                            Button { Task { await model.start(minutes: minutes) } } label: {
                                Label("开启灵动岛陪伴", systemImage: "sparkles").foregroundStyle(.white).frame(maxWidth: .infinity).padding(.vertical, 8)
                            }.buttonStyle(.borderedProminent).accessibilityIdentifier("start-companion")
                        }
                        Text(model.status).font(.footnote).foregroundStyle(.secondary)
                    }.padding(20).background(.white, in: RoundedRectangle(cornerRadius: 24))
                    Button { sheet = .chat } label: {
                        HStack {
                            Label("和小伴聊聊", systemImage: "bubble.left.and.bubble.right.fill")
                            Spacer()
                            Image(systemName: "arrow.up.right")
                        }.font(.headline).padding(20).background(ink.opacity(0.08), in: RoundedRectangle(cornerRadius: 20))
                    }.accessibilityIdentifier("open-pet-chat")
                    Text("从灵动岛或锁屏卡片轻点回来，即可聊天。\n当前对话为本地脚本演示，不使用麦克风或联网。")
                        .font(.footnote).foregroundStyle(.secondary)
                    Button { sheet = .gallery } label: {
                        Label("工作动作图册", systemImage: "rectangle.stack")
                            .font(.headline).frame(maxWidth: .infinity, alignment: .leading)
                            .padding(20).background(.white, in: RoundedRectangle(cornerRadius: 20))
                    }.accessibilityIdentifier("open-work-gallery")
                    Button("开发工具 · \(Development.version)") { sheet = .tools }.font(.caption)
                }.padding(24)
            }
            .background(Color(red: 0.93, green: 0.96, blue: 0.92))
            .foregroundStyle(ink).tint(ink)
            .sheet(item: $sheet) { destination in
                switch destination {
                case .chat: PetChatView(model: model, relay: relay)
                case .remote: RemoteAgentView(relay: relay)
                case .tools: DevelopmentView()
                case .gallery: WorkGalleryView()
                }
            }
            .alert("无法打开此链接", isPresented: $linkWarning) { Button("好", role: .cancel) {} } message: { Text("请从 AI Pet 实时活动进入聊天或远程控制台。") }
            .task(id: pendingLink) {
                guard let url = pendingLink else { return }
                pendingLink = nil
                if url.absoluteString == PetActivityAttributes.chatURL.absoluteString {
                    sheet = .chat
                } else if url.absoluteString == PetActivityAttributes.remoteTaskURL.absoluteString
                            || url.absoluteString == PetActivityAttributes.approvalURL.absoluteString {
                    sheet = .remote
                    Task { await relay.focusPendingApprovalFromLiveSummary() }
                } else if WidgetLink.accepts(url) {
                    sheet = .tools
                } else { linkWarning = true }
            }
            .task(id: scenePhase) {
                if scenePhase == .active { await model.restore() }
            }
            .task(id: model.activity?.id) {
                guard let activity = model.activity else { return }
                for await state in activity.activityStateUpdates {
                    if Task.isCancelled { return }
                    if state == .ended || state == .dismissed || state == .stale {
                        await model.restore()
                    }
                }
            }
            .task(id: model.activity?.content.state.endsAt) {
                guard let deadline = model.activity?.content.state.endsAt else { return }
                // Suspended apps reconcile on return; WidgetKit displays stale completion meanwhile.
                do { try await Task.sleep(for: .seconds(max(0, deadline.timeIntervalSinceNow))) }
                catch { return }
                await model.restore()
            }
        }
        .disabled(model.busy)
    }
}

private struct PetChatView: View {
    @ObservedObject var model: PetCompanionModel
    @ObservedObject var relay: RemoteRelayCoordinator
    @StateObject private var realtime = DoubaoRealtimeEngine()
    @Environment(\.dismiss) private var dismiss
    @State private var draft = ""

    private var petPose: DemoPose {
        switch realtime.state {
        case "listening": return .listening
        case "thinking": return .thinking
        case "speaking": return .speaking
        case "paused": return .sleeping
        case "failed": return .error
        default: return .happy
        }
    }

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                HStack(spacing: 8) {
                    Circle()
                        .fill(realtime.isActive ? (realtime.isPaused ? Color.orange : Color.teal) : Color.secondary.opacity(0.4))
                        .frame(width: 8, height: 8)
                    Text(realtime.statusLine)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(2)
                    Spacer()
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 10)
                .background(.bar)

                if !realtime.pendingMacApprovalNotice.isEmpty {
                    HStack(spacing: 8) {
                        Image(systemName: "hand.raised.fill").foregroundStyle(.orange)
                        Text(realtime.pendingMacApprovalNotice).font(.caption).lineLimit(2)
                        Spacer()
                        Button("清除") { realtime.pendingMacApprovalNotice = "" }.font(.caption2)
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 8)
                    .background(Color.orange.opacity(0.14))
                }

                ScrollViewReader { proxy in
                    ScrollView {
                        VStack(alignment: .leading, spacing: 14) {
                            DeveloperPetView(
                                pose: petPose,
                                mouth: realtime.state == "speaking" ? realtime.outputLevel : 0,
                                locale: .simplifiedChinese
                            )
                            .frame(height: 180)
                            .frame(maxWidth: .infinity)

                            // Voice call control bar (background & lock-screen capable Doubao S2S 3.0 Pro)
                            HStack(spacing: 10) {
                                if !realtime.isActive {
                                    Button {
                                        Task {
                                            let vaultInstructions = await relay.fetchVoiceVaultInstructions()
                                            await realtime.startCall(
                                                instructions: vaultInstructions,
                                                enableMacTools: relay.activeHost != nil
                                            )
                                        }
                                    } label: {
                                        Label("开启豆包实时语音通话", systemImage: "phone.fill")
                                            .frame(maxWidth: .infinity)
                                    }
                                    .buttonStyle(.borderedProminent)
                                    .tint(.teal)
                                    .accessibilityIdentifier("start-doubao-realtime")
                                } else {
                                    if realtime.isPaused {
                                        Button("继续通话") { realtime.resumeAfterInterruption() }
                                            .buttonStyle(.borderedProminent)
                                            .tint(.teal)
                                    } else {
                                        Button(realtime.isMuted ? "取消静音" : "静音") { realtime.toggleMute() }
                                            .buttonStyle(.bordered)
                                        if realtime.state == "speaking" {
                                            Button("打断") { realtime.triggerBargeIn() }
                                                .buttonStyle(.bordered)
                                                .tint(.orange)
                                        }
                                    }
                                    Button("挂断") {
                                        let recentTurns = realtime.transcript.suffix(4)
                                            .map { ($0.isUser ? "用户：" : "伙伴：") + $0.text }
                                            .joined(separator: " / ")
                                        Task {
                                            await realtime.stopCall()
                                            if !recentTurns.isEmpty {
                                                await relay.recordVoiceVaultReceipt(
                                                    title: "iOS 实时语音对话摘要",
                                                    summary: String(recentTurns.prefix(400)),
                                                    poseHint: "happy"
                                                )
                                            }
                                        }
                                    }
                                    .buttonStyle(.borderedProminent)
                                    .tint(.red)
                                    .accessibilityIdentifier("stop-doubao-realtime")
                                }
                            }

                            if realtime.isActive {
                                ProgressView(value: realtime.audioLevel)
                                    .tint(.teal)
                            }

                            if !realtime.liveUserSubtitle.isEmpty {
                                bubble("🎙 " + realtime.liveUserSubtitle, user: true)
                            }
                            if !realtime.liveAssistantSubtitle.isEmpty {
                                bubble(realtime.liveAssistantSubtitle, user: false)
                            }

                            if realtime.transcript.isEmpty {
                                bubble("我在呢。点上方按钮开启豆包 3.0 Pro 实时语音通话，切到其他应用或锁屏也能继续和我聊，需要时我可以直接帮你操控配对的 Mac。", user: false)
                            } else {
                                ForEach(realtime.transcript) { entry in
                                    bubble(entry.text, user: entry.isUser).id(entry.id)
                                }
                            }
                        }
                        .padding()
                    }
                    .onChange(of: realtime.transcript.count) { _, _ in
                        if let last = realtime.transcript.last {
                            proxy.scrollTo(last.id, anchor: .bottom)
                        }
                    }
                }

                HStack {
                    TextField(
                        realtime.isActive ? "在通话中插发文字指令…" : "开启通话后可语音或文字对话…",
                        text: $draft,
                        axis: .vertical
                    )
                    .lineLimit(1...4)
                    .textFieldStyle(.roundedBorder)
                    .accessibilityIdentifier("chat-input")
                    Button("发送", action: send)
                        .disabled(!realtime.isActive || draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                        .accessibilityIdentifier("send-chat")
                }
                .padding()
                .background(.bar)
            }
            .navigationTitle("小伴 · 豆包实时语音").navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("完成") { dismiss() }
                }
            }
            .onAppear {
                realtime.onExecuteMacTool = { [weak relay] name, args in
                    guard let relay else {
                        return ["ok": false, "error": "远程中继未初始化"]
                    }
                    let summary = await relay.executeVoiceMacTool(name: name, arguments: args)
                    let pending = summary.contains("审批") || summary.contains("确认卡片")
                    return [
                        "ok": true,
                        "status": pending ? "pending_approval" : "completed",
                        "summary": summary,
                    ]
                }
            }
        }
    }

    private func bubble(_ text: String, user: Bool) -> some View {
        HStack {
            if user { Spacer(minLength: 40) }
            Text(text).padding(14).background(user ? Color.teal.opacity(0.16) : Color.gray.opacity(0.1), in: RoundedRectangle(cornerRadius: 18))
            if !user { Spacer(minLength: 40) }
        }
    }

    private func send() {
        let text = String(draft.trimmingCharacters(in: .whitespacesAndNewlines).prefix(1000))
        guard !text.isEmpty else { return }
        realtime.sendTextTurn(text)
        draft = ""
    }
}

// MARK: - Native Animated WebP Decoder & dsh-pet Contextual Rotation View

private enum AnimatedWebPDecoder {
    static func decode(data: Data) -> UIImage? {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil) else { return nil }
        let count = CGImageSourceGetCount(source)
        guard count > 0 else { return nil }
        if count == 1 {
            guard let cg = CGImageSourceCreateImageAtIndex(source, 0, nil) else { return nil }
            return UIImage(cgImage: cg)
        }
        let maxFrames = min(count, 96)
        let step = count > maxFrames ? Double(count) / Double(maxFrames) : 1.0
        var images: [UIImage] = []
        images.reserveCapacity(maxFrames)
        var totalDuration: Double = 0
        for i in 0..<maxFrames {
            let idx = min(count - 1, Int(Double(i) * step))
            guard let cg = CGImageSourceCreateImageAtIndex(source, idx, nil) else { continue }
            images.append(UIImage(cgImage: cg))
            totalDuration += frameDuration(source: source, index: idx) * step
        }
        guard !images.isEmpty else { return nil }
        if images.count == 1 { return images[0] }
        return UIImage.animatedImage(with: images, duration: max(0.4, totalDuration))
    }

    private static func frameDuration(source: CGImageSource, index: Int) -> Double {
        let fallback = 1.0 / 12.0
        guard let props = CGImageSourceCopyPropertiesAtIndex(source, index, nil) as? [CFString: Any] else {
            return fallback
        }
        if let webp = props[kCGImagePropertyWebPDictionary] as? [CFString: Any] {
            if let unclamped = webp[kCGImagePropertyWebPUnclampedDelayTime] as? Double, unclamped > 0.01 {
                return unclamped
            }
            if let delay = webp[kCGImagePropertyWebPDelayTime] as? Double, delay > 0.01 {
                return delay
            }
        }
        if let gif = props[kCGImagePropertyGIFDictionary] as? [CFString: Any] {
            if let unclamped = gif[kCGImagePropertyGIFUnclampedDelayTime] as? Double, unclamped > 0.01 {
                return unclamped
            }
            if let delay = gif[kCGImagePropertyGIFDelayTime] as? Double, delay > 0.01 {
                return delay
            }
        }
        return fallback
    }
}

private struct AnimatedWebPImageView: UIViewRepresentable {
    let image: UIImage

    func makeUIView(context: Context) -> UIImageView {
        let view = UIImageView()
        view.contentMode = .scaleAspectFit
        view.clipsToBounds = true
        view.backgroundColor = .clear
        view.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        view.setContentCompressionResistancePriority(.defaultLow, for: .vertical)
        view.image = image
        return view
    }

    func updateUIView(_ uiView: UIImageView, context: Context) {
        if uiView.image !== image {
            uiView.image = image
        }
    }
}

/// Live AINiangAssets ~200-WebP pet viewer adopting dsh-pet's contextual rotation rules
/// (status / dialogue / task keywords / tap reactions, non-repeating).
struct PetAnimRotationView: View {
    @ObservedObject var relay: RemoteRelayCoordinator
    var compact: Bool = false

    @State private var currentAction: String = ""
    @State private var currentLabel: String = ""
    @State private var animatedImage: UIImage?
    @State private var lastContextSignature: String = ""
    @State private var loadGeneration: Int = 0

    private var pool: PetDshRotationPool {
        relay.petManifest?.pool(for: relay.roleID) ?? PetDshRotationPool()
    }

    private var workSlot: String {
        if relay.voiceListening { return "listening" }
        guard let snap = relay.snapshot else { return "idle" }
        if !snap.pending.isEmpty || snap.status == "waiting" { return "waiting" }
        if snap.status == "starting" { return "thinking" }
        if snap.status == "running" {
            let act = snap.workHint.action.lowercased()
            if act == "research" || act == "analysis" || act == "planning" { return "thinking" }
            return "working"
        }
        if snap.status == "completed" { return "success" }
        if snap.status == "error" || snap.status == "failed" || snap.status == "uncertain" { return "error" }
        return "idle"
    }

    private var contextText: String {
        var parts: [String] = []
        if let hint = relay.snapshot?.workHint {
            if !hint.action.isEmpty { parts.append(hint.action) }
            if !hint.summary.isEmpty { parts.append(hint.summary) }
        }
        if let lastMsg = relay.snapshot?.messages.last {
            if !lastMsg.text.isEmpty { parts.append(String(lastMsg.text.prefix(120))) }
            if !lastMsg.title.isEmpty { parts.append(lastMsg.title) }
        }
        if !relay.statusMessage.isEmpty { parts.append(relay.statusMessage) }
        return parts.joined(separator: " ")
    }

    private var fallbackPose: DemoPose {
        switch workSlot {
        case "listening": return .listening
        case "thinking", "working", "waiting": return .thinking
        case "success": return .happy
        case "error": return .error
        default: return .happy
        }
    }

    private var contextSignature: String {
        let lastID = relay.snapshot?.messages.last?.id ?? ""
        return "\(relay.roleID)|\(workSlot)|\(relay.snapshot?.workHint.action ?? "")|\(lastID)|\(pool.allActions.count)"
    }

    var body: some View {
        ZStack(alignment: .bottom) {
            Group {
                if let img = animatedImage {
                    AnimatedWebPImageView(image: img)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                        .padding(compact ? 4 : 16)
                } else {
                    DeveloperPetView(pose: fallbackPose, mouth: 0, locale: .simplifiedChinese)
                        .padding(compact ? 2 : 12)
                }
            }
            .contentShape(Rectangle())
            .onTapGesture {
                triggerClickReaction()
            }

            if !compact && (!currentLabel.isEmpty || pool.ainiangActionCount > 0) {
                HStack(spacing: 6) {
                    if !currentLabel.isEmpty {
                        Text(currentLabel)
                            .font(.caption2.weight(.semibold))
                    }
                    if pool.ainiangActionCount > 0 {
                        Text("· \(pool.ainiangActionCount) 动作轮播")
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                    }
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 4)
                .background(.ultraThinMaterial, in: Capsule())
                .padding(.bottom, 10)
            }
        }
        .task(id: contextSignature) {
            await handleContextChanged()
        }
        .task(id: "\(relay.roleID)|\(workSlot)|\(pool.allActions.count)") {
            await runRotationLoop()
        }
    }

    private func handleContextChanged() async {
        guard !pool.isEmpty else {
            animatedImage = nil
            currentAction = ""
            currentLabel = ""
            return
        }
        let sig = contextSignature
        guard sig != lastContextSignature || animatedImage == nil else { return }
        lastContextSignature = sig
        let next = pickContextualAction(excluding: currentAction)
        await playAction(next)
    }

    private func runRotationLoop() async {
        guard !pool.isEmpty else { return }
        while !Task.isCancelled {
            let slot = workSlot
            let delaySeconds: Double
            if slot == "working" || slot == "thinking" || slot == "waiting" || slot == "listening" {
                delaySeconds = 6.5
            } else {
                delaySeconds = Double.random(in: 8.0...13.0)
            }
            do {
                try await Task.sleep(for: .seconds(delaySeconds))
            } catch {
                return
            }
            if Task.isCancelled { return }
            let next = pickContextualAction(excluding: currentAction)
            await playAction(next)
        }
    }

    private func triggerClickReaction() {
        guard !pool.isEmpty else { return }
        let picked = pool.pickClick(excluding: currentAction)
        Task { await playAction(picked) }
    }

    private func pickContextualAction(excluding: String?) -> String {
        let slot = workSlot
        let ctx = contextText
        switch slot {
        case "listening":
            return pool.pickDialogue(text: ctx, isListening: true, excluding: excluding)
        case "thinking", "working", "waiting", "error":
            return pool.pickWorkStatus(slot: slot, contextText: ctx, excluding: excluding)
        case "success":
            if !ctx.isEmpty {
                return pool.pickDialogue(text: ctx, isListening: false, excluding: excluding)
            }
            return pool.pickWorkStatus(slot: "success", contextText: ctx, excluding: excluding)
        default:
            if let lastMsg = relay.snapshot?.messages.last, lastMsg.role == "assistant", !lastMsg.text.isEmpty,
               currentAction.isEmpty {
                return pool.pickDialogue(text: lastMsg.text, isListening: false, excluding: excluding)
            }
            return pool.pickAmbient(excluding: excluding)
        }
    }

    private func playAction(_ slug: String) async {
        guard !slug.isEmpty else { return }
        let role = relay.roleID
        loadGeneration += 1
        let gen = loadGeneration
        guard let data = await relay.fetchPetSceneData(role: role, action: slug) else { return }
        let decoded = await Task.detached(priority: .userInitiated) {
            AnimatedWebPDecoder.decode(data: data)
        }.value
        guard !Task.isCancelled, gen == loadGeneration, let decoded else { return }
        currentAction = slug
        currentLabel = pool.labelFor(slug)
        animatedImage = decoded

        // Prewarm one upcoming contextual clip in the background for smooth next transition.
        let prewarmSlug = pickContextualAction(excluding: slug)
        if !prewarmSlug.isEmpty && prewarmSlug != slug {
            let coordinator = relay
            Task.detached(priority: .utility) {
                _ = await coordinator.fetchPetSceneData(role: role, action: prewarmSlug)
            }
        }
    }
}
