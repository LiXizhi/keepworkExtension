import AIPetCore
import AVFoundation
import SwiftUI

@MainActor
extension RemoteRelayCoordinator {
    // An active task cannot be attached again, but its existing conversation can be opened.
    func isCurrentSession(_ item: RelaySessionSummary) -> Bool {
        guard let snapshot, !item.isNative, !item.archived, !snapshot.archived,
              target.matches(snapshot, session: item.id), item.workspaceId == snapshot.workspaceId,
              item.backend == snapshot.backend, (item.accountId ?? "default") == target.account,
              item.roleId.isEmpty || item.roleId == target.role,
              item.conversationId.isEmpty || item.conversationId == snapshot.conversationId else { return false }
        return true
    }

    func v5SessionLabel(_ item: RelaySessionSummary? = nil) -> String {
        let title = item?.displayTitle ?? currentTitle
        guard let id = item?.id ?? snapshot?.id else { return title }
        let tags = V5Choice.sessionTags(sessions.filter { $0.displayTitle == title }.map { ($0.id, $0.displayTitle) })
        return tags[id].map { "\($0) · \(title)" } ?? title
    }

    var v5WorkspaceLabels: [String: String] {
        let rows = (handshake?.workspaces ?? []).map { ($0.id, $0.name) }
        let tags = V5Choice.sessionTags(rows)
        return Dictionary(rows.map { id, name in
            (id, tags[id].map { "\($0) · \(name)" } ?? name)
        }, uniquingKeysWith: { first, _ in first })
    }

    func v5WorkspaceLabel(_ id: String) -> String {
        guard !id.isEmpty else { return "" }
        return v5WorkspaceLabels[id] ?? "工作区未就绪"
    }

    func v5AccountLabel(_ id: String) -> String {
        guard !id.isEmpty, id != "default" else { return "默认账号" }
        guard let name = codexAccounts.first(where: { $0.id == id })?.name, !name.isEmpty else {
            return "账号不可用"
        }
        return String(name.prefix(2)) + "•••"
    }
}

/// Freeze what the user saw. A refreshed catalog or a different owner must never change
/// the meaning of a visible confirmation, even if the new target has the same name.
struct V5TargetReview {
    enum Choice {
        case workspace(RelayWorkspace), session(RelaySessionSummary), newSession(RelayWorkspace)
        case account(String), backend(String), host(String), role(String)
    }

    let choice: Choice
    let generation: UUID
    let source: RelayTarget
    let session: String?
    let message: String
    let browsingWorkspace: String?

    @MainActor
    init?(_ choice: Choice, relay: RemoteRelayCoordinator, in workspace: String? = nil) {
        guard !relay.isSubmitting, !relay.switching else { return nil }
        self.choice = choice
        browsingWorkspace = workspace
        generation = relay.switchID
        source = relay.target
        session = relay.snapshot?.id
        let destination: String
        switch choice {
        case let .workspace(ws):
            guard !ws.id.isEmpty, ws.exists, ws.id != relay.activeWorkspaceID,
                  relay.handshake?.workspaces.contains(ws) == true else { return nil }
            destination = "工作区「\(relay.v5WorkspaceLabel(ws.id))」\n将恢复该工作区上次使用的会话。"
        case let .newSession(ws):
            guard !ws.id.isEmpty, ws.exists, relay.handshake?.workspaces.contains(ws) == true else { return nil }
            destination = "工作区「\(relay.v5WorkspaceLabel(ws.id))」· 新会话"
        case let .session(item):
            guard relay.canSelect(item, in: workspace),
                  let target = item.proposedTarget(from: relay.target.browsing(workspace)) else { return nil }
            let roleNote = target.role == relay.roleID ? "" : "\n切换伙伴会结束当前通话。"
            let threadNote = item.workspaceId.isEmpty ? "\n将用所选工作区核对原生线程。目录不符时保留原会话。" : ""
            destination = [relay.v5WorkspaceLabel(target.workspace), relay.v5SessionLabel(item),
                           FeiyuRole.displayName(target.role), FeiyuRole.backendDisplayName(target.backend),
                           relay.v5AccountLabel(target.account)].joined(separator: " · ") + threadNote + roleNote
        case let .backend(id):
            guard id != relay.activeBackend, relay.isBackendReady(id) else { return nil }
            destination = "引擎「\(FeiyuRole.backendDisplayName(id))」· 默认账号"
        case let .account(id):
            guard id != relay.selectedCodexAccountID, relay.activeBackend == "codex" else { return nil }
            if id.isEmpty { destination = "默认账号" }
            else if relay.codexAccounts.contains(where: { $0.id == id }) {
                destination = "账号「\(relay.v5AccountLabel(id))」"
            } else { return nil }
        case let .host(id):
            guard let host = relay.hosts.first(where: { $0.id == id }), id != relay.activeHost?.id else { return nil }
            destination = "电脑「\(host.label)」\n切换电脑会结束当前通话。"
        case let .role(id):
            guard id != relay.roleID, let role = FeiyuRole.find(id) else { return nil }
            destination = "伙伴「\(role.name)」\n切换伙伴会结束当前通话。"
        }
        let current = [relay.activeHost?.label, relay.v5WorkspaceLabel(relay.activeWorkspaceID), relay.v5SessionLabel(),
                       FeiyuRole.displayName(relay.roleID), relay.activeBackend, relay.v5AccountLabel(relay.selectedCodexAccountID)]
            .compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
        message = "当前 \(current)\n\n切换到 \(destination)"
    }

    @MainActor
    func commit(_ relay: RemoteRelayCoordinator, opened: (@MainActor (UUID) -> Void)? = nil) -> Bool {
        guard generation == relay.switchID, source == relay.target, session == relay.snapshot?.id,
              V5TargetReview(choice, relay: relay, in: browsingWorkspace)?.message == message else {
            relay.showToast("目标已变化，请重新核对", isError: true)
            return false
        }
        switch choice {
        case let .workspace(ws): relay.selectWorkspace(ws.id)
        case .session, .newSession:
            Task {
                guard generation == relay.switchID, !relay.switching, source == relay.target,
                      session == relay.snapshot?.id else { return }
                let committed: UUID?
                switch choice {
                case let .session(item):
                    committed = await relay.attachSession(item, confirmed: generation, in: browsingWorkspace)
                case let .newSession(ws):
                    committed = await relay.newSession(in: ws.id, confirmed: generation)
                default: return
                }
                if let committed { opened?(committed) }
            }
        case let .backend(id): relay.selectBackend(id)
        case let .account(id): relay.selectAccount(id)
        case let .host(id): relay.selectHost(id)
        case let .role(id):
            relay.selectRole(id)
        }
        return true
    }
}

extension View {
    func v5TargetReview(_ review: Binding<V5TargetReview?>, relay: RemoteRelayCoordinator,
                        accepted: @escaping () -> Void = {},
                        opened: (@MainActor (UUID) -> Void)? = nil) -> some View {
        alert("核对切换目标", isPresented: Binding(get: { review.wrappedValue != nil },
              set: { if !$0 { review.wrappedValue = nil } }), presenting: review.wrappedValue) { request in
            Button("确认切换") { if request.commit(relay, opened: opened) { accepted() } }
            Button("取消", role: .cancel) {}
        } message: { request in Text(request.message) }
    }
}

/// Both the tool proposal and the manual editor use the same target and full-body review.
/// No local conversation history is appended to either task.
struct V5TaskReview: Identifiable, Equatable {
    let id: UUID
    let generation: UUID
    let target: RelayTarget
    let session: String?
    let owner: String
    let text: String
    let inputMode: String
    let policy: AgentApprovalMode
    let receipt: Bool

    @MainActor
    init(relay: RemoteRelayCoordinator, text: String, inputMode: String, id: UUID = UUID()) {
        self.id = id
        generation = relay.switchID
        target = relay.target
        session = relay.snapshot?.id
        owner = "\(relay.activeHost?.label ?? "") · \(relay.currentWorkspaceName) · \(relay.currentTitle)\n" +
            "\(FeiyuRole.displayName(relay.roleID)) · \(relay.activeBackend) · \(relay.currentAccountName)"
        self.text = text
        self.inputMode = inputMode
        policy = relay.selectedApprovalMode
        receipt = inputMode == "voice" && relay.hasVault && relay.contextAllowed == true
    }

    @MainActor
    func valid(_ relay: RemoteRelayCoordinator, text: String) -> Bool {
        relay.canDispatchNow && self == V5TaskReview(relay: relay, text: text, inputMode: inputMode, id: id)
    }
}

struct V5TaskReviewSheet: View {
    let review: V5TaskReview
    let cancel: () -> Void
    let confirm: () -> Void
    var hangUp: (() -> Void)? = nil
    @State private var resolved = false

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    Label(review.owner, systemImage: "desktopcomputer").font(.headline)
                    Text("工作区 ID \(review.target.workspace)\n会话 ID \(review.session ?? "新会话")\n审批方式 \(review.policy.displayName)")
                        .font(.footnote).foregroundStyle(.secondary)
                    Divider()
                    Text(review.text).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                    Divider()
                    Text("仅发送上面的任务正文，不附加本机对话。已有电脑会话沿用原上下文。")
                    if review.receipt { Text("电脑接收后，会在角色记忆中记录接收状态。") }
                }
                .frame(maxWidth: .infinity, alignment: .leading).padding()
            }
            .navigationTitle("确认交给电脑？").navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("取消", action: cancel) }
                if let hangUp {
                    ToolbarItem(placement: .destructiveAction) { Button("挂断", action: hangUp).tint(.red) }
                }
            }
            .safeAreaInset(edge: .bottom) {
                Button("确认派发") {
                    guard !resolved else { return }
                    resolved = true
                    confirm()
                }.buttonStyle(.borderedProminent).tint(.teal).padding()
                    .accessibilityIdentifier("confirm-remote-task")
            }
        }
        .interactiveDismissDisabled()
    }
}

extension View {
    func v5VoiceProposal(relay: RemoteRelayCoordinator, visible: Bool = true) -> some View {
        modifier(V5VoiceProposal(relay: relay, visible: visible))
    }
}

private struct V5VoiceProposal: ViewModifier {
    @ObservedObject var relay: RemoteRelayCoordinator
    let visible: Bool
    @Environment(\.scenePhase) private var phase
    @State private var review: V5TaskReview?

    func body(content: Content) -> some View {
        content
            .onChange(of: visible ? relay.pendingVoiceTaskID : nil, initial: true) { _, id in
                guard let id, let text = relay.pendingVoiceTask else { review = nil; return }
                guard phase == .active else { relay.resolveVoiceTask(false, id: id); return }
                review = V5TaskReview(relay: relay, text: text, inputMode: "voice", id: id)
            }
            .onChange(of: phase) { _, next in if next != .active { cancel() } }
            .onChange(of: relay.switchID) { _, _ in cancel() }
            .onDisappear { cancel() }
            .sheet(item: $review) { item in
                V5TaskReviewSheet(review: item, cancel: { relay.resolveVoiceTask(false, id: item.id) }, confirm: {
                    let valid = phase == .active && item.valid(relay, text: relay.pendingVoiceTask ?? "")
                    relay.resolveVoiceTask(valid, id: item.id)
                    if !valid { relay.showToast("目标或任务已变化，未派发", isError: true) }
                }, hangUp: { relay.terminateVoice() })
            }
    }

    private func cancel() {
        if let review { relay.resolveVoiceTask(false, id: review.id) }
        review = nil
    }
}

private struct StagePickerPrompt {
    var visible: Binding<Bool>
    var review: Binding<V5TargetReview?>
    let relay: RemoteRelayCoordinator
    let opened: @MainActor (UUID) -> Void
}

private enum StagePickerKey: EnvironmentKey {
    static var defaultValue: StagePickerPrompt? { nil }
}

private extension EnvironmentValues {
    var stagePickerPrompt: StagePickerPrompt? {
        get { self[StagePickerKey.self] }
        set { self[StagePickerKey.self] = newValue }
    }
}

/// Present the alert from the compact picker sheet itself. There is no delay or
/// second modal presentation while that sheet is being dismissed.
extension View {
    func v5StagePickerConfirmation() -> some View { modifier(CompactPickerPrompt()) }
}

private struct CompactPickerPrompt: ViewModifier {
    @Environment(\.stagePickerPrompt) private var prompt
    func body(content: Content) -> some View {
        if let prompt {
            content
                .v5TargetReview(prompt.review, relay: prompt.relay, opened: prompt.opened)
                .safeAreaInset(edge: .top, spacing: 0) {
                    CompactPickerStatus(relay: prompt.relay)
                }
                .onAppear { prompt.visible.wrappedValue = true }
                .onDisappear { prompt.visible.wrappedValue = false }
        } else { content }
    }
}

private struct CompactPickerStatus: View {
    @ObservedObject var relay: RemoteRelayCoordinator

    var body: some View {
        if relay.switching {
            Button("取消接入", systemImage: "xmark.circle") { relay.cancelSelection() }
                .frame(minHeight: 44)
        } else if relay.toastIsError && !relay.toastMessage.isEmpty {
            Text(relay.toastMessage).font(.footnote).foregroundStyle(.red)
                .padding(.horizontal).accessibilityAddTraits(.updatesFrequently)
        }
    }
}

private enum PetReactionKey: EnvironmentKey {
    static let defaultValue = 0
}

extension EnvironmentValues {
    var v5PetReaction: Int {
        get { self[PetReactionKey.self] }
        set { self[PetReactionKey.self] = newValue }
    }
}

struct V5StageHost: View {
    @ObservedObject private var relay: RemoteRelayCoordinator
    @ObservedObject private var engine: DoubaoRealtimeEngine
    @ObservedObject private var screen: PhoneScreen
    @Environment(\.dynamicTypeSize) private var toolsTypeSize
    @Binding private var state: V5StageState
    @Environment(\.scenePhase) private var phase
    @Environment(\.openURL) private var openURL
    private let openConsole: () -> Void
    private let openSession: () -> Void
    private let pair: () -> Void
    private let fullScreen: () -> Void
    private let stopFloating: () -> Void
    private let openChat: () -> Void
    private let appearance: () -> Void
    private let records: () -> Void
    private let roles: () -> Void

    @State private var reaction = 0
    @State private var startID: UUID?
    @State private var review: V5TargetReview?
    @State private var compactPicker = false
    private enum PickerDestination { case pairing, session }
    @State private var pendingDestination: (PickerDestination, UUID)?
    @State private var connect = false
    @State private var more = false
    @State private var afterTools: (() -> Void)?
    @State private var showPhoneScreen = false
    @State private var grant = false
    @State private var webChat = false
    @State private var includeHistory = false
    @State private var sendReview: TextReview?
    @State private var callRevision = UUID()

    private struct TextReview {
        let draft: String
        let generation: UUID
        let call: UUID
        let history: Bool
    }

    init(relay: RemoteRelayCoordinator, state: Binding<V5StageState>,
         openConsole: @escaping () -> Void, openSession: @escaping () -> Void,
         pair: @escaping () -> Void, fullScreen: @escaping () -> Void, stopFloating: @escaping () -> Void,
         openChat: @escaping () -> Void,
         appearance: @escaping () -> Void, records: @escaping () -> Void,
         roles: @escaping () -> Void) {
        self.relay = relay
        engine = relay.realtime
        screen = relay.realtime.phoneScreen
        _state = state
        self.openConsole = openConsole
        self.openSession = openSession
        self.pair = pair
        self.fullScreen = fullScreen
        self.stopFloating = stopFloating
        self.openChat = openChat
        self.appearance = appearance
        self.records = records
        self.roles = roles
    }

    var body: some View {
        let inlineReview = Binding(get: { compactPicker ? nil : review }, set: { if !compactPicker { review = $0 } })
        V5RelayStage(relay: relay, state: $state, starting: startID != nil, perform: perform)
            .environment(\.v5PetReaction, reaction)
            .environment(\.stagePickerPrompt, StagePickerPrompt(visible: $compactPicker, review: $review, relay: relay, opened: sessionOpened))
            .v5TargetReview(inlineReview, relay: relay, opened: sessionOpened)
            .v5VoiceProposal(relay: relay)
            .safeAreaInset(edge: .top, spacing: 0) {
                VStack(spacing: 4) {
                    PhoneScreenBanner(screen: engine.phoneScreen, muted: engine.isMuted)
                    shortcuts
                }
            }
            .sheet(isPresented: $showPhoneScreen) {
                PhoneScreenSheet(relay: relay, engine: engine, screen: engine.phoneScreen)
            }
            .overlay(alignment: .top) { toast }
            .sheet(isPresented: $more, onDismiss: finishTools) { tools }
            .v5GrantPrompt(relay: relay, presented: $grant)
            .alert("打开网页聊天？", isPresented: $webChat) {
                Button("打开网页") { leaveFor(openChat) }
                Button("取消", role: .cancel) {}
            } message: {
                Text("当前品牌暂不支持独立文字请求。草稿会留在这里，不会自动带到网页。")
            }
            .alert("挂断并发送文字？", isPresented: Binding(get: { sendReview != nil },
                   set: { if !$0 { sendReview = nil } }), presenting: sendReview) { request in
                Button("挂断并发送", role: .destructive) { send(request, endCall: true) }
                Button("取消", role: .cancel) {}
            } message: { request in
                Text(request.history ? "这一次会附带已授权的近期问答。取消后保持暂停。" : "仅发送本次问题。取消后保持暂停。")
            }
            .alert("连接电脑", isPresented: $connect) {
                Button("电脑配对与管理") { leaveFor(pair) }
                if relay.activeHost != nil {
                    Button("刷新电脑连接") { Task { await relay.refreshHandshake() } }
                }
                Button("取消", role: .cancel) {}
            } message: {
                Text("连接电脑后，可在角色脚下选择工作区和会话。")
            }
            .onChange(of: relay.switchID) { _, _ in
                afterTools = nil
                more = false
                review = nil
                grant = false
                sendReview = nil
                startID = nil
                // switchTo publishes a new generation only after validating the
                // response. Keep both picker layouts intact on failure or cancel.
                state.setPicker(nil)
                state.setComposing(false)
            }
            .onChange(of: engine.isActive) { _, _ in callRevision = UUID(); sendReview = nil }
            .onChange(of: engine.statusLine) { _, line in
                if engine.isPaused || !engine.isActive && !engine.connecting ||
                    line.contains("秒") || line.contains("错误") || line.contains("失败") {
                    relay.showToast(line)
                }
            }
            .onChange(of: state.composing) { _, _ in includeHistory = false }
            .onChange(of: phase) { _, next in
                if next == .background {
                    if state.picker != nil { relay.cancelSelection() }
                    review = nil
                    grant = false
                    sendReview = nil
                    afterTools = nil
                    pendingDestination = nil
                    connect = false
                    more = false
                }
            }
    }

    private var hasCall: Bool {
        startID != nil || relay.resumeRequested || engine.isActive || engine.connecting
    }

    @ViewBuilder private var shortcuts: some View {
        if relay.switching {
            Button("取消接入", systemImage: "xmark.circle") { relay.cancelSelection() }.stageShortcut()
        } else if relay.sendingText {
            Button("停止等待", systemImage: "stop.circle") { relay.cancelCompanionText() }.stageShortcut()
        } else if state.composing && relay.contextAllowed == true {
            Button("本次附带近期问答", systemImage: includeHistory ? "checkmark.circle.fill" : "circle") {
                includeHistory.toggle()
            }.stageShortcut().accessibilityValue(includeHistory ? "已选择" : "未选择")
        } else if relay.contextChanged && state.picker == nil {
            Button("接续电脑新回复", systemImage: "arrow.triangle.2.circlepath") {
                if relay.contextAllowed == true { relay.adoptContextUpdate() }
                else { grant = true }
            }.stageShortcut()
        } else if !relay.macPendingApprovals.isEmpty || !engine.pendingMacApprovalNotice.isEmpty ||
                    relay.snapshot?.pending.isEmpty == false || relay.previousTasks.values.contains(where: { !$0.pending.isEmpty }) {
            Button("查看待审批任务", systemImage: "hand.raised") { leaveFor(openConsole) }.stageShortcut()
        } else if relay.awaitingReceipt != nil {
            Button("查询派发回执", systemImage: "arrow.clockwise") { Task { await relay.syncSession() } }.stageShortcut()
        }
    }

    @ViewBuilder private var toast: some View {
        if !relay.toastMessage.isEmpty {
            Text(relay.toastMessage).font(.footnote.weight(.medium))
                .foregroundStyle(.white).padding(.horizontal, 14).padding(.vertical, 9)
                .background(relay.toastIsError ? Color.red : Color.stageJade, in: RoundedRectangle(cornerRadius: 16))
                .padding(.horizontal).allowsHitTesting(false)
        }
    }

    private var canPeek: Bool {
        state.mode == .floating && !hasCall && !state.composing && state.picker == nil
            && !relay.sendingText && !relay.switching
    }

    private var canPickFromTools: Bool {
        relay.activeHost != nil && !state.composing
            && !relay.switching && !relay.sendingText && !relay.isSubmitting && state.picker == nil
    }

    private func pickFromTools(_ kind: V5Picker) {
        guard canPickFromTools else { return }
        perform(.browse(kind))
    }

    @ViewBuilder private var screenAction: some View {
        if screen.mode == .off {
            tool("看手机屏幕", "iphone") {
                if screen.mode == .off && !relay.switching && !relay.sendingText { showPhoneScreen = true }
            }.disabled(relay.switching || relay.sendingText)
        } else {
            let photo = screen.mode == .photo
            let label = photo ? "移除截图" : screen.mode == .live ? "停止共享" : "取消共享"
            let generation = screen.generation
            Button(role: .destructive) {
                guard generation == screen.generation else { return }
                screen.stop()
                more = false
            } label: {
                toolLabel(label, photo ? "trash" : "stop.circle")
            }
        }
    }

    private var tools: some View {
        NavigationStack {
            List {
                if state.mode == .floating {
                    tool("全屏陪伴", "arrow.up.left.and.arrow.down.right", action: fullScreen)
                } else {
                    tool("对话记录", "clock") { leaveFor(records) }
                }
                // Keep a single contextual action even while sharing during a call.
                if screen.mode != .off {
                    screenAction
                } else if hasCall {
                    tool("键盘输入", "keyboard") { compose() }
                } else if state.mode == .floating {
                    tool("角色动作", "figure.dance") { reaction &+= 1 }
                } else {
                    screenAction
                }
                tool("电脑任务与审批", "desktopcomputer") { leaveFor(openConsole) }
                NavigationLink { toolSettings } label: { toolLabel("偏好与授权", "gearshape") }
                if state.mode == .floating {
                    tool("停止悬浮", "xmark.circle", destructive: true, action: stopFloating)
                } else {
                    tool("悬浮外观", "slider.horizontal.3", action: appearance)
                }
            }
            .navigationTitle("快捷操作")
            .navigationBarTitleDisplayMode(.inline)
        }
        // A toolbar item can be clipped to the system bar's 35 pt hit area.
        // Keep the same close target visible at both navigation depths.
        .safeAreaInset(edge: .bottom, spacing: 0) {
            Button { more = false } label: {
                Text("关闭")
                    .font(.headline)
                    .frame(maxWidth: .infinity, minHeight: 48)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .foregroundStyle(Color.stageJade)
            .background(.regularMaterial)
            .overlay(alignment: .top) { Divider() }
        }
        .presentationDetents(toolsTypeSize.isAccessibilitySize ? [.large] : [.height(510), .large])
    }

    private var toolSettings: some View {
        List {
            Section("伙伴与外观") {
                tool("选择伙伴", "person.2", action: roles)
                tool("悬浮外观", "slider.horizontal.3", action: appearance)
                if canPeek {
                    tool("临时贴边", "arrow.right.to.line") { if canPeek { state.peek(voice: .idle) } }
                }
                tool("对话记录", "clock") { leaveFor(records) }
            }
            Section("连接与授权") {
                if relay.activeHost == nil {
                    Text("连接电脑后可查看会话").font(.subheadline).foregroundStyle(.secondary)
                    tool("连接电脑", "desktopcomputer") { leaveFor(pair) }
                    tool("继续普通聊天", "bubble.left") { compose() }
                } else {
                    tool("选择工作区", "folder") { pickFromTools(.workspace) }
                        .disabled(!canPickFromTools)
                    tool("选择会话", "text.bubble") { pickFromTools(.session) }
                        .disabled(!canPickFromTools || relay.activeWorkspaceID.isEmpty)
                    if !relay.activeWorkspaceID.isEmpty {
                        if relay.contextAllowed == true {
                            tool("撤回工作区授权", "lock", destructive: true) { relay.setGrant(false) }
                        } else {
                            tool("允许接续此工作区", "lock.open") { grant = true }
                        }
                        tool("重新同步", "arrow.clockwise") { Task { await relay.syncSession() } }
                    }
                }
                if AVAudioApplication.shared.recordPermission == .denied,
                   let url = URL(string: UIApplication.openSettingsURLString) {
                    tool("前往麦克风设置", "mic.slash") { openURL(url) }
                }
            }
            Section("语音与文字") {
                screenAction
                tool("键盘输入", "keyboard") { compose() }
                if hasCall {
                    if !engine.isPaused && !relay.resumeRequested {
                        tool("暂停通话", "pause.circle") { pause() }
                    }
                    tool("挂断", "phone.down", destructive: true) { hangUp() }
                } else {
                    tool("开始普通语音（不接续工作区）", "mic") { start(plain: true) }
                }
            }
            Section("网页聊天") {
                tool("网页聊天", "bubble.left.and.bubble.right") { leaveFor(openChat) }
            }
        }
        .navigationTitle("偏好与授权")
        .navigationBarTitleDisplayMode(.inline)
    }

    private func toolLabel(_ title: String, _ symbol: String) -> some View {
        Label(title, systemImage: symbol)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
            .contentShape(Rectangle())
    }

    // Wait for the menu to dismiss before presenting another sheet or alert.
    private func tool(_ title: String, _ symbol: String, destructive: Bool = false,
                      action: @escaping () -> Void) -> some View {
        let owner = relay.switchID
        return Button(role: destructive ? .destructive : nil) {
            guard more, afterTools == nil else { return }
            afterTools = { if relay.switchID == owner { action() } }
            more = false
        } label: {
            toolLabel(title, symbol)
        }
    }

    private func finishTools() {
        let action = afterTools
        afterTools = nil
        if phase == .active { action?() }
    }

    private func perform(_ action: V5StageAction) {
        switch action {
        case .control(let item):
            switch item {
            case .start, .resume: start()
            case .mute: if !engine.isMuted { engine.toggleMute() }
            case .unmute: if engine.isMuted { engine.toggleMute() }
            case .interrupt: engine.triggerBargeIn()
            case .hangUp: hangUp()
            case .more: more = true
            case .keyboard: compose()
            case .close: state.setComposing(false)
            case .send:
                let request = TextReview(draft: relay.voiceDraft, generation: relay.switchID,
                                         call: callRevision, history: includeHistory)
                if !relay.nativeTextSupported { webChat = true }
                else if hasCall { sendReview = request }
                else { send(request, endCall: false) }
            }
        case .petReaction: reaction &+= 1
        case .browse(let kind):
            pause()
            review = nil
            guard relay.activeHost != nil, relay.handshake != nil else {
                state.setPicker(nil)
                connect = true
                return
            }
            if kind == .session && !relay.activeWorkspaceID.isEmpty {
                browseSessions(in: relay.activeWorkspaceID)
            } else {
                state.setPicker(.workspace)
                Task { await relay.refreshHandshake() }
            }
        case let .choose(kind, row, generation):
            guard generation == relay.switchID, state.picker == kind, !relay.switching else { return }
            switch kind {
            case .workspace:
                guard let ws = relay.handshake?.workspaces.first(where: { $0.id == row.id && $0.name == row.title && $0.exists }) else { return }
                browseSessions(in: ws.id)
            case .session:
                let workspace = state.browsingWorkspace
                guard let item = row.session,
                      relay.sessions.contains(where: { $0.stillRepresents(item) }) else {
                    relay.showToast("会话列表已变化，请重新选择", isError: true)
                    return
                }
                if relay.isCurrentSession(item) {
                    sessionOpened(generation)
                } else if !relay.canSelect(item, in: workspace) {
                    relay.showToast("此会话暂不可用，请重新选择", isError: true)
                } else if relay.needsConfirmation(item) {
                    review = V5TargetReview(.session(item), relay: relay, in: workspace)
                } else {
                    Task {
                        guard generation == relay.switchID, state.picker == .session,
                              workspace == state.browsingWorkspace, !relay.switching else { return }
                        if let committed = await relay.attachSession(item, in: workspace) { sessionOpened(committed) }
                    }
                }
            }
        case .footer(let kind):
            guard !relay.switching, !relay.isSubmitting, state.picker == kind else { return }
            if kind == .workspace { finishPicker(.pairing, generation: relay.switchID); return }
            guard let id = state.browsingWorkspace,
                  let workspace = relay.handshake?.workspaces.first(where: { $0.id == id && $0.exists }) else {
                relay.showToast("工作区已变化，请重新选择", isError: true)
                return
            }
            if id == relay.activeWorkspaceID {
                relay.resetActiveSession()
                sessionOpened(relay.switchID)
            } else {
                review = V5TargetReview(.newSession(workspace), relay: relay)
            }
        case .dismissed:
            pendingDestination = nil
            review = nil
            relay.cancelSelection()
        case .sheetClosed:
            if let (destination, generation) = pendingDestination {
                pendingDestination = nil
                present(destination, generation: generation)
            }
        }
    }

    private func browseSessions(in workspace: String) {
        state.setPicker(.session, workspace: workspace)
        Task { await relay.refreshSessions() }
    }

    private func sessionOpened(_ generation: UUID) {
        guard state.picker == .session else { return }
        finishPicker(.session, generation: generation)
    }

    private func finishPicker(_ destination: PickerDestination, generation: UUID) {
        guard phase == .active, generation == relay.switchID else { return }
        // On small screens wait for the picker sheet to finish dismissing.
        if compactPicker { pendingDestination = (destination, generation) }
        state.setPicker(nil)
        if !compactPicker { present(destination, generation: generation) }
    }

    private func present(_ destination: PickerDestination, generation: UUID) {
        guard phase == .active, generation == relay.switchID else { return }
        switch destination {
        case .pairing: leaveFor(pair)
        case .session: leaveFor(openSession)
        }
    }

    private func pause() {
        startID = nil
        relay.pauseForSelection()
    }

    private func hangUp() {
        startID = nil
        callRevision = UUID()
        relay.terminateVoice()
        state.endCallPresentation()
    }

    private func leaveFor(_ route: () -> Void) {
        pause()
        state.setComposing(false)
        state.setPicker(nil)
        route()
    }

    private func compose() {
        guard !relay.switching, !relay.sendingText else { return }
        if startID != nil || engine.connecting || (engine.isActive && !engine.isPaused && !engine.ready) {
            relay.showToast("连接中，连上后可用键盘")
            return
        }
        // An idle user may have just attached a screenshot for native text.
        if hasCall { pause() }
        includeHistory = false
        state.setComposing(true)
        if !relay.nativeTextSupported { webChat = true }
    }

    private func start(plain: Bool = false) {
        guard phase == .active, startID == nil, !relay.sendingText, !relay.switching, !engine.connecting,
              !engine.isActive || engine.isPaused else { return }
        if !plain && relay.isLoggedIn && !relay.activeWorkspaceID.isEmpty && relay.contextAllowed == nil {
            grant = true
            return
        }
        state.setComposing(false)
        let id = UUID()
        startID = id
        let admission = relay.voiceAdmissionID
        Task {
            defer { if id == startID { startID = nil } }
            guard id == startID, phase == .active else { return }
            guard relay.voiceAdmissionID == admission else { return }
            await relay.startVoice(plain: plain)
        }
    }

    private func send(_ request: TextReview, endCall: Bool) {
        Task {
            guard phase == .active, request.draft == relay.voiceDraft, request.generation == relay.switchID,
                  request.call == callRevision, hasCall == endCall, !relay.switching, !relay.sendingText else { return }
            if endCall { hangUp() }
            includeHistory = false
            await relay.sendCompanionText(includeHistory: request.history)
            if request.generation == relay.switchID && relay.voiceDraft.isEmpty { state.setComposing(false) }
        }
    }
}

private extension View {
    func stageShortcut() -> some View {
        font(.footnote.weight(.semibold)).buttonStyle(.bordered).tint(.teal).frame(minHeight: 44)
    }
}

extension View {
    func v5GrantPrompt(relay: RemoteRelayCoordinator, presented: Binding<Bool>) -> some View {
        let generation = relay.switchID
        return alert("允许接续「\(relay.currentWorkspaceName)」？", isPresented: presented) {
            Button("允许接续") {
                guard relay.switchID == generation, !relay.switching else { return }
                relay.setGrant(true)
                relay.showToast("已授权，点麦克风开始")
            }
            Button("仅普通聊天") {
                guard relay.switchID == generation, !relay.switching else { return }
                relay.setGrant(false)
                relay.showToast("已选择普通聊天，点麦克风开始")
            }
            Button("取消", role: .cancel) {}
        } message: {
            Text("电脑 \(relay.activeHost?.label ?? "") · 工作区 ID \(relay.activeWorkspaceID)\n允许后，云端语音可使用此工作区最近最多 6 组有效问答和匹配的交接摘要。可随时撤回，写入角色记忆另行确认。")
        }
    }
}
