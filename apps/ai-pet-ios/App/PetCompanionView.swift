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

    // V5 and classic have separate models. Activity.end can suspend across a mode change.
    private static var endingIDs = Set<String>()

    func restore(focusDeadline: Double? = nil, paused: Bool = false) async {
        let items = Activity<PetActivityAttributes>.activities.filter {
            $0.attributes.kind == .companion && !Self.endingIDs.contains($0.id)
        }
        let hadActivity = activity != nil || !items.isEmpty
        // A persisted V5 pause/deadline wins over a card left by an interrupted end.
        let allowed = focusDeadline == nil || items.isEmpty || (!paused && ActivityAuthorizationInfo().areActivitiesEnabled)
        let current = items.first {
            guard allowed, $0.activityState == .active, !$0.content.state.ended,
                  $0.content.state.endsAt > Date() else { return false }
            guard let focusDeadline, focusDeadline > 0 else { return true }
            return abs($0.content.state.endsAt.timeIntervalSince1970 - focusDeadline) < 0.5
        }
        let obsolete = Set(items.compactMap { item -> String? in
            guard item.id != current?.id else { return nil }
            return focusDeadline != nil || item.content.state.endsAt <= Date() || item.content.state.ended ? item.id : nil
        })
        for item in Activity<PetActivityAttributes>.activities where obsolete.contains(item.id) {
            await item.end(nil, dismissalPolicy: .immediate)
        }
        activity = Activity<PetActivityAttributes>.activities.first {
            $0.attributes.kind == .companion && !Self.endingIDs.contains($0.id) &&
            $0.activityState == .active && $0.content.state.endsAt > Date() &&
            !$0.content.state.ended && (focusDeadline == nil || $0.id == current?.id)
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
            clearStoredFocus()
            status = "陪伴已开启。回到主屏幕查看灵动岛，锁屏查看陪伴卡片。"
        } catch {
            status = "暂时无法开启实时活动：\(error.localizedDescription)"
        }
    }

    // A new classic timer or an explicit end supersedes any previous V5 timer.
    private func clearStoredFocus() {
        UserDefaults.standard.removeObject(forKey: "kw.v5.focusDeadline")
        UserDefaults.standard.removeObject(forKey: "kw.v5.focusPaused")
    }

    func stop(preservingPause: Bool = false) async {
        guard !busy else { return }
        if !preservingPause { clearStoredFocus() }
        busy = true
        let ids = Set(Activity<PetActivityAttributes>.activities.compactMap { item in
            item.attributes.kind == .companion && !Self.endingIDs.contains(item.id) ? item.id : nil
        })
        Self.endingIDs.formUnion(ids)
        defer {
            Self.endingIDs.subtract(ids)
            busy = false
        }
        for item in Activity<PetActivityAttributes>.activities where ids.contains(item.id) {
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
                    VoiceStage(relay: relay, realtime: relay.realtime, openConsole: { sheet = .remote }, foreground: sheet == nil)
                    Button { relay.pauseForSelection(); sheet = .remote } label: {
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
                    Text("从灵动岛或锁屏卡片回来，可继续聊天或查看任务。")
                        .font(.footnote).foregroundStyle(.secondary)
                    Button { relay.pauseForSelection(); sheet = .gallery } label: {
                        Label("工作动作图册", systemImage: "rectangle.stack")
                            .font(.headline).frame(maxWidth: .infinity, alignment: .leading)
                            .padding(20).background(.white, in: RoundedRectangle(cornerRadius: 20))
                    }.accessibilityIdentifier("open-work-gallery")
                    Button("开发工具 · \(Development.version)") { relay.pauseForSelection(); sheet = .tools }.font(.caption)
                }.padding(24)
            }
            .background(Color(red: 0.93, green: 0.96, blue: 0.92))
            .foregroundStyle(ink).tint(ink)
            .onChange(of: sheet) { _, page in
                if let page, page != .chat { relay.realtime.phoneScreen.stop() }
            }
            .sheet(item: $sheet) { destination in
                switch destination {
                case .chat:
                    NavigationStack {
                        ScrollView { VoiceStage(relay: relay, realtime: relay.realtime, openConsole: { sheet = .remote }).padding() }
                            .navigationTitle("小伴 · 实时语音")
                            .navigationBarTitleDisplayMode(.inline)
                            .toolbar { Button("完成") { sheet = nil } }
                    }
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
                    relay.pauseForSelection()
                    sheet = .remote
                    Task { await relay.focusPendingApprovalFromLiveSummary() }
                } else if WidgetLink.accepts(url) {
                    relay.pauseForSelection()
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

private struct VoiceBubble: View {
    let text: String
    let user: Bool
    @State private var expanded = false
    @State private var clipped = false

    var body: some View {
        let label = Text((user ? "我  " : "") + text)
            .font(.body)
            .multilineTextAlignment(.leading)
            .foregroundStyle(Color(red: 0.09, green: 0.21, blue: 0.19))
        VStack(alignment: .leading, spacing: 4) {
            if expanded {
                ScrollView { label.textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading) }
                    .frame(maxHeight: UIScreen.main.bounds.height * 0.40)
                    .frame(height: UIScreen.main.bounds.height * 0.38)
                Text("收起").font(.caption.bold()).foregroundStyle(.teal)
            } else {
                label.lineLimit(user ? 2 : 3)
                    .background {
                        GeometryReader { visible in
                            label.fixedSize(horizontal: false, vertical: true)
                                .hidden()
                                .background(GeometryReader { full in
                                    Color.clear.task(id: "\(visible.size.height)-\(full.size.height)") {
                                        clipped = full.size.height > visible.size.height + 1
                                    }
                                })
                        }.hidden()
                    }
                if clipped { Text("展开全文").font(.caption.bold()).foregroundStyle(.teal) }
            }
        }
        .padding(.horizontal, 14).padding(.vertical, 11)
        .background(user ? Color(red: 0.77, green: 0.94, blue: 0.82) : .white, in: RoundedRectangle(cornerRadius: 18))
        .overlay(alignment: .bottom) {
            if !user { Rectangle().fill(.white).frame(width: 10, height: 10).rotationEffect(.degrees(45)).offset(y: 4) }
        }
        .frame(maxWidth: expanded ? .infinity : UIScreen.main.bounds.width * (user ? 0.60 : 0.66), alignment: user ? .trailing : .center)
        .frame(maxWidth: .infinity, alignment: user ? .trailing : .center)
        .onTapGesture { if clipped || expanded { expanded.toggle() } }
        .accessibilityAction { if clipped || expanded { expanded.toggle() } }
    }
}

private struct VoiceStage: View {
    @ObservedObject var relay: RemoteRelayCoordinator
    @ObservedObject var realtime: DoubaoRealtimeEngine
    let openConsole: () -> Void
    var foreground = true
    @State private var picker: Pick?
    @State private var consent = false
    @State private var showHistory = false
    @State private var memory: Memory?
    @State private var startID: UUID?
    @Environment(\.scenePhase) private var phase
    private struct Memory: Identifiable {
        let id: UUID
        let preview: String
    }
    @FocusState private var typing: Bool

    enum Pick: String, Identifiable { case workspace, session; var id: String { rawValue } }

    var body: some View {
        VStack(spacing: 12) {
            if relay.activeHost != nil {
                HStack(spacing: 8) {
                    choice(relay.currentWorkspaceName.isEmpty ? "选工作区" : relay.currentWorkspaceName, icon: "folder", action: .workspace)
                    choice(relay.currentTitle, icon: "text.bubble", action: .session)
                }
                .disabled(relay.switching || relay.isSubmitting)
                if relay.switching { ProgressView("正在接入…") }
            }
            if let snap = relay.snapshot, snap.blocksSubmission || !snap.messages.isEmpty {
                Button {
                    relay.pauseForSelection()
                    openConsole()
                } label: {
                    Label(snap.displayState.isEmpty ? "查看执行详情" : snap.displayState,
                          systemImage: snap.pending.isEmpty ? "desktopcomputer" : "hand.raised.fill")
                        .font(.caption.weight(.semibold)).lineLimit(2)
                }
                if !realtime.isActive, let reply = snap.messages.last(where: { $0.role == "assistant" }), !reply.text.isEmpty {
                    VoiceBubble(text: reply.text, user: false)
                }
            }
            if !realtime.pendingMacApprovalNotice.isEmpty || !relay.macPendingApprovals.isEmpty || !relay.previousTasks.isEmpty {
                Button("查看其他任务和审批", systemImage: "bell.badge") { relay.pauseForSelection(); openConsole() }
                    .font(.footnote.bold())
            }
            transcript
            PetAnimRotationView(relay: relay, compact: true)
                .frame(maxWidth: .infinity)
                .frame(height: 145)
                .accessibilityLabel(FeiyuRole.displayName(relay.roleID))
            if realtime.isActive { ProgressView(value: realtime.audioLevel).tint(.teal) }
            Text(relay.resumeRequested ? "收音已暂停，请核对会话后继续" : realtime.statusLine)
                .font(.caption).foregroundStyle(.secondary).multilineTextAlignment(.center)
            controls
            ClassicPhoneScreen(relay: relay, engine: realtime, screen: realtime.phoneScreen)
            if relay.contextChanged {
                Button("接续电脑新回复") {
                    if relay.contextAllowed == true { relay.adoptContextUpdate() }
                    else { consent = true }
                }.font(.footnote)
            }
            if realtime.ready && !realtime.isPaused {
                HStack {
                    let generation = relay.switchID
                    TextField("给角色发文字", text: Binding(get: { relay.voiceDraft }, set: { value in
                        if generation == relay.switchID && !relay.switching { relay.saveVoiceDraft(value) }
                    }), axis: .vertical)
                        .focused($typing)
                        .lineLimit(1...4)
                        .textFieldStyle(.roundedBorder)
                        .accessibilityIdentifier("chat-input")
                        .onChange(of: typing) { _, focus in
                            if focus && !realtime.isMuted { realtime.toggleMute() }
                        }
                    Button("发送") {
                        guard generation == relay.switchID, realtime.ready, !realtime.isPaused, !relay.switching else { return }
                        realtime.sendTextTurn(relay.voiceDraft)
                        relay.saveVoiceDraft("")
                    }
                    .disabled(relay.voiceDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    .accessibilityIdentifier("send-chat")
                }
            }
        }
        .v5VoiceProposal(relay: relay, visible: foreground)
        .sheet(item: $picker) { mode in
            TargetChoices(relay: relay, mode: mode)
                .presentationDetents([.medium, .large])
        }
        .v5GrantPrompt(relay: relay, presented: $consent)
        .onChange(of: relay.switchID) { _, _ in memory = nil; consent = false; startID = nil }
        .onChange(of: foreground) { _, visible in if !visible { startID = nil } }
        .sheet(item: $memory) { item in
            NavigationStack {
                ScrollView {
                    Text(item.preview).textSelection(.enabled).padding()
                }
                .navigationTitle("保存到" + FeiyuRole.displayName(relay.roleID) + "的记忆？")
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) { Button("取消") { memory = nil } }
                    ToolbarItem(placement: .confirmationAction) {
                        Button("保存") {
                            memory = nil
                            Task { await relay.saveChosenMemory(preview: item.preview, generation: item.id) }
                        }
                    }
                }
            }
        }
    }

    private func start(plain: Bool = false) {
        guard startID == nil, !relay.switching, phase == .active else { return }
        if !plain && relay.isLoggedIn && !relay.activeWorkspaceID.isEmpty && relay.contextAllowed == nil {
            consent = true
            return
        }
        let attempt = UUID()
        startID = attempt
        let admission = relay.voiceAdmissionID
        Task {
            defer { if startID == attempt { startID = nil } }
            guard startID == attempt, phase == .active else { return }
            guard relay.voiceAdmissionID == admission else { return }
            await relay.startVoice(plain: plain)
        }
    }

    @ViewBuilder private var transcript: some View {
        if realtime.transcript.isEmpty && realtime.liveUserSubtitle.isEmpty && realtime.liveAssistantSubtitle.isEmpty && relay.snapshot?.messages.isEmpty != false {
            VoiceBubble(text: "我在呢。点麦克风就能和我聊。", user: false)
        }
        ForEach(realtime.transcript.suffix(showHistory ? 100 : 2)) { line in
            VoiceBubble(text: line.text, user: line.isUser)
        }
        if !realtime.liveUserSubtitle.isEmpty { VoiceBubble(text: realtime.liveUserSubtitle, user: true) }
        if !realtime.liveAssistantSubtitle.isEmpty { VoiceBubble(text: realtime.liveAssistantSubtitle, user: false) }
        else if realtime.state == "thinking" { VoiceBubble(text: "正在想…", user: false) }
    }

    private func choice(_ text: String, icon: String, action: Pick) -> some View {
        Button {
            relay.pauseForSelection()
            picker = action
        } label: {
            Label(text, systemImage: icon).font(.subheadline.weight(.medium)).lineLimit(1)
                .frame(maxWidth: .infinity).frame(minHeight: 44)
                .padding(.horizontal, 10)
                .background(.regularMaterial, in: Capsule())
        }
        .accessibilityIdentifier("quick-" + action.rawValue)
    }

    private var controls: some View {
        HStack(spacing: 10) {
            if !realtime.isActive && !realtime.connecting || realtime.isPaused {
                Button { start() } label: {
                    Label(relay.resumeRequested || realtime.isPaused ? "继续语音" : "开始说话", systemImage: "mic.fill")
                        .font(.headline).padding(.vertical, 5)
                }
                .buttonStyle(.borderedProminent).tint(.teal)
                .disabled(relay.switching || startID != nil)
                .accessibilityIdentifier("start-doubao-realtime")
            } else if realtime.ready {
                Button(realtime.isMuted ? "取消静音" : "静音") { realtime.toggleMute() }.buttonStyle(.bordered)
                if realtime.state == "speaking" || realtime.state == "thinking" {
                    Button("打断") { realtime.triggerBargeIn() }.buttonStyle(.bordered)
                }
            }
            if realtime.isActive || realtime.connecting || relay.resumeRequested || startID != nil {
                Button("挂断") { startID = nil; relay.terminateVoice() }
                    .buttonStyle(.borderedProminent).tint(.red)
                    .accessibilityIdentifier("stop-doubao-realtime")
            }
            Menu {
                Button("电脑任务和听写") { relay.pauseForSelection(); openConsole() }
                Button(showHistory ? "收起历史" : "本机通话记录") { showHistory.toggle() }
                if !realtime.isActive && !realtime.connecting {
                    Button("仅普通聊天") { start(plain: true) }
                }
                if relay.activeHost != nil && !relay.activeWorkspaceID.isEmpty {
                    Button("重新同步") { Task { await relay.syncSession() } }
                    if relay.contextAllowed == true {
                        Button("撤回工作区授权", role: .destructive) { relay.setGrant(false) }
                    } else { Button("允许接续此工作区") { consent = true } }
                }
                if !relay.memoryPreview.isEmpty {
                    Button("保存最近对话摘要") {
                        relay.pauseForSelection()
                        memory = Memory(id: relay.switchID, preview: relay.memoryPreview)
                    }
                }
            } label: { Image(systemName: "ellipsis.circle").font(.title2).frame(width: 44, height: 44) }
                .accessibilityLabel("更多")
        }
    }
}

private struct TargetChoices: View {
    @ObservedObject var relay: RemoteRelayCoordinator
    let mode: VoiceStage.Pick
    @Environment(\.dismiss) private var dismiss
    @State private var search = ""
    @State private var other = false
    @State private var confirm: V5TargetReview?

    private var matches: [RelaySessionSummary] {
        relay.sessions.filter {
            (other || $0.workspaceId == relay.activeWorkspaceID || ($0.isNative && $0.workspaceId.isEmpty)) &&
            (search.isEmpty || $0.displayTitle.localizedCaseInsensitiveContains(search) || $0.workspaceName.localizedCaseInsensitiveContains(search))
        }
    }

    var body: some View {
        NavigationStack {
            List {
                if mode == .workspace {
                    ForEach((relay.handshake?.workspaces ?? []).filter { search.isEmpty || $0.name.localizedCaseInsensitiveContains(search) }) { ws in
                        Button {
                            if ws.id == relay.activeWorkspaceID { dismiss() }
                            else { confirm = V5TargetReview(.workspace(ws), relay: relay) }
                        } label: {
                            Label(ws.name + (ws.exists ? "" : " · 目录缺失"),
                                  systemImage: ws.id == relay.activeWorkspaceID ? "checkmark" : "folder")
                        }.disabled(!ws.exists)
                    }
                } else {
                    Button("新会话", systemImage: "plus.bubble") { relay.resetActiveSession(); dismiss() }
                    Toggle("全部已加载", isOn: $other)
                    ForEach(matches) { item in
                        Button {
                            if relay.needsConfirmation(item) { confirm = V5TargetReview(.session(item), relay: relay) }
                            else { choose(item) }
                        } label: {
                            VStack(alignment: .leading, spacing: 4) {
                                Text(item.displayTitle).font(.headline)
                                Text("\(item.workspaceId.isEmpty && item.isNative ? "原生 · 待核对目录" : item.workspaceName) · \(item.backend) · \(item.accountId ?? "默认") · \(item.status)")
                                    .font(.caption).foregroundStyle(.secondary)
                            }
                        }.disabled(!relay.canSelect(item))
                    }
                }
            }
            .navigationTitle(mode == .workspace ? "工作区" : "会话")
            .searchable(text: $search, prompt: "搜索已加载记录")
            .toolbar { Button("取消") { dismiss() } }
            .task { if mode == .session { await relay.refreshSessions() } else { await relay.refreshHandshake() } }
            .v5TargetReview($confirm, relay: relay) { dismiss() }
            .onChange(of: relay.switchID) { _, _ in confirm = nil; dismiss() }
        }
    }

    private func choose(_ item: RelaySessionSummary) {
        let generation = relay.switchID
        Task {
            guard generation == relay.switchID, !relay.switching, item.id != relay.snapshot?.id else { return }
            await relay.attachSession(item)
        }
        dismiss()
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
    @ObservedObject private var realtime: DoubaoRealtimeEngine
    let compact: Bool

    init(relay: RemoteRelayCoordinator, compact: Bool = false) {
        self.relay = relay
        realtime = relay.realtime
        self.compact = compact
    }

    @AppStorage("kw.v5.enabled") private var useV5 = false
    @Environment(\.v5PetReaction) private var reaction
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    @State private var currentAction: String = ""
    @State private var currentLabel: String = ""
    @State private var animatedImage: UIImage?
    @State private var lastContextSignature: String = ""
    @State private var loadGeneration: Int = 0

    private var pool: PetDshRotationPool {
        relay.petManifest?.pool(for: relay.roleID) ?? PetDshRotationPool()
    }

    private var workSlot: String {
        if realtime.isActive && !realtime.isPaused && realtime.captureReady {
            if realtime.state == "speaking" { return "speaking" }
            if realtime.state == "thinking" { return "thinking" }
            if realtime.ready && !realtime.isMuted { return "listening" }
        }
        if relay.voiceListening { return "listening" }
        if relay.sendingText { return "thinking" }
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
        case "speaking": return .speaking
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
                if !reduceMotion, let img = animatedImage {
                    AnimatedWebPImageView(image: img)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                        .padding(compact ? 4 : 16)
                } else if useV5, let portrait = UIImage(named: "portrait_" + relay.roleID) {
                    Image(uiImage: portrait).resizable().scaledToFit()
                        .padding(compact ? 4 : 16)
                } else {
                    DeveloperPetView(pose: fallbackPose, mouth: reduceMotion ? 0 : realtime.outputLevel, locale: .simplifiedChinese)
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
        .onChange(of: reaction) { _, _ in triggerClickReaction() }
        .onChange(of: relay.roleID) { _, _ in
            animatedImage = nil
            currentLabel = ""
            currentAction = ""
        }
        .task(id: "\(contextSignature)|\(reduceMotion)") {
            if !reduceMotion { await handleContextChanged() }
        }
        .task(id: "\(relay.roleID)|\(workSlot)|\(pool.allActions.count)|\(reduceMotion)") {
            if !reduceMotion { await runRotationLoop() }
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
        guard !reduceMotion, !pool.isEmpty else { return }
        let picked = pool.pickClick(excluding: currentAction)
        Task { await playAction(picked) }
    }

    private func pickContextualAction(excluding: String?) -> String {
        let slot = workSlot
        let ctx = contextText
        switch slot {
        case "listening", "speaking":
            return pool.pickDialogue(text: ctx, isListening: slot == "listening", excluding: excluding)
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
        let target = relay.switchID
        loadGeneration += 1
        let gen = loadGeneration
        guard let data = await relay.fetchPetSceneData(role: role, action: slug) else { return }
        let decoded = await Task.detached(priority: .userInitiated) {
            AnimatedWebPDecoder.decode(data: data)
        }.value
        guard !Task.isCancelled, relay.switchID == target, relay.roleID == role, gen == loadGeneration, let decoded else { return }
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
