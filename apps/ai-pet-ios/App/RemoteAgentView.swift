import SwiftUI
import AIPetCore

/// Remote Codex / Antigravity task console with Dynamic Island sync and foreground continuous voice input.
struct RemoteAgentView: View {
    @ObservedObject var relay: RemoteRelayCoordinator
    var sessionDetail = false
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var scenePhase
    @StateObject private var voice = RemoteVoiceController()

    @State private var showHostSettings = false
    @State private var showVoiceDeck = false
    @State private var lastSpokenMessageID = ""
    @State private var pendingTarget: V5TargetReview?
    @State private var taskReview: V5TaskReview?
    @State private var draftGeneration: UUID?
    @State private var responding: Set<[String]> = []
    @State private var listeningRequest: UUID?
    @State private var dictatedDraft = false
    @State private var questionAnswers: [String: String] = [:]

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                if relay.resumeRequested {
                    HStack {
                        Label("语音已暂停", systemImage: "pause.circle").font(.subheadline)
                        Spacer()
                        Button("返回通话") { dismiss() }
                        Button("挂断", role: .destructive) { relay.terminateVoice() }
                    }.padding(.horizontal).frame(minHeight: 44)
                }
                ScrollView {
                    VStack(alignment: .leading, spacing: 14) {
                        if sessionDetail {
                            Label(relay.v5WorkspaceLabel(relay.activeWorkspaceID), systemImage: "folder")
                                .font(.subheadline).foregroundStyle(.secondary)
                        } else {
                            petStageHeader
                            islandSyncCard
                            Group {
                                roleStrip
                                routingStrip
                            }.disabled(relay.switching || relay.isSubmitting)
                        }
                        if relay.awaitingReceipt != nil {
                            Button("派发结果待确认，查询原任务", systemImage: "arrow.clockwise") {
                                Task { await relay.syncSession() }
                            }.disabled(relay.isSubmitting)
                        } else if relay.handshake != nil && !relay.targetChecksAvailable {
                            Text("电脑未提供目标核对，暂不能派发。仍可查询已支持的会话。")
                                .font(.footnote).foregroundStyle(.secondary)
                        }
                        if !relay.statusMessage.isEmpty {
                            HStack(spacing: 6) {
                                if relay.handshake != nil {
                                    Text(relay.activeRouteKind.displayBadge)
                                        .font(.caption2.weight(.semibold))
                                        .padding(.horizontal, 8)
                                        .padding(.vertical, 3)
                                        .background(relay.activeRouteKind == .lan ? Color.teal.opacity(0.14) : Color.indigo.opacity(0.14), in: Capsule())
                                        .foregroundStyle(relay.activeRouteKind == .lan ? .teal : .indigo)
                                }
                                Text(relay.statusMessage)
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                        }
                        if let snap = relay.snapshot {
                            ForEach(snap.pending) { pending in approvalCard(pending, task: snap) }
                        }
                        if !sessionDetail { otherTasksAndControls }
                        messageFeed
                    }
                    .padding(16)
                }

                Divider()

                if showVoiceDeck {
                    voiceDeck
                        .padding(.horizontal, 14)
                        .padding(.top, 10)
                        .padding(.bottom, 6)
                        .background(.ultraThinMaterial)
                    Divider()
                }

                composerBar
                    .padding(12)
                    .background(.bar)
            }
            .background(Color(red: 0.96, green: 0.96, blue: 0.94))
            .navigationTitle(sessionDetail ? relay.v5SessionLabel() : "\(FeiyuRole.displayName(relay.roleID)) · 远程控制台")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    if sessionDetail {
                        Button("同步", systemImage: "arrow.clockwise") { Task { await relay.syncSession() } }
                            .disabled(relay.isSubmitting || relay.switching)
                    } else {
                        Button("配置电脑") { stopDictation(); showHostSettings = true }
                            .accessibilityIdentifier("open-remote-host-settings")
                    }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("完成") { dismiss() }
                }
            }
            .v5TargetReview($pendingTarget, relay: relay)
            .sheet(item: $taskReview) { review in
                V5TaskReviewSheet(review: review, cancel: { taskReview = nil }, confirm: {
                    guard taskReview?.id == review.id else { return }
                    taskReview = nil
                    Task { await dispatch(review) }
                })
            }
            .sheet(isPresented: $showHostSettings) {
                RemoteHostSettingsSheet(relay: relay)
            }
            .overlay(alignment: .top) {
                if !relay.toastMessage.isEmpty {
                    Text(relay.toastMessage)
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(.white)
                        .padding(.horizontal, 16)
                        .padding(.vertical, 10)
                        .background(
                            (relay.toastIsError ? Color.red.opacity(0.92) : Color.teal.opacity(0.95)),
                            in: Capsule()
                        )
                        .shadow(color: .black.opacity(0.16), radius: 8, y: 3)
                        .padding(.top, 10)
                        .padding(.horizontal, 16)
                        .transition(.move(edge: .top).combined(with: .opacity))
                        .animation(.easeInOut(duration: 0.22), value: relay.toastMessage)
                }
            }
            .onAppear {
                draftGeneration = relay.switchID
                voice.handleSceneActive(scenePhase == .active)
                voice.setDraftFromEditor(relay.taskDraft)
                voice.canDispatchNow = { [weak relay] in relay?.canDispatchNow ?? false }
                voice.onListeningStateChanged = { [weak relay] listening in
                    relay?.setVoiceListening(listening)
                }
                voice.onDispatchDraft = { [weak relay, weak voice] text in
                    // The opt-in countdown only applies to foreground dictation.
                    // Keep the draft until a matching receipt arrives.
                    guard let relay, let voice, draftGeneration == relay.switchID else { return }
                    voice.setDraftFromEditor(text)
                    guard voice.policy.autoSendMode, scenePhase == .active, pendingTarget == nil else { return }
                    let review = V5TaskReview(relay: relay, text: text, inputMode: "voice")
                    Task { await dispatch(review) }
                }
                if relay.activeHost == nil {
                    showHostSettings = true
                } else if relay.handshake == nil {
                    Task { await relay.refreshHandshake() }
                }
            }
            .onDisappear {
                stopDictation()
                voice.onDispatchDraft = nil
                voice.handleSceneActive(false)
                draftGeneration = nil
                taskReview = nil
            }
            .onChange(of: relay.switching) { _, busy in
                if busy { stopDictation(); taskReview = nil }
            }
            .onChange(of: relay.switchID) { _, generation in
                stopDictation()
                draftGeneration = generation
                dictatedDraft = false
                pendingTarget = nil
                taskReview = nil
                voice.setDraftFromEditor(relay.taskDraft)
                questionAnswers.removeAll()
                lastSpokenMessageID = ""
            }
            .onChange(of: voice.draft) { _, next in
                if taskReview?.text != trimmedDraft { taskReview = nil }
                if draftGeneration == relay.switchID && next == voice.draft {
                    if relay.taskDraft != next {
                        dictatedDraft = !next.isEmpty
                        relay.taskDraft = next
                    } else if next.isEmpty { dictatedDraft = false }
                }
            }
            .onChange(of: scenePhase) { _, next in
                if next != .active {
                    taskReview = nil
                    pendingTarget = nil
                    listeningRequest = nil
                }
                voice.handleSceneActive(next == .active)
            }
            .onChange(of: relay.snapshot?.cursor) { _, _ in
                maybeSpeakCompletedReply()
            }
        }
    }

    @ViewBuilder private var otherTasksAndControls: some View {
        ForEach(relay.previousTasks.values.sorted { $0.updatedAt > $1.updatedAt }) { previous in
            VStack(alignment: .leading) {
                Text("\(previous.workspaceName) · \(previous.title ?? previous.id) · \(previous.backend)")
                    .font(.caption.bold())
                Text(previous.displayState).font(.caption)
                Text(FeiyuRole.displayName(previous.roleId) + " · " + (previous.accountId ?? "默认账号"))
                    .font(.caption).foregroundStyle(.secondary)
                if previous.isActive || previous.busy { interruptButton(previous) }
                ForEach(previous.pending) { item in approvalCard(item, task: previous) }
            }
        }
        if relay.handshake?.capabilities.macControl == true
            || relay.handshake?.capabilities.screenshots == true
            || !relay.macPendingApprovals.isEmpty
            || relay.latestMacScreenshotData != nil {
            macControlSection
        }
    }

    private var petStageHeader: some View {
        HStack(spacing: 12) {
            PetAnimRotationView(relay: relay, compact: true)
                .frame(width: 78, height: 78)
                .background(Color.teal.opacity(0.08), in: RoundedRectangle(cornerRadius: 18))

            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 6) {
                    Text(FeiyuRole.displayName(relay.roleID))
                        .font(.headline)
                    let pool = relay.petManifest?.pool(for: relay.roleID)
                    if let count = pool?.ainiangActionCount, count > 0 {
                        Text("\(count) 动作")
                            .font(.caption2.weight(.semibold))
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2)
                            .background(Color.teal.opacity(0.14), in: Capsule())
                            .foregroundStyle(.teal)
                    }
                }
                Text(relay.activeHost == nil
                     ? "轻点左上角「配置电脑」自动发现同一 Wi-Fi 电脑"
                     : "\(relay.activeHost?.label ?? "") · \(FeiyuRole.backendDisplayName(relay.activeBackend)) · \(relay.currentWorkspaceName.isEmpty ? "选工作区" : relay.currentWorkspaceName)")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
            }
            Spacer(minLength: 0)
        }
        .padding(12)
        .background(.white, in: RoundedRectangle(cornerRadius: 16))
    }

    private var islandSyncCard: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Label("同步任务状态到灵动岛", systemImage: "sparkles.rectangle.stack")
                    .font(.subheadline.weight(.semibold))
                Spacer()
                Toggle("", isOn: Binding(
                    get: { relay.liveActivityEnabled },
                    set: { value in Task { await relay.setLiveActivitySyncEnabled(value) } }
                ))
                .labelsHidden()
                .accessibilityIdentifier("toggle-island-sync")
            }
            HStack(spacing: 8) {
                Circle()
                    .fill(relay.liveActivityActive ? Color.teal : Color.secondary.opacity(0.4))
                    .frame(width: 8, height: 8)
                Text(relay.liveActivityActive ? "灵动岛与锁屏实时活动已激活" : "未开启实时活动")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                Spacer()
                if let focus = relay.liveSummary?.focus {
                    Text("\(focus.roleName) · \(focus.headline)")
                        .font(.caption2)
                        .foregroundStyle(.teal)
                        .lineLimit(1)
                }
            }
            if !relay.liveActivityNote.isEmpty {
                Text(relay.liveActivityNote)
                    .font(.caption2)
                    .foregroundStyle(.secondary)
            }
        }
        .padding(14)
        .background(.white, in: RoundedRectangle(cornerRadius: 16))
    }

    private var roleStrip: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(FeiyuRole.all) { role in
                    let selected = role.id == relay.roleID
                    Button {
                        if !selected { requestTarget(.role(role.id)) }
                    } label: {
                        Text(role.name)
                            .font(.caption.weight(.semibold))
                            .padding(.horizontal, 12)
                            .padding(.vertical, 7)
                            .background(selected ? Color.teal : Color.white, in: Capsule())
                            .foregroundStyle(selected ? .white : .primary)
                    }
                    .buttonStyle(.plain)
                }
            }
        }
    }

    private var routingStrip: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                Menu {
                    ForEach(relay.hosts) { host in
                        Button {
                            requestTarget(.host(host.id))
                        } label: {
                            Label(host.label, systemImage: host.id == relay.activeHost?.id ? "checkmark" : "desktopcomputer")
                        }
                    }
                    Divider()
                    Button("新增或编辑远程电脑…") { stopDictation(); showHostSettings = true }
                } label: {
                    chipLabel(relay.activeHost?.label ?? "配置电脑", icon: "desktopcomputer", tint: .primary)
                }

                Menu {
                    if let hs = relay.handshake, hs.daemonOnline {
                        ForEach(hs.backends.values.sorted(by: { $0.id < $1.id })) { info in
                            Button {
                                requestTarget(.backend(info.id))
                            } label: {
                                let suffix = info.isReady ? "可用" : "未安装"
                                Text("\(FeiyuRole.backendDisplayName(info.id)) · \(suffix)")
                            }
                            .disabled(!info.isReady)
                        }
                    } else {
                        Text("电脑端本地 MCP 服务未在线")
                    }
                } label: {
                    let ready = relay.isBackendReady(relay.activeBackend)
                    let label = (relay.handshake?.daemonOnline == true && !ready ? "⚠ " : "")
                        + FeiyuRole.backendDisplayName(relay.activeBackend)
                    chipLabel(label, icon: "cpu", tint: ready ? .teal : .orange)
                }

                Menu {
                    if let workspaces = relay.handshake?.workspaces, !workspaces.isEmpty {
                        ForEach(workspaces) { ws in
                            Button {
                                requestTarget(.workspace(ws))
                            } label: {
                                let src = ws.sourceLabel.isEmpty ? "" : " · \(ws.sourceLabel)"
                                let missing = ws.exists ? "" : "（目录缺失）"
                                let prefix = ws.id == relay.activeWorkspaceID ? "✓ " : ""
                                Text("\(prefix)\(ws.name)\(src)\(missing)")
                            }
                            .disabled(!ws.exists)
                        }
                    } else {
                        Text("未发现已授权工作区")
                    }
                } label: {
                    let wsCount = relay.handshake?.workspaces.count ?? 0
                    let wsTitle = relay.currentWorkspaceName.isEmpty
                        ? (wsCount > 0 ? "选工作区 (\(wsCount))" : "选工作区")
                        : relay.currentWorkspaceName
                    chipLabel(wsTitle, icon: "folder", tint: .primary)
                }

                Menu {
                    Button {
                        stopDictation()
                        relay.resetActiveSession()
                    } label: {
                        Label("+ 开启新会话", systemImage: "plus.bubble")
                    }
                    if !relay.sessions.isEmpty {
                        Divider()
                        ForEach(relay.sessions) { item in
                            Button {
                                if relay.needsConfirmation(item) { requestTarget(.session(item)) }
                                else if item.id != relay.snapshot?.id {
                                    stopDictation()
                                    let generation = relay.switchID
                                    Task {
                                        guard generation == relay.switchID, !relay.switching else { return }
                                        await relay.attachSession(item)
                                    }
                                }
                            } label: {
                                let tag = item.isNative ? "[原生]" : "[MCP]"
                                let wsPart = item.workspaceName.isEmpty ? "" : " · \(item.workspaceName)"
                                let activeMark = relay.snapshot?.id == item.id ? "✓ " : ""
                                Text("\(activeMark)\(tag) \(item.displayTitle)（\(FeiyuRole.backendDisplayName(item.backend))\(wsPart)）")
                            }.disabled(!relay.canSelect(item))
                        }
                    } else {
                        Divider()
                        Text("暂无历史会话，直接发任务即可创建")
                    }
                } label: {
                    let sessTitle = relay.currentTitle
                    chipLabel(sessTitle, icon: "text.bubble", tint: .primary)
                }

                Button("重新同步") { Task { await relay.syncSession() } }
                if !relay.approvalChoices.isEmpty {
                    Menu {
                        ForEach(relay.approvalChoices, id: \.self) { policy in
                            Button {
                                stopDictation()
                                relay.selectedApprovalMode = policy
                            } label: {
                                let prefix = relay.selectedApprovalMode == policy ? "✓ " : ""
                                Text("\(prefix)\(policy.displayName) (\(policy.rawValue))")
                            }
                        }
                    } label: {
                        chipLabel(
                            relay.selectedApprovalMode.shortBadge,
                            icon: "checkmark.shield",
                            tint: relay.selectedApprovalMode == .readonly ? .indigo : .teal
                        )
                    }
                }

                if relay.activeBackend == "codex", !relay.codexAccounts.isEmpty {
                    Menu {
                        Button {
                            requestTarget(.account(""))
                        } label: {
                            Text("\(relay.selectedCodexAccountID.isEmpty ? "✓ " : "")默认账号")
                        }
                        ForEach(relay.codexAccounts.filter { $0.id != "default" }) { acct in
                            Button {
                                requestTarget(.account(acct.id))
                            } label: {
                                let prefix = relay.selectedCodexAccountID == acct.id ? "✓ " : ""
                                Text("\(prefix)\(acct.name)")
                            }
                        }
                    } label: {
                        let chosen = relay.codexAccounts.first(where: { $0.id == relay.selectedCodexAccountID })?.name ?? "默认账号"
                        chipLabel(chosen, icon: "person.crop.circle", tint: .primary)
                    }
                }

                Button {
                    Task { await relay.refreshHandshake() }
                } label: {
                    chipLabel("刷新", icon: "arrow.clockwise", tint: .secondary)
                }
                .buttonStyle(.plain)
            }
        }
    }

    private func requestTarget(_ choice: V5TargetReview.Choice) {
        guard let review = V5TargetReview(choice, relay: relay) else { return }
        stopDictation()
        pendingTarget = review
    }

    private func stopDictation() {
        listeningRequest = nil
        voice.cancelAutoSend(resumeIfListening: false)
        if voice.isListening { voice.stopByUser() }
        if voice.isSpeakingReply { voice.stopSpeaking() }
    }

    private var trimmedDraft: String { voice.draft.trimmingCharacters(in: .whitespacesAndNewlines) }

    private func dispatch(_ review: V5TaskReview) async {
        guard scenePhase == .active, draftGeneration == relay.switchID,
              review.valid(relay, text: trimmedDraft) else {
            relay.showToast("任务或目标已变化，未派发", isError: true)
            return
        }
        let draft = voice.draft
        relay.taskDraft = draft
        if await relay.sendTask(review.text, inputMode: review.inputMode), relay.switchID == review.generation,
           relay.taskDraft == draft {
            relay.taskDraft = ""
            if voice.draft == draft { voice.clearDraft() }
        }
    }

    private func interruptButton(_ task: RelaySessionSnapshot) -> some View {
        Button("中断") {
            let generation = relay.switchID
            Task {
                guard relay.switchID == generation else { return }
                await relay.interruptSession(source: task.id)
            }
        }
        .buttonStyle(.bordered).tint(.red)
        .disabled(relay.handshake?.capabilities.interrupt != true)
        .accessibilityLabel("中断任务 " + (task.title ?? task.id))
    }

    private func chipLabel(_ title: String, icon: String, tint: Color) -> some View {
        Label(title, systemImage: icon)
            .font(.caption.weight(.medium))
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
            .background(.white, in: Capsule())
            .foregroundStyle(tint)
    }

    private func approvalCard(_ pending: RelayPendingApproval, task: RelaySessionSnapshot) -> some View {
        let source = task.id
        let supported = relay.handshake?.capabilities.approvals == true &&
            (!pending.hasQuestions || relay.handshake?.capabilities.questionApprovals == true)
        return VStack(alignment: .leading, spacing: 8) {
            Label(pending.title, systemImage: "exclamationmark.triangle.fill")
                .font(.subheadline.weight(.bold))
                .foregroundStyle(.orange)
            Text("\(FeiyuRole.displayName(task.roleId)) · \(task.backend) · \(task.accountId ?? "默认账号")")
                .font(.caption.bold())
            Text("\(task.workspaceName) · \(task.title ?? source)\n\(task.approvalMode ?? "沿用原策略") · 仅限本次请求")
                .font(.caption)
            if !supported { Text("电脑未提供此类审批，请在电脑上处理。").font(.caption) }
            Text(pending.detail)
                .font(.caption.monospaced())
                .textSelection(.enabled)
                .foregroundStyle(.primary)
            if pending.hasQuestions {
                VStack(alignment: .leading, spacing: 10) {
                    ForEach(pending.questions) { q in
                        let key = "\(source)::\(pending.id)::\(q.id)"
                        VStack(alignment: .leading, spacing: 6) {
                            if !q.header.isEmpty {
                                Text(q.header)
                                    .font(.caption.weight(.bold))
                                    .foregroundStyle(.secondary)
                            }
                            Text(q.prompt)
                                .font(.caption.weight(.medium))
                                .foregroundStyle(.primary)
                            if !q.options.isEmpty {
                                ScrollView(.horizontal, showsIndicators: false) {
                                    HStack(spacing: 6) {
                                        ForEach(q.options, id: \.self) { opt in
                                            let selected = questionAnswers[key] == opt
                                            Button {
                                                questionAnswers[key] = opt
                                            } label: {
                                                Text(opt)
                                                    .font(.caption2.weight(.semibold))
                                                    .padding(.horizontal, 10)
                                                    .padding(.vertical, 5)
                                                    .background(selected ? Color.teal : Color.white, in: Capsule())
                                                    .foregroundStyle(selected ? .white : .primary)
                                            }
                                            .buttonStyle(.plain)
                                        }
                                    }
                                }
                            }
                            TextField("输入你的回答…", text: Binding(
                                get: { questionAnswers[key] ?? "" },
                                set: { questionAnswers[key] = $0 }
                            ))
                            .textFieldStyle(.roundedBorder)
                            .font(.caption)
                        }
                    }
                    HStack(spacing: 8) {
                        Button("提交回答") {
                            var payload: [String: String] = [:]
                            for q in pending.questions {
                                let key = "\(source)::\(pending.id)::\(q.id)"
                                let ans = (questionAnswers[key] ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                                if !ans.isEmpty { payload[q.id] = ans }
                            }
                            guard !payload.isEmpty else { return }
                            respond(source, pending.id, answers: payload)
                        }
                        .buttonStyle(.borderedProminent)
                        .tint(.teal)

                        Button("取消") {
                            respond(source, pending.id, decision: "cancel")
                        }
                        .buttonStyle(.bordered)
                    }
                }
            } else {
                HStack(spacing: 8) {
                    if pending.decisions.isEmpty || pending.decisions.contains("accept") {
                        Button("允许") {
                            respond(source, pending.id, decision: "accept")
                        }
                        .buttonStyle(.borderedProminent)
                        .tint(.teal)
                    }
                    if pending.decisions.isEmpty || pending.decisions.contains("decline") {
                        Button("拒绝") {
                            respond(source, pending.id, decision: "decline")
                        }
                        .buttonStyle(.bordered)
                        .tint(.red)
                    }
                    if pending.decisions.contains("cancel") {
                        Button("取消") {
                            respond(source, pending.id, decision: "cancel")
                        }
                        .buttonStyle(.bordered)
                    }
                }
            }
        }
        .disabled(!supported || responding.contains([source, pending.id]))
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color(red: 1.0, green: 0.96, blue: 0.89), in: RoundedRectangle(cornerRadius: 16))
        .overlay(RoundedRectangle(cornerRadius: 16).stroke(Color.orange.opacity(0.6), lineWidth: 1))
    }

    private func respond(_ source: String?, _ id: String, decision: String = "", answers: [String: String]? = nil) {
        let key = [source ?? "", id]
        let generation = relay.switchID
        guard responding.insert(key).inserted else { return }
        Task {
            defer { responding.remove(key) }
            guard relay.switchID == generation else { return }
            if let source {
                await relay.respondApproval(source: source, pendingID: id, decision: decision, answers: answers)
            } else {
                await relay.respondMacApproval(approvalID: id, decision: decision)
            }
        }
    }

    private var macControlSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Label("Mac 远程操控", systemImage: "macwindow")
                    .font(.subheadline.weight(.bold))
                Spacer()
                if relay.handshake?.capabilities.screenshots == true {
                    Button {
                        Task { await relay.captureMacScreenshot() }
                    } label: {
                        Label("截屏", systemImage: "camera.viewfinder").font(.caption.weight(.semibold))
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                }

                if relay.handshake?.capabilities.macControl != true {
                    Text("仅截屏").font(.caption)
                } else if relay.macControlPaused {
                    Button("恢复控制") {
                        Task { await relay.resumeMacControl() }
                    }
                    .buttonStyle(.borderedProminent)
                    .tint(.teal)
                    .controlSize(.small)
                } else {
                    Button("紧急停止") {
                        Task { await relay.emergencyStopMac() }
                    }
                    .buttonStyle(.borderedProminent)
                    .tint(.red)
                    .controlSize(.small)
                }
            }

            if relay.handshake?.capabilities.screenshots == true {
                let owner = relay.switchID
                Button("撤销电脑记住的截屏许可") {
                    Task {
                        guard owner == relay.switchID else { return }
                        await relay.revokeScreenshotPermission()
                    }
                }
                .disabled(relay.switching)
                if !relay.screenshotPermissionMessage.isEmpty {
                    Text(relay.screenshotPermissionMessage).font(.caption)
                }
            }
            Text("截屏和操控分别授权。需要更改系统权限时，请在 Mac 的隐私与安全性设置中操作。")
                .font(.caption).foregroundStyle(.secondary)
            if let shotData = relay.latestMacScreenshotData, let uiImage = UIImage(data: shotData) {
                VStack(alignment: .trailing, spacing: 4) {
                    Image(uiImage: uiImage)
                        .resizable()
                        .scaledToFit()
                        .frame(maxHeight: 200)
                        .clipShape(RoundedRectangle(cornerRadius: 12))
                    Button("清除截屏预览") {
                        relay.clearMacScreenshot()
                    }
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                }
            }

            ForEach(relay.macPendingApprovals) { apr in
                VStack(alignment: .leading, spacing: 8) {
                    Label(apr.title, systemImage: "hand.raised.fill")
                        .font(.caption.weight(.bold))
                        .foregroundStyle(.red)
                    if !apr.detail.isEmpty {
                        Text(apr.detail)
                            .font(.caption.monospaced())
                            .foregroundStyle(.primary)
                            .textSelection(.enabled)
                    }
                    if let b64 = apr.thumbnailBase64,
                       let thumbData = Data(base64Encoded: b64),
                       let uiImg = UIImage(data: thumbData) {
                        Image(uiImage: uiImg)
                            .resizable()
                            .scaledToFit()
                            .frame(maxHeight: 150)
                            .clipShape(RoundedRectangle(cornerRadius: 10))
                    }
                    HStack(spacing: 8) {
                        Button("允许执行") {
                            respond(nil, apr.id, decision: "accept")
                        }
                        .buttonStyle(.borderedProminent)
                        .tint(.teal)
                        .controlSize(.small)

                        Button("拒绝") {
                            respond(nil, apr.id, decision: "decline")
                        }
                        .buttonStyle(.bordered)
                        .tint(.red)
                        .controlSize(.small)
                    }
                }
                .disabled(responding.contains(["", apr.id]) || relay.handshake?.capabilities.macControl != true)
                .padding(12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color.red.opacity(0.06), in: RoundedRectangle(cornerRadius: 12))
                .overlay(RoundedRectangle(cornerRadius: 12).stroke(Color.red.opacity(0.35), lineWidth: 1))
            }
        }
        .padding(14)
        .background(.white, in: RoundedRectangle(cornerRadius: 16))
    }

    private var messageFeed: some View {
        VStack(alignment: .leading, spacing: 10) {
            if let messages = relay.snapshot?.messages, !messages.isEmpty {
                ForEach(messages) { msg in
                    if msg.role == "tool" {
                        VStack(alignment: .leading, spacing: 4) {
                            let badge = msg.status == "inProgress" ? "进行中" : (msg.status == "failed" ? "失败" : "完成")
                            Text("⚙ \(msg.title) [\(badge)]")
                                .font(.caption.monospaced().weight(.semibold))
                                .foregroundStyle(.secondary)
                            if !msg.preview.isEmpty {
                                Text(msg.preview)
                                    .font(.caption2.monospaced())
                                    .foregroundStyle(.secondary)
                                    .lineLimit(4)
                            }
                        }
                        .padding(10)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(Color.black.opacity(0.04), in: RoundedRectangle(cornerRadius: 10))
                    } else {
                        let isUser = msg.role == "user"
                        HStack {
                            if isUser { Spacer(minLength: 36) }
                            Text(msg.text + (msg.truncated ? "\n（电脑快照已截断）" : ""))
                                .textSelection(.enabled)
                                .font(.callout)
                                .padding(12)
                                .background(isUser ? Color.teal.opacity(0.16) : Color.white,
                                            in: RoundedRectangle(cornerRadius: 14))
                            if !isUser { Spacer(minLength: 36) }
                        }
                    }
                }
            } else {
                VStack(alignment: .leading, spacing: 6) {
                    Text(relay.activeHost == nil
                         ? "尚未绑定远程电脑。点左上角「配置电脑」输入你的 Tailscale HTTPS 中继地址和配对 Token。"
                         : "已就绪。可以直接输入文字，或点右下角麦克风按钮开启连续语音派发任务。")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                }
                .padding(14)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(.white, in: RoundedRectangle(cornerRadius: 14))
            }
        }
    }

    private var voiceDeck: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Label(voice.isListening ? "连续收音中" : (voice.isSpeakingReply ? "播报回复中" : "连续语音待命"),
                      systemImage: voice.isListening ? "waveform" : "mic.fill")
                    .font(.caption.weight(.bold))
                    .foregroundStyle(voice.isListening ? .cyan : .teal)
                Spacer()
                ProgressView(value: voice.audioLevel)
                    .frame(width: 90)
                    .tint(.cyan)
            }
            Text(voice.statusNote)
                .font(.caption2)
                .foregroundStyle(.secondary)

            if !voice.partialTranscript.isEmpty {
                Text("实时识别：\(voice.partialTranscript)")
                    .font(.caption)
                    .padding(8)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color.cyan.opacity(0.12), in: RoundedRectangle(cornerRadius: 10))
            }

            if let remain = voice.autoSendCountdown {
                HStack {
                    Text("\(remain) 秒后自动发送…")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.teal)
                    Spacer()
                    Button("取消") { voice.cancelAutoSend(resumeIfListening: true) }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                    Button("立即发") { voice.dispatchNowFromAutoSend() }
                        .buttonStyle(.borderedProminent)
                        .tint(.teal)
                        .controlSize(.small)
                }
                .padding(8)
                .background(Color.teal.opacity(0.12), in: RoundedRectangle(cornerRadius: 10))
            }

            HStack(spacing: 8) {
                togglePill("连续监听", on: voice.policy.continuousMode) {
                    voice.setContinuousMode(!voice.policy.continuousMode)
                }
                togglePill("停顿自动发", on: voice.policy.autoSendMode) {
                    voice.setAutoSendMode(!voice.policy.autoSendMode)
                }
                togglePill("播报回复", on: voice.speakReplyEnabled) {
                    voice.speakReplyEnabled.toggle()
                    if !voice.speakReplyEnabled { voice.stopSpeaking() }
                }
                Spacer()
                Button(voice.isListening ? "暂停收音" : "开始说话") {
                    let request = UUID()
                    let target = relay.switchID
                    listeningRequest = request
                    Task {
                        await voice.toggleListening {
                            request == listeningRequest && scenePhase == .active &&
                                target == relay.switchID && !relay.switching
                        }
                        if request == listeningRequest { listeningRequest = nil }
                    }
                }
                .buttonStyle(.borderedProminent)
                .tint(voice.isListening ? .red : .cyan)
                .controlSize(.small)
                .disabled(listeningRequest != nil || relay.switching)
                .accessibilityIdentifier("toggle-continuous-voice")
            }
        }
    }

    private func togglePill(_ title: String, on: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text("\(title)：\(on ? "开" : "关")")
                .font(.caption2.weight(.medium))
                .padding(.horizontal, 8)
                .padding(.vertical, 5)
                .background(on ? Color.teal.opacity(0.16) : Color.white, in: Capsule())
                .foregroundStyle(on ? .teal : .secondary)
        }
        .buttonStyle(.plain)
    }

    private var composerBar: some View {
        let owner = relay.switchID
        return HStack(alignment: .bottom, spacing: 8) {
            Button {
                withAnimation { showVoiceDeck.toggle() }
                if !showVoiceDeck { stopDictation() }
            } label: {
                Image(systemName: voice.isListening ? "waveform.circle.fill" : "mic.circle.fill")
                    .font(.title2)
                    .foregroundStyle(voice.isListening ? .cyan : (showVoiceDeck ? .teal : .secondary))
            }
            .accessibilityLabel("连续语音输入")

            TextField("给\(FeiyuRole.displayName(relay.roleID))派任务…",
                      text: Binding(
                        get: { voice.draft },
                        set: { next in
                            guard owner == relay.switchID, draftGeneration == owner, !relay.switching else { return }
                            if next.isEmpty { dictatedDraft = false }
                            voice.cancelAutoSend(resumeIfListening: true)
                            voice.setDraftFromEditor(next)
                            relay.taskDraft = next
                        }
                      ),
                      axis: .vertical)
                .lineLimit(1...4)
                .textFieldStyle(.roundedBorder)
                .accessibilityIdentifier("remote-task-input")

            if let task = relay.snapshot, task.isActive || task.busy {
                interruptButton(task)
            } else {
                Button(relay.isSubmitting ? "发送中" : "发送") {
                    guard !trimmedDraft.isEmpty, owner == relay.switchID, draftGeneration == owner else { return }
                    stopDictation()
                    taskReview = V5TaskReview(relay: relay, text: trimmedDraft, inputMode: dictatedDraft ? "voice" : "text")
                }
                .buttonStyle(.borderedProminent)
                .tint(.teal)
                .disabled(!relay.canDispatchNow || voice.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                .accessibilityIdentifier("remote-task-send")
            }
        }
    }

    private func maybeSpeakCompletedReply() {
        guard scenePhase == .active, voice.speakReplyEnabled, !relay.switching, taskReview == nil,
              !relay.realtime.isActive, !relay.realtime.connecting,
              let snap = relay.snapshot,
              RelayRouteResolver.isSpeakableCompletionStatus(snap.status),
              let latest = snap.messages.last(where: { $0.role == "assistant" && !$0.text.isEmpty }),
              latest.id != lastSpokenMessageID else { return }
        lastSpokenMessageID = latest.id
        voice.speakReplyIfEnabled(latest.text)
    }
}

struct RemoteHostSettingsSheet: View {
    @ObservedObject var relay: RemoteRelayCoordinator
    var onConnected: (() -> Void)? = nil
    @Environment(\.dismiss) private var dismiss

    private enum PairingTab: String, CaseIterable, Identifiable {
        case wifi = "Wi-Fi 直连"
        case manual = "手动配置"
        var id: String { rawValue }
    }

    @StateObject private var discovery = LanDiscoveryIOS()
    @State private var selectedTab: PairingTab = .wifi
    @State private var editingID: String?
    @State private var label: String = ""
    @State private var url: String = ""
    @State private var token: String = ""
    @State private var activePinBadge: String = ""
    @State private var pairingMac: LanDiscoveryIOS.DiscoveredMac?
    @State private var manualPairMac: LanDiscoveryIOS.DiscoveredMac?
    @State private var nextManualMac: LanDiscoveryIOS.DiscoveredMac?
    @State private var hostReview: V5TargetReview?
    @State private var removal: RelayHostProfile?
    @State private var changedCert: LanDiscoveryIOS.DiscoveredMac?
    @State private var formError = ""

    private var editedHost: RelayHostProfile? {
        guard let address = RelayURLValidator.normalizeHTTPS(url)?.absoluteString else { return nil }
        return relay.hosts.first { $0.id == editingID && $0.baseURLString == address }
    }

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                Picker("连接方式", selection: $selectedTab) {
                    ForEach(PairingTab.allCases) { tab in
                        Text(tab.rawValue).tag(tab)
                    }
                }
                .pickerStyle(.segmented)
                .padding(.horizontal, 16)
                .padding(.vertical, 10)
                .background(.bar)

                Form {
                    if !formError.isEmpty { Text(formError).font(.footnote).foregroundStyle(.red) }
                    if selectedTab == .wifi {
                        wifiDirectSection
                    } else {
                        manualConfigSection
                    }
                }
            }
            .navigationTitle("连接电脑")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("关闭") { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("连接并保存") {
                        handleConnectAndSave()
                    }
                    .fontWeight(.semibold)
                }
            }
            .onAppear {
                if let active = relay.activeHost {
                    populate(from: active)
                }
                discovery.start()
            }
            .onDisappear {
                discovery.stop()
            }
            .onChange(of: discovery.hosts) { _, found in
                for mac in found {
                    _ = relay.refreshPairedLanURLIfMatched(mac)
                }
            }
            .onChange(of: selectedTab) { _, _ in formError = "" }
            .onChange(of: url) { old, new in
                if RelayURLValidator.normalizeHTTPS(old) != RelayURLValidator.normalizeHTTPS(new) { token = "" }
            }
            .v5TargetReview($hostReview, relay: relay) {
                guard let host = relay.activeHost else { return }
                if selectedTab == .manual { populate(from: host) }
                else { connectHostInBackgroundAndDismiss(host) }
            }
            .alert("移除这台电脑的配对？", isPresented: Binding(get: { removal != nil },
                   set: { if !$0 { removal = nil } }), presenting: removal) { host in
                Button("移除配对", role: .destructive) {
                    guard relay.hosts.contains(host), !relay.isSubmitting else { return }
                    relay.removeHost(id: host.id)
                    if editingID == host.id { clearForm() }
                }
                Button("取消", role: .cancel) {}
            } message: { host in Text("\(host.label)\n\(host.baseURLString)\n将移除本机保存的连接凭据。") }
            .alert("电脑的证书已变化", isPresented: Binding(get: { changedCert != nil },
                   set: { if !$0 { changedCert = nil } }), presenting: changedCert) { mac in
                Button("重新配对") { if discovery.hosts.contains(mac) { pairingMac = mac } }
                Button("取消", role: .cancel) {}
            } message: { mac in
                Text("\(mac.hostName)\n设备 \(mac.deviceId)\n新指纹 \(mac.shortPin)\n请先在电脑上核对，再发起新配对。")
            }
            .sheet(item: $pairingMac, onDismiss: {
                manualPairMac = nextManualMac
                nextManualMac = nil
            }) { mac in
                InteractivePairSheet(
                    mac: mac,
                    relay: relay,
                    onPaired: { saved, hs in
                        populate(from: saved)
                        let msg = hs.daemonOnline
                            ? "连接成功 · \(hs.hostName)（\(hs.availableBackendIDs.count) 个引擎 · \(hs.workspaces.count) 个工作区已就绪）"
                            : "已连上 \(hs.hostName)，但电脑端本地 MCP 未运行"
                        relay.showToast(msg, isError: !hs.daemonOnline)
                        dismiss()
                        onConnected?()
                    },
                    onSwitchToManualCode: {
                        nextManualMac = mac
                        pairingMac = nil
                    }
                )
            }
            .sheet(item: $manualPairMac) { mac in
                SixDigitPairSheet(mac: mac, relay: relay) { saved, hs in
                    populate(from: saved)
                    let msg = hs.daemonOnline
                        ? "连接成功 · \(hs.hostName)（\(hs.workspaces.count) 个工作区已就绪）"
                        : "已连上 \(hs.hostName)，但电脑端本地 MCP 未运行"
                    relay.showToast(msg, isError: !hs.daemonOnline)
                    dismiss()
                    onConnected?()
                }
            }
        }
    }

    @ViewBuilder
    private var wifiDirectSection: some View {
        Section {
            VStack(alignment: .leading, spacing: 6) {
                Text("选择同一 Wi-Fi 下的电脑，核对两端的安全码后在电脑上批准。找不到电脑时可切换到手动配置。")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                HStack(spacing: 6) {
                    Image(systemName: discovery.hosts.isEmpty ? "wifi" : "wifi.circle.fill")
                        .foregroundStyle(.teal)
                    Text(discovery.statusMessage)
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(discovery.hosts.isEmpty ? Color.secondary : Color.teal)
                }
            }
            .padding(.vertical, 2)

            ForEach(discovery.hosts) { mac in
                let existing = relay.store.findByDeviceId(mac.deviceId)
                let alreadyPaired = existing != nil && existing?.normalizedPin == mac.certSha256
                Button {
                    requestConnection(mac)
                } label: {
                    HStack(spacing: 10) {
                        Image(systemName: alreadyPaired ? "checkmark.seal.fill" : "macbook")
                            .foregroundStyle(.teal)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(mac.hostName)
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(.primary)
                            Text("\(mac.ip):\(mac.port) · \(alreadyPaired ? "已配对（点此直连）" : "点此一键请求配对")")
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                        }
                        Spacer()
                        Text(alreadyPaired ? "直连" : "一键配对")
                            .font(.caption.weight(.semibold))
                            .padding(.horizontal, 10)
                            .padding(.vertical, 5)
                            .background(alreadyPaired ? Color.teal.opacity(0.14) : Color.teal, in: Capsule())
                            .foregroundStyle(alreadyPaired ? Color.teal : Color.white)
                    }
                    .padding(.vertical, 2)
                }
                .buttonStyle(.plain)
            }
        } header: {
            Text("同一 Wi-Fi 自动发现")
        }

        if !relay.hosts.isEmpty {
            Section("已配对的电脑（轻点直连）") {
                ForEach(relay.hosts) { host in
                    HStack {
                        Button {
                            connectHostInBackgroundAndDismiss(host)
                        } label: {
                            VStack(alignment: .leading, spacing: 2) {
                                let tag = host.isPinnedLan ? "[Wi-Fi直连] " : "[HTTPS] "
                                Text((host.id == relay.activeHost?.id ? "✓ " : "") + tag + host.label)
                                    .font(.subheadline.weight(.medium))
                                Text(host.baseURLString)
                                    .font(.caption2)
                                    .foregroundStyle(.secondary)
                            }
                        }
                        .buttonStyle(.plain)
                        Spacer()
                        Button(role: .destructive) {
                            removal = host
                        } label: {
                            Image(systemName: "trash")
                        }
                    }
                }
            }
        }
    }

    @ViewBuilder
    private var manualConfigSection: some View {
        if !relay.hosts.isEmpty {
            Section("已保存的电脑") {
                ForEach(relay.hosts) { host in
                    HStack {
                        Button {
                            if relay.activeHost?.id == host.id { populate(from: host) }
                            else { hostReview = V5TargetReview(.host(host.id), relay: relay) }
                        } label: {
                            VStack(alignment: .leading, spacing: 2) {
                                let tag = host.isPinnedLan ? "[Wi-Fi直连] " : "[HTTPS] "
                                Text((host.id == relay.activeHost?.id ? "✓ " : "") + tag + host.label)
                                    .font(.subheadline.weight(.medium))
                                Text(host.baseURLString)
                                    .font(.caption2)
                                    .foregroundStyle(.secondary)
                                if host.isPinnedLan {
                                    Text("🔒 证书固定 SHA-256: \(host.shortPin)")
                                        .font(.caption2)
                                        .foregroundStyle(.teal)
                                }
                            }
                        }
                        .buttonStyle(.plain)
                        Spacer()
                        Button(role: .destructive) {
                            removal = host
                        } label: {
                            Image(systemName: "trash")
                        }
                    }
                }
                Button("+ 新增另一台电脑") {
                    clearForm()
                }
            }
        }

        Section("手动配置 / Tailscale 远程地址") {
            TextField("主机名称（例如 MacBook Air）", text: $label)
            TextField("https://relay.example.com:8443", text: $url)
                .keyboardType(.URL)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
            if !activePinBadge.isEmpty && editedHost != nil {
                Label("已启用 Wi-Fi 证书固定（SHA-256: \(activePinBadge)）", systemImage: "lock.shield.fill")
                    .font(.caption2)
                    .foregroundStyle(.teal)
            }
            if editingID != nil && editedHost == nil {
                Text("新地址会单独保存，请输入对应的配对凭据。").font(.footnote).foregroundStyle(.secondary)
            }
            SecureField(editedHost == nil ? "配对 Token（仅保存在 iOS Keychain）" : "留空沿用这台电脑的配对 Token", text: $token)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
            Button("连接并保存") {
                handleConnectAndSave()
            }
            .fontWeight(.semibold)
        }
    }

    private func populate(from host: RelayHostProfile) {
        editingID = host.id
        label = host.label
        url = host.baseURLString
        token = ""
        formError = ""
        activePinBadge = host.shortPin
    }

    private func clearForm() {
        editingID = nil
        label = ""
        url = ""
        token = ""
        activePinBadge = ""
        formError = ""
    }

    private func requestConnection(_ mac: LanDiscoveryIOS.DiscoveredMac) {
        if let existing = relay.store.findByDeviceId(mac.deviceId) {
            guard existing.normalizedPin == mac.certSha256 else { changedCert = mac; return }
            connectHostInBackgroundAndDismiss(relay.refreshPairedLanURLIfMatched(mac) ?? existing)
        } else { pairingMac = mac }
    }

    private func connectHostInBackgroundAndDismiss(_ host: RelayHostProfile) {
        guard relay.activeHost?.id == host.id else {
            hostReview = V5TargetReview(.host(host.id), relay: relay)
            return
        }
        let generation = relay.switchID
        let request = relay.beginHostRequest()
        let savedToken = relay.store.token(for: host.id)
        let coordinator = relay
        let nextFlow = onConnected
        dismiss()
        coordinator.showToast("正在连接 \(host.label)…")
        Task { @MainActor in
            do {
                let hs = try await RelayHTTPClient.handshake(host: host, token: savedToken)
                guard request == coordinator.hostRequestID, generation == coordinator.switchID,
                      coordinator.activeHost?.id == host.id else { return }
                if let deviceID = host.deviceId, !hs.deviceId.isEmpty, hs.deviceId != deviceID {
                    coordinator.showToast("电脑身份不一致，请重新配对", isError: true)
                    return
                }
                await coordinator.refreshHandshake()
                guard request == coordinator.hostRequestID, coordinator.activeHost?.id == host.id,
                      coordinator.handshake != nil else { return }
                let msg = hs.daemonOnline
                    ? "连接成功 · \(hs.hostName)（\(hs.availableBackendIDs.count) 个引擎 · \(hs.workspaces.count) 个工作区已就绪）"
                    : "已连上 \(hs.hostName)，但电脑端本地 MCP 未运行"
                coordinator.showToast(msg, isError: !hs.daemonOnline)
                nextFlow?()
            } catch {
                if request == coordinator.hostRequestID, generation == coordinator.switchID {
                    coordinator.showToast("连接失败，请核对设备和网络", isError: true)
                }
            }
        }
    }

    private func handleConnectAndSave() {
        if selectedTab == .wifi {
            if let current = relay.activeHost {
                connectHostInBackgroundAndDismiss(current)
                return
            }
            if discovery.hosts.count == 1, let only = discovery.hosts.first {
                requestConnection(only)
                return
            }
            formError = discovery.hosts.isEmpty ? "暂未发现电脑，请稍候或切到手动配置。" : "请选择要连接的电脑。"
            return
        }

        let coordinator = relay
        let generation = relay.switchID
        let existing = editedHost
        let capturedID = existing?.id
        let capturedLabel = label
        let capturedURL = url
        // A saved credential can be used only for its original normalized endpoint.
        let capturedToken = token.isEmpty ? existing.map { relay.store.token(for: $0.id) } ?? "" : token
        let nextFlow = onConnected

        guard RelayURLValidator.normalizeHTTPS(capturedURL) != nil else {
            formError = "请输入合法的 https:// 中继地址。"
            return
        }
        guard capturedToken.trimmingCharacters(in: .whitespacesAndNewlines).count >= 24 else {
            formError = "请输入这台电脑的配对 Token，至少 24 位。"
            return
        }

        let request = relay.beginHostRequest()
        dismiss()
        coordinator.showToast("正在连接并保存…")
        Task { @MainActor in
            do {
                guard generation == coordinator.switchID, !coordinator.isSubmitting else { return }
                let hs = try await coordinator.saveHost(existingID: capturedID, label: capturedLabel,
                                                        baseURL: capturedURL, token: capturedToken, request: request)
                guard request == coordinator.hostRequestID, coordinator.handshake != nil else { return }
                let msg = hs.daemonOnline
                    ? "连接成功 · \(hs.hostName)（\(hs.availableBackendIDs.count) 个引擎 · \(hs.workspaces.count) 个工作区已就绪）"
                    : "已连上 \(hs.hostName)，但电脑端本地 MCP 未运行"
                coordinator.showToast(msg, isError: !hs.daemonOnline)
                nextFlow?()
            } catch is CancellationError { return }
            catch {
                coordinator.showToast("连接失败，请核对地址、配对凭据和网络", isError: true)
            }
        }
    }
}

/// Both pairing paths must still belong to the original account and selected device
/// at the point the existing coordinator saves the approved credential.
@MainActor private func finishPairing(_ approved: PairApprovedResult,
                                      mac: LanDiscoveryIOS.DiscoveredMac, requestDevice: String = "",
                                      generation: UUID, request: UUID, expiry: ContinuousClock.Instant? = nil,
                                      relay: RemoteRelayCoordinator) async throws
    -> (RelayHostProfile, RelayHandshake) {
    try Task.checkCancellation()
    guard relay.switchID == generation, relay.hostRequestID == request,
          !relay.isSubmitting, !relay.switching else {
        throw WorkspaceIssue("连接目标已改变，请重新配对。")
    }
    let identities = Set([mac.deviceId, requestDevice, approved.deviceId].filter { !$0.isEmpty })
    guard identities.count <= 1, approved.certSha256 == mac.certSha256 else {
        throw WorkspaceIssue("设备身份或指纹不一致，请重新核对电脑。")
    }
    let handshake = try await relay.savePairedHost(
        label: approved.hostName.isEmpty ? mac.hostName : approved.hostName,
        baseURL: mac.httpsURLString, token: approved.pairingToken,
        certSha256: approved.certSha256, deviceId: identities.first ?? "",
        fallbackURLString: approved.tailscaleURL,
        tunnelURLString: approved.cloudTunnelURL.isEmpty ? nil : approved.cloudTunnelURL,
        request: request, expiry: expiry
    )
    try Task.checkCancellation()
    guard request == relay.hostRequestID, let saved = relay.activeHost, relay.handshake != nil,
          saved.normalizedPin == mac.certSha256,
          handshake.deviceId.isEmpty || identities.isEmpty || identities.contains(handshake.deviceId) else {
        throw WorkspaceIssue("未确认配对电脑的身份，请重新核对。")
    }
    return (saved, handshake)
}

private struct InteractivePairSheet: View {
    let mac: LanDiscoveryIOS.DiscoveredMac
    @ObservedObject var relay: RemoteRelayCoordinator
    let onPaired: (RelayHostProfile, RelayHandshake) -> Void
    let onSwitchToManualCode: () -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var verifyCode: String = "••• •••"
    @State private var statusText: String = "正在向 Mac 发送一键配对请求…"
    @State private var isError = false
    @State private var canRetry = false
    @State private var activeRequestID: String = ""
    @State private var activeClaimSecret: String = ""
    @State private var pollTask: Task<Void, Never>?

    var body: some View {
        NavigationStack {
            VStack(spacing: 18) {
                VStack(alignment: .leading, spacing: 4) {
                    if !mac.deviceId.isEmpty { Text("设备 ID \(mac.deviceId)").font(.caption.monospaced()) }
                    Text("局域网地址：\(mac.httpsURLString)")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    Text("证书指纹：\(mac.shortPin)")
                        .font(.caption.monospaced())
                        .foregroundStyle(.teal)
                }
                .frame(maxWidth: .infinity, alignment: .leading)

                VStack(spacing: 6) {
                    Text("6 位安全核对码")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.secondary)
                    Text(verifyCode)
                        .font(.system(size: 36, weight: .bold, design: .rounded).monospacedDigit())
                        .foregroundStyle(.teal)
                }
                .frame(maxWidth: .infinity)
                .padding(.vertical, 20)
                .background(Color.teal.opacity(0.1), in: RoundedRectangle(cornerRadius: 16))

                Text(statusText)
                    .font(.subheadline)
                    .foregroundStyle(isError ? Color.red : Color.primary)
                    .multilineTextAlignment(.center)

                if canRetry {
                    Button("重新发送配对请求") {
                        startPairingFlow()
                    }
                    .buttonStyle(.borderedProminent)
                    .tint(.teal)
                }

                Button("改用 6 位码手动配对（备选）") {
                    cancelAndSwitchManual()
                }
                .font(.footnote)
                .foregroundStyle(.secondary)

                Spacer()
            }
            .padding(20)
            .navigationTitle("一键配对 · \(mac.hostName)")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("取消") {
                        cancelPending()
                        dismiss()
                    }
                }
            }
            .onAppear { startPairingFlow() }
            .onDisappear { cancelPending() }
        }
    }

    private func startPairingFlow() {
        cancelPending()
        verifyCode = "••• •••"
        statusText = "正在向 \(mac.hostName) 发送一键配对请求…"
        isError = false
        canRetry = false
        let clientName = UIDevice.current.name.isEmpty ? "iPhone" : UIDevice.current.name

        let generation = relay.switchID
        let request = relay.beginHostRequest()
        pollTask = Task {
            do {
                let req = try await RelayHTTPClient.requestInteractivePairing(
                    lanURL: mac.httpsURLString,
                    expectedCertSha256: mac.certSha256,
                    clientName: clientName
                )
                guard !Task.isCancelled else {
                    await RelayHTTPClient.cancelInteractivePairing(
                        lanURL: mac.httpsURLString,
                        expectedCertSha256: mac.certSha256,
                        requestID: req.requestId,
                        claimSecret: req.claimSecret
                    )
                    return
                }
                activeRequestID = req.requestId
                activeClaimSecret = req.claimSecret
                guard generation == relay.switchID, request == relay.hostRequestID,
                      req.deviceId.isEmpty || mac.deviceId.isEmpty || req.deviceId == mac.deviceId else {
                    throw WorkspaceIssue("配对设备或当前账号已变化，请重新核对。")
                }
                let expiry = ContinuousClock.now.advanced(by: .seconds(max(0, req.expiresInSeconds)))
                verifyCode = req.formattedVerifyCode
                statusText = "Mac 桌面已弹出授权窗，请核对上方 6 位码并点击「允许连接」（剩余 \(req.expiresInSeconds) 秒）"

                while !Task.isCancelled {
                    try await Task.sleep(for: .milliseconds(1100))
                    try Task.checkCancellation()
                    guard ContinuousClock.now < expiry else { throw WorkspaceIssue("核对码已过期，请重新发送请求。") }
                    let poll = try await RelayHTTPClient.pollInteractivePairing(
                        lanURL: mac.httpsURLString,
                        expectedCertSha256: mac.certSha256,
                        requestID: req.requestId,
                        claimSecret: req.claimSecret
                    )
                    try Task.checkCancellation()
                    guard generation == relay.switchID, request == relay.hostRequestID,
                          activeRequestID == req.requestId,
                          ContinuousClock.now < expiry else {
                        throw WorkspaceIssue("配对请求已过期或目标已变化，请重新发送请求。")
                    }
                    if poll.status == "pending" {
                        if poll.remainingSeconds > 0 {
                            statusText = "Mac 桌面已弹出授权窗，请核对上方 6 位码并点击「允许连接」（剩余 \(poll.remainingSeconds) 秒）"
                        }
                        continue
                    }
                    activeRequestID = ""
                    activeClaimSecret = ""
                    if poll.status == "approved", let approved = poll.approved {
                        statusText = "已获 Mac 授权，正在建立加密连接…"
                        let (saved, handshake) = try await finishPairing(approved, mac: mac,
                            requestDevice: req.deviceId, generation: generation, request: request,
                            expiry: expiry, relay: relay)
                        onPaired(saved, handshake)
                        dismiss()
                        return
                    }
                    isError = true
                    canRetry = true
                    verifyCode = "••• •••"
                    statusText = poll.status == "expired" ? "核对码已过期，请重新发送请求。" : "电脑未批准本次配对请求。"
                    return
                }
            } catch let relayErr as RelayError {
                guard !Task.isCancelled else { return }
                if relayErr.statusCode == 501 || relayErr.code == "INTERACTIVE_PAIR_UNAVAILABLE" {
                    cancelAndSwitchManual()
                    return
                }
                cancelPending()
                isError = true
                canRetry = true
                statusText = "未完成配对，请核对电脑和连接后重试。"
            } catch {
                guard !Task.isCancelled else { return }
                isError = true
                canRetry = true
                cancelPending()
                statusText = (error as? WorkspaceIssue)?.message ?? "连接中断，请重试。"
            }
        }
    }

    private func cancelPending() {
        verifyCode = "••• •••"
        pollTask?.cancel()
        pollTask = nil
        let rid = activeRequestID
        let secret = activeClaimSecret
        activeRequestID = ""
        activeClaimSecret = ""
        if !rid.isEmpty && !secret.isEmpty {
            let url = mac.httpsURLString
            let pin = mac.certSha256
            Task.detached {
                await RelayHTTPClient.cancelInteractivePairing(lanURL: url, expectedCertSha256: pin, requestID: rid, claimSecret: secret)
            }
        }
    }

    private func cancelAndSwitchManual() {
        cancelPending()
        onSwitchToManualCode()
    }
}

private struct SixDigitPairSheet: View {
    let mac: LanDiscoveryIOS.DiscoveredMac
    @ObservedObject var relay: RemoteRelayCoordinator
    let onPaired: (RelayHostProfile, RelayHandshake) -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var code: String = ""
    @State private var claimTask: Task<Void, Never>?
    @State private var errorText: String = ""
    private var submitting: Bool { claimTask != nil }

    var body: some View {
        NavigationStack {
            Form {
                Section("目标 Mac") {
                    Text(mac.hostName).font(.subheadline.weight(.semibold))
                    Text(mac.httpsURLString).font(.caption).foregroundStyle(.secondary)
                    Text("🔒 SHA-256: \(mac.shortPin)").font(.caption.monospaced()).foregroundStyle(.teal)
                }
                Section("在 Mac 终端运行 mobile-relay pair 后输入 6 位码") {
                    SecureField("6 位数字配对码", text: $code)
                        .textContentType(.oneTimeCode)
                        .disabled(submitting)
                        .keyboardType(.numberPad)
                        .font(.title2.monospacedDigit())
                    Button {
                        guard !submitting else { return }
                        let generation = relay.switchID
                        let request = relay.beginHostRequest()
                        claimTask = Task { await claim(generation: generation, request: request) }
                    } label: {
                        HStack {
                            Text(submitting ? "正在校验…" : "立即配对并连接")
                            if submitting { Spacer(); ProgressView() }
                        }
                    }
                    .disabled(submitting || code.filter(\.isNumber).count != 6)
                }
                if !errorText.isEmpty {
                    Section {
                        Text(errorText).font(.footnote).foregroundStyle(.red)
                    }
                }
            }
            .navigationTitle("6 位码配对")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("取消") { claimTask?.cancel(); dismiss() }
                }
            }
            .onDisappear { claimTask?.cancel(); claimTask = nil; code = "" }
        }
    }

    private func claim(generation: UUID, request: UUID) async {
        guard !Task.isCancelled else { return }
        errorText = ""
        defer { claimTask = nil }
        let clientName = UIDevice.current.name.isEmpty ? "iPhone" : UIDevice.current.name
        do {
            let approved = try await RelayHTTPClient.claimPairing(
                lanURL: mac.httpsURLString,
                expectedCertSha256: mac.certSha256,
                code: code,
                clientName: clientName
            )
            let (saved, handshake) = try await finishPairing(approved, mac: mac,
                generation: generation, request: request, relay: relay)
            onPaired(saved, handshake)
            dismiss()
        } catch {
            guard !Task.isCancelled else { return }
            code = ""
            errorText = (error as? WorkspaceIssue)?.message ?? "未完成配对，请检查核对码、电脑和网络后重试。"
        }
    }
}
