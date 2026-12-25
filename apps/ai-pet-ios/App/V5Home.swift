import SwiftUI
import Combine
import AIPetCore

/// Keeps the stage at one view identity across both presentation modes.
struct V5Home: View {
    @ObservedObject var relay: RemoteRelayCoordinator
    @ObservedObject var standby: PetStandby
    @Environment(\.dynamicTypeSize) private var typeSize
    @Binding var link: URL?
    @Binding var chatRequested: Bool
    @Binding var stageRequested: Bool
    @Binding var enabled: Bool
    @StateObject private var card = V5VoiceCard()
    @StateObject private var focus = PetCompanionModel()
    @AppStorage("kw.v5.introduced") private var introduced = false
    @State private var state = V5StageState(placement: V5AppearancePreferences.load())
    @State private var callActive = false
    @State private var section = Area.home
    @State private var editingFile = false
    @State private var sheet: Page?
    @State private var loginReturn: UUID?
    @State private var review: V5TargetReview?
    @State private var confirmSignOut = false
    @State private var memory = ""
    @State private var memoryOwner = UUID()
    @State private var showMemory = false
    @State private var fromComputer = false
    @State private var webVisible = false
    @State private var webLoaded = false
    @State private var showWelcome = false
    @Environment(\.scenePhase) private var phase

    private enum Area: String {
        case home = "陪伴", records = "记录", me = "我的", files = "本机文件"
        static let tabs: [Area] = [.home, .records, .me]
        var tab: Area { self == .files ? .me : self }
        var symbol: String {
            switch self {
            case .home: "heart"
            case .files: "folder"
            case .records: "clock"
            case .me: "person"
            }
        }
    }
    private enum Page: String, Identifiable {
        case remote, session, pairing, appearance, roles, gallery, tools, preferences, focus, privacy
        var id: String { rawValue }
    }
    private var voice: DoubaoRealtimeEngine { relay.realtime }
    private var stageVisible: Bool { !showWelcome && !webVisible && (section == .home || state.mode == .floating) }
    private var active: Bool { callActive || voice.isActive || voice.connecting || relay.resumeRequested }
    private var busy: Bool { editingFile || state.picker != nil || state.composing || webVisible || sheet != nil || showWelcome }

    var body: some View {
        content
            .tint(Color(red: 0.02, green: 0.42, blue: 0.36))
            .sheet(item: $sheet) { page in destination(page) }
            .onChange(of: sheet) { _, page in if page != nil { voice.phoneScreen.stop() } }
            .onChange(of: stageVisible) { _, visible in if !visible { voice.phoneScreen.stop() } }
            .onChange(of: state.placement) { _, value in V5AppearancePreferences.save(value) }
            .onChange(of: link, initial: true) { _, url in if url != nil { resumeNavigation() } }
            .onChange(of: chatRequested) { _, requested in if requested { resumeNavigation() } }
            .onChange(of: stageRequested) { _, requested in if requested { resumeNavigation() } }
            .onChange(of: relay.loginRequested) { _, requested in if requested { resumeNavigation() } }
            .onChange(of: editingFile) { _, editing in if !editing { resumeNavigation() } }
            .onChange(of: relay.isLoggedIn) { _, loggedIn in
                guard loggedIn, webVisible, let origin = loginReturn else { return }
                closeWeb()
                if origin != relay.switchID { go(.home) }
                relay.showToast("已登录，请核对目标后点麦克风")
            }
            .task {
                relay.refreshLoginScope()
                if !introduced && !relay.isLoggedIn && !active && link == nil && !webVisible && sheet == nil {
                    showWelcome = true
                }
                introduced = true
            }
    }

    private var workspacePage: some View {
        let show: (() -> Void)?
        if state.mode == .fullScreen {
            show = { showCompanion() }
        } else {
            show = nil
        }
        return WorkspaceView(openComputer: console, showFloating: show,
                             active: section == .files, editing: $editingFile)
    }

    private func standbyAction(_ title: String, icon: String) -> some View {
        HStack(spacing: 4) {
            if !typeSize.isAccessibilitySize { Image(systemName: icon).accessibilityHidden(true) }
            Text(title).lineLimit(1).minimumScaleFactor(0.7)
        }
        .frame(minWidth: 44, minHeight: 44)
        .contentShape(Rectangle())
    }

    private var content: some View {
        VStack(spacing: 0) {
            if !stageVisible && active {
                HStack {
                    Button("返回通话", systemImage: "waveform") { go(.home) }
                    Spacer()
                    Button("挂断", role: .destructive) { relay.terminateVoice() }
                }.padding(.horizontal).frame(minHeight: 44)
            }
            ZStack {
                if section == .home {
                    V5StageBackdrop(night: false).ignoresSafeArea()
                }
                workspacePage
                if section == .records { records }
                if section == .me { profile }
                if stageVisible {
                    VStack(spacing: 0) {
                        if section == .home { heading.disabled(state.composing || state.picker != nil) }
                        V5StageHost(relay: relay, state: $state, openConsole: console,
                                    openSession: { sheet = .session }, pair: { sheet = .pairing },
                                    fullScreen: { go(.home) }, stopFloating: { state.present(.fullScreen) },
                                    openChat: { chat() },
                                    appearance: { sheet = .appearance }, records: { go(.records) },
                                    roles: { sheet = .roles })
                        if section == .home && !state.composing && state.picker == nil {
                            HStack(spacing: 16) {
                                Button { sheet = .focus } label: {
                                    standbyAction("专注", icon: "timer")
                                }
                                Button { voice.phoneScreen.stop(); standby.enterNightMode() } label: {
                                    standbyAction("夜间待命", icon: "moon")
                                }.disabled(busy || active)
                            }
                            .buttonStyle(.plain).foregroundStyle(Color.stageJade)
                            .padding(.horizontal, 18).frame(minHeight: 44)
                            .background(.white.opacity(0.9), in: Capsule()).padding(.bottom, 10)
                        }
                    }
                }
                if webLoaded {
                    VStack(spacing: 0) {
                        HStack {
                            Button("返回", systemImage: "chevron.backward") { closeWeb() }
                            Spacer()
                            Text(loginReturn == nil ? "网页聊天" : "登录后返回陪伴").font(.subheadline)
                        }.padding(.horizontal).frame(minHeight: 44)
                        ExtensionChatView(visible: webVisible)
                    }
                    .background(.background)
                    .opacity(webVisible ? 1 : 0).allowsHitTesting(webVisible).accessibilityHidden(!webVisible)
                }
                if showWelcome { welcome }
            }
            if !webVisible && !showWelcome {
                HStack(spacing: 0) {
                    ForEach(Area.tabs, id: \.self) { item in
                        Button { go(item) } label: {
                            VStack(spacing: 4) {
                                Image(systemName: item.symbol).font(.system(size: 20))
                                Text(item.rawValue).font(.caption)
                            }.frame(maxWidth: .infinity, minHeight: 54).contentShape(Rectangle())
                        }
                        .foregroundStyle(section.tab == item ? Color.stageJade : Color.secondary)
                        .accessibilityAddTraits(section.tab == item ? .isSelected : [])
                        .accessibilityIdentifier("v5-tab-" + item.symbol)
                    }
                }.background(.regularMaterial)
            }
        }
        .overlay(alignment: .top) {
            if !stageVisible && !relay.toastMessage.isEmpty {
                Text(relay.toastMessage).font(.callout).padding(10).background(.regularMaterial, in: Capsule())
                    .allowsHitTesting(false)
            }
        }
        .background(V5CardObserver(voice: voice, card: card))
        .background(V5FocusClock(model: focus, presented: sheet == .focus))
        .onReceive(voice.$isActive.removeDuplicates()) { value in
            // The coordinator retains one engine. Re-evaluate navigation when it ends.
            callActive = value
        }
    }

    @ViewBuilder private var heading: some View {
        if typeSize.isAccessibilitySize {
            // Keep a single navigation row so the transcript remains scrollable.
            HStack(spacing: 12) {
                Button { sheet = .roles } label: {
                    Image(systemName: "person.crop.circle").font(.system(size: 26))
                        .frame(width: 44, height: 44).contentShape(Rectangle())
                }
                .accessibilityLabel(FeiyuRole.displayName(relay.roleID))
                Spacer(minLength: 0)
                Button { chat() } label: {
                    Image(systemName: "bubble.left.and.bubble.right").font(.system(size: 23))
                        .frame(width: 44, height: 44).contentShape(Rectangle())
                }
                .accessibilityLabel("网页聊天")
                Button(action: showCompanion) {
                    Text("悬浮").frame(minHeight: 44).contentShape(Rectangle())
                }
            }
            .foregroundStyle(Color.stageJade).padding(.horizontal, 12)
            .background(.regularMaterial, in: Capsule()).padding(.horizontal, 12)
        } else {
            HStack {
                Button { sheet = .roles } label: {
                    Label(FeiyuRole.displayName(relay.roleID), systemImage: "chevron.down")
                }
                Spacer()
                Button("网页聊天", systemImage: "bubble.left.and.bubble.right") { chat() }
                    .labelStyle(.iconOnly).frame(width: 44, height: 44)
                Button("悬浮", systemImage: "arrow.down.right.and.arrow.up.left", action: showCompanion)
            }.buttonStyle(.bordered).buttonBorderShape(.capsule).padding(.horizontal, 12)
                .environment(\.colorScheme, .light)
        }
    }
    private var welcome: some View {
        VStack(spacing: 24) {
            HStack {
                Text(BrandConfig.shared.displayName).bold()
                Spacer()
                Button("本机文件") { go(.files) }
            }
            Spacer()
            Text("你好，我是" + FeiyuRole.displayName(relay.roleID) + "。").font(.title.bold())
            PetAnimRotationView(relay: relay, compact: true).frame(width: 160, height: 160)
            Spacer()
            VStack(spacing: 12) {
                Text("登录后，点麦克风就能和我说话。").font(.subheadline)
                Button("登录 " + BrandConfig.shared.displayName) { chat(login: true) }
                    .buttonStyle(.borderedProminent).controlSize(.large)
                Button("先连接电脑") { go(.home); sheet = .pairing }
                Button("进入陪伴") { go(.home) }
            }.frame(maxWidth: .infinity).padding(18).background(.regularMaterial, in: RoundedRectangle(cornerRadius: 24))
        }.padding().background(V5StageBackdrop(night: false).ignoresSafeArea())
            .environment(\.colorScheme, .light)
    }

    private var records: some View {
        NavigationStack {
            ScrollViewReader { reader in
                List {
                    Picker("来源", selection: $fromComputer) {
                        Text("角色").tag(false)
                        Text("电脑").tag(true)
                    }.pickerStyle(.segmented)
                    Section(relay.currentTitle) {
                        if fromComputer {
                            let lines = relay.snapshot?.messages.filter { ["assistant", "user"].contains($0.role) } ?? []
                            if lines.isEmpty { Text("暂无可显示的电脑记录").foregroundStyle(.secondary) }
                            ForEach(lines) { line in
                                message(line.role == "user" ? "我" : "电脑", line.text + (line.truncated ? "（已截断）" : ""))
                            }
                        } else {
                            if voice.transcript.isEmpty { Text("这里会显示当前会话的对话。").foregroundStyle(.secondary) }
                            ForEach(voice.transcript) { line in
                                message(line.isUser ? "我" : FeiyuRole.displayName(relay.roleID), line.text)
                            }
                        }
                    }
                    Section {
                        if !fromComputer && relay.hasVault && !relay.memoryPreview.isEmpty {
                            Button("保存到角色记忆") {
                                memory = relay.memoryPreview
                                memoryOwner = relay.switchID
                                showMemory = true
                            }
                        }
                        Button("派发任务", action: console)
                    }.id("latest")
                    if !fromComputer {
                        V5LocalRecords(relay: relay, voice: voice, screen: voice.phoneScreen)
                    }
                }
                .navigationTitle("对话记录")
                .toolbar {
                    Button("回到最新") { reader.scrollTo("latest", anchor: .bottom) }
                    Button("网页聊天", systemImage: "bubble.right") { chat() }
                }
                .alert("确认保存到当前角色记忆？", isPresented: $showMemory) {
                    Button("保存") { Task { await relay.saveChosenMemory(preview: memory, generation: memoryOwner) } }
                    Button("取消", role: .cancel) {}
                } message: { Text(memory) }
                .onChange(of: relay.switchID) { _, _ in showMemory = false; memory = "" }
            }
        }
    }
    private func message(_ sender: String, _ text: String) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(sender).font(.caption.bold()).foregroundStyle(.secondary)
            Text(text).textSelection(.enabled)
        }.padding(.vertical, 6)
    }

    private var profile: some View {
        NavigationStack {
            List {
                Section(BrandConfig.shared.displayName) {
                    if relay.isLoggedIn {
                        Button("退出账号", role: .destructive) { confirmSignOut = true }
                    } else { Button("登录") { chat(login: true) } }
                    Button("本机文件", systemImage: "folder") { go(.files) }
                        .accessibilityIdentifier("v5-local-files")
                    Button("选择伙伴", systemImage: "person.2") { sheet = .roles }
                    Button("动作图册", systemImage: "rectangle.stack") { sheet = .gallery }
                }
                Section {
                    Button("悬浮外观", systemImage: "slider.horizontal.3") { sheet = .appearance }
                    Button("语音与隐私", systemImage: "lock") { sheet = .privacy }
                    Button("电脑、引擎与审批", systemImage: "desktopcomputer", action: console)
                    Button("使用偏好", systemImage: "gearshape") { sheet = .preferences }
                    Button("网页聊天", systemImage: "bubble.right") { chat() }
                }
                Section {
                    Button("开发工具 · " + Development.version) { sheet = .tools }
                    Button("返回经典界面") { enabled = false }
                        .disabled(active || relay.switching || relay.isSubmitting || relay.sendingText)
                } footer: {
                    if let build = Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String {
                        Text("版本 " + Development.version + "（" + build + "）")
                    }
                }
            }
            .navigationTitle("我的")
            .alert("退出账号并结束语音？", isPresented: $confirmSignOut) {
                Button("退出", role: .destructive) { relay.signOut(); webLoaded = false }
                Button("取消", role: .cancel) {}
            } message: { Text("保留已配对的电脑和本机文件。") }
        }
    }

    @ViewBuilder private func destination(_ page: Page) -> some View {
        switch page {
        case .remote: RemoteAgentView(relay: relay)
        case .session: RemoteAgentView(relay: relay, sessionDetail: true)
        case .pairing: RemoteHostSettingsSheet(relay: relay)
        case .gallery: WorkGalleryView()
        case .preferences: CompanionSettings()
        case .tools: DevelopmentView()
        default:
            NavigationStack {
                Group {
                    switch page {
                    case .roles:
                        List(FeiyuRole.all) { role in
                            Button {
                                if role.id == relay.roleID { sheet = nil }
                                else { review = V5TargetReview(.role(role.id), relay: relay) }
                            } label: {
                                HStack {
                                    Image("portrait_" + role.id).resizable().scaledToFit()
                                        .frame(width: 52, height: 52).accessibilityHidden(true)
                                    VStack(alignment: .leading) {
                                        Text(role.name).bold()
                                        Text(role.focus).font(.caption).foregroundStyle(.secondary)
                                    }
                                    Spacer()
                                    if role.id == relay.roleID { Image(systemName: "checkmark") }
                                }
                            }
                        }
                        .v5TargetReview($review, relay: relay) { sheet = nil }.navigationTitle("选择伙伴")
                    case .appearance:
                        V5Appearance(placement: $state.placement) {
                            PetAnimRotationView(relay: relay, compact: true)
                        }
                    case .focus: V5Focus(model: focus)
                    case .privacy: privacy
                    default: EmptyView()
                    }
                }.toolbar { Button("完成") { sheet = nil } }
            }
        }
    }
    private var privacy: some View {
        Form {
            Section("当前工作区") {
                Text(relay.currentWorkspaceName.isEmpty ? "未选择工作区" : relay.currentWorkspaceName)
                if relay.contextAllowed == true {
                    Button("撤回接续授权", role: .destructive) { relay.setGrant(false) }
                } else { Text("尚未授权接续。可从陪伴页的「快捷操作 → 偏好与授权」中授权。") }
            }
            V5LocalRecords(relay: relay, voice: voice, screen: voice.phoneScreen)
            Section("实时活动") {
                Text("开启实时活动后，锁屏上可能显示通话状态，不显示对话正文。点按返回不会开启麦克风。未开启时，可回到应用挂断。")
            }
        }
        .navigationTitle("语音与隐私")
    }

    private func closeWeb() {
        webVisible = false
        loginReturn = nil
        relay.dismissLoginRequest()
    }
    private func closePicker() {
        if state.picker != nil {
            relay.cancelSelection()
            state.setPicker(nil)
        }
    }

    private func chat(login: Bool = false) {
        showWelcome = false
        sheet = nil
        relay.pauseForSelection()
        closePicker()
        state.setComposing(false)
        loginReturn = login ? relay.switchID : nil
        webLoaded = true
        webVisible = true
    }
    private func showCompanion() {
        guard !editingFile, !webVisible, !state.composing, state.picker == nil else { return }
        state.present(.floating)
        section = .files
        relay.showToast("仅在应用内悬浮，点陪伴回到全屏")
    }

    private func go(_ next: Area) {
        showWelcome = false
        closeWeb()
        if next != .home { relay.pauseForSelection() }
        closePicker()
        state.setComposing(false)
        state.present(.fullScreen)
        section = next
    }
    private func console() {
        closePicker()
        relay.pauseForSelection()
        sheet = .remote
    }
    // A system return must not dismiss an open file or discard its edits.
    private func resumeNavigation() {
        guard !editingFile else { return }
        let wantsChat = chatRequested
        let wantsStage = stageRequested
        chatRequested = false
        stageRequested = false
        guard let url = link else {
            if relay.loginRequested { chat(login: true) }
            else if wantsChat { chat() }
            else if wantsStage { go(.home) }
            return
        }
        link = nil
        showWelcome = false
        if url == PetActivityAttributes.chatURL { sheet = nil; go(.home) }
        else if url == PetActivityAttributes.remoteTaskURL || url == PetActivityAttributes.approvalURL {
            console()
            Task { await relay.focusPendingApprovalFromLiveSummary() }
        } else if WidgetLink.accepts(url) { sheet = .tools }
        else { relay.showToast("无法打开此链接", isError: true) }
    }
}

/// The role transcript also contains local text turns. Freeze the exact set of
/// rows and the owner so a delayed confirmation cannot clear a different list.
private struct V5LocalRecords: View {
    @ObservedObject var relay: RemoteRelayCoordinator
    @ObservedObject var voice: DoubaoRealtimeEngine
    @ObservedObject var screen: PhoneScreen
    @Environment(\.scenePhase) private var phase
    @State private var pending: Request?
    @State private var notice = ""

    private struct Request: Equatable {
        let generation: UUID
        let admission: UUID
        let target: RelayTarget
        let session: String?
        let conversation: String?
        let rows: [UUID]
        let title: String
    }

    private var request: Request {
        let title = [FeiyuRole.displayName(relay.roleID), relay.v5WorkspaceLabel(relay.activeWorkspaceID), relay.v5SessionLabel()]
            .filter { !$0.isEmpty }.joined(separator: " · ")
        return Request(generation: relay.switchID, admission: relay.voiceAdmissionID, target: relay.target,
                       session: relay.snapshot?.id, conversation: relay.snapshot?.conversationId,
                       rows: voice.transcript.map(\.id), title: title)
    }

    private var blocked: String? {
        if voice.isActive || voice.connecting || voice.isPaused || relay.resumeRequested {
            return "请先挂断通话，再清除本机会话记录。"
        }
        if screen.mode == .photo { return "请先移除截图，再清除本机会话记录。" }
        if screen.mode != .off { return "请先停止共享，再清除本机会话记录。" }
        if relay.switching || relay.isSubmitting || relay.sendingText { return "请等当前操作结束后再清除。" }
        if voice.transcript.isEmpty { return "当前会话没有本机记录。" }
        if !relay.canClearCurrentConversation { return "当前会话尚未就绪，暂时不能清除。" }
        return nil
    }

    var body: some View {
        Section {
            Button(role: .destructive) {
                guard phase == .active, blocked == nil else { return }
                notice = ""
                pending = request
            } label: {
                Text("清除本会话的语音记录").frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                    .contentShape(Rectangle())
            }
            .disabled(blocked != nil)
        } header: {
            Text("本机记录")
        } footer: {
            Text(notice.isEmpty ? (blocked ?? "包含本机语音和文字问答。保留电脑原文、角色记忆和其他会话。") : notice)
        }
        .alert("清除当前会话的本机记录？", isPresented: Binding(
            get: { pending != nil }, set: { if !$0 { pending = nil } }
        ), presenting: pending) { frozen in
            Button("清除", role: .destructive) {
                guard phase == .active, blocked == nil, request == frozen, relay.clearCurrentConversation() else {
                    notice = "状态已变化，未清除。请重新核对。"
                    return
                }
                pending = nil
                notice = "已清除当前会话的本机记录。"
            }
            Button("取消", role: .cancel) {}
        } message: { frozen in
            Text("\(frozen.title)\n仅清除本机的 \(frozen.rows.count) 条语音和文字记录，无法恢复。保留电脑原文、角色记忆和其他会话。")
        }
        .onChange(of: request) { old, next in
            if pending != nil { pending = nil; notice = "记录或目标已变化，未清除。请重新核对。" }
            else if old.generation != next.generation || !next.rows.isEmpty { notice = "" }
        }
        .onChange(of: blocked) { _, reason in
            if reason != nil { pending = nil }
        }
        .onChange(of: phase) { _, next in if next != .active { pending = nil } }
    }
}

private struct V5CardObserver: View {
    @ObservedObject var voice: DoubaoRealtimeEngine
    @ObservedObject var card: V5VoiceCard
    @Environment(\.scenePhase) private var phase
    var body: some View {
        Color.clear.allowsHitTesting(false)
            .onChange(of: phase) { _, next in
                guard next == .active, voice.isActive else { return }
                card.sync(active: true, paused: voice.isPaused, muted: voice.isMuted, cleanupOnly: true)
            }
            .onChange(of: [voice.isActive, voice.isPaused, voice.isMuted], initial: true) { _, values in
                card.sync(active: values[0], paused: values[1], muted: values[2])
            }
    }
}
