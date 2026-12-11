import SwiftUI
import AIPetCore

/// Remote Codex / Antigravity task console with Dynamic Island sync and foreground continuous voice input.
struct RemoteAgentView: View {
    @ObservedObject var relay: RemoteRelayCoordinator
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var scenePhase
    @StateObject private var voice = RemoteVoiceController()

    @State private var showHostSettings = false
    @State private var showVoiceDeck = false
    @State private var lastSpokenMessageID = ""

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                ScrollView {
                    VStack(alignment: .leading, spacing: 14) {
                        islandSyncCard
                        roleStrip
                        routingStrip
                        if !relay.statusMessage.isEmpty {
                            Text(relay.statusMessage)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                        if let pending = relay.snapshot?.pending.first {
                            approvalCard(pending)
                        }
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
            .navigationTitle("\(FeiyuRole.displayName(relay.roleID)) · 远程控制台")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button("配置电脑") { showHostSettings = true }
                        .accessibilityIdentifier("open-remote-host-settings")
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("完成") { dismiss() }
                }
            }
            .sheet(isPresented: $showHostSettings) {
                RemoteHostSettingsSheet(relay: relay)
            }
            .onAppear {
                voice.canDispatchNow = { [weak relay] in relay?.canDispatchNow ?? false }
                voice.onListeningStateChanged = { [weak relay] listening in
                    relay?.setVoiceListening(listening)
                }
                voice.onDispatchDraft = { [weak relay] text in
                    Task { await relay?.sendTask(text, inputMode: "voice") }
                }
                if relay.activeHost != nil && relay.handshake == nil {
                    Task { await relay.refreshHandshake() }
                }
            }
            .onDisappear {
                voice.stopByUser()
            }
            .onChange(of: scenePhase) { _, next in
                voice.handleSceneActive(next == .active)
            }
            .onChange(of: relay.snapshot?.cursor) { _, _ in
                maybeSpeakCompletedReply()
            }
        }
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
                        relay.selectRole(role.id)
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
                            relay.selectHost(host.id)
                        } label: {
                            Label(host.label, systemImage: host.id == relay.activeHost?.id ? "checkmark" : "desktopcomputer")
                        }
                    }
                    Divider()
                    Button("新增或编辑远程电脑…") { showHostSettings = true }
                } label: {
                    chipLabel(relay.activeHost?.label ?? "配置电脑", icon: "desktopcomputer", tint: .primary)
                }

                Menu {
                    if let hs = relay.handshake, hs.daemonOnline {
                        ForEach(hs.backends.values.sorted(by: { $0.id < $1.id })) { info in
                            Button {
                                relay.selectBackend(info.id)
                            } label: {
                                let suffix = info.isReady ? "可用" : "未安装"
                                Text("\(FeiyuRole.backendDisplayName(info.id)) · \(suffix)")
                            }
                            .disabled(!info.isReady)
                        }
                    } else {
                        Text("电脑端 keepwork-mcp 未在线")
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
                                relay.selectWorkspace(ws.id)
                            } label: {
                                Text(ws.name + (ws.exists ? "" : "（目录缺失）"))
                            }
                            .disabled(!ws.exists)
                        }
                    } else {
                        Text("未配置白名单工作区")
                    }
                } label: {
                    chipLabel(relay.currentWorkspaceName.isEmpty ? "选工作区" : relay.currentWorkspaceName,
                              icon: "folder", tint: .primary)
                }

                Button {
                    Task { await relay.refreshHandshake() }
                } label: {
                    chipLabel("刷新", icon: "arrow.clockwise", tint: .secondary)
                }
                .buttonStyle(.plain)

                Button {
                    relay.resetActiveSession()
                } label: {
                    chipLabel("新会话", icon: "plus.bubble", tint: .secondary)
                }
                .buttonStyle(.plain)
            }
        }
    }

    private func chipLabel(_ title: String, icon: String, tint: Color) -> some View {
        Label(title, systemImage: icon)
            .font(.caption.weight(.medium))
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
            .background(.white, in: Capsule())
            .foregroundStyle(tint)
    }

    private func approvalCard(_ pending: RelayPendingApproval) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Label(pending.title, systemImage: "exclamationmark.triangle.fill")
                .font(.subheadline.weight(.bold))
                .foregroundStyle(.orange)
            Text(pending.detail)
                .font(.caption.monospaced())
                .lineLimit(5)
                .foregroundStyle(.primary)
            if pending.hasQuestions {
                Text("该操作需要补充文本问答，请在电脑端或主聊天窗口处理。")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            } else {
                HStack(spacing: 8) {
                    if pending.decisions.isEmpty || pending.decisions.contains("accept") {
                        Button("允许") {
                            Task { await relay.respondApproval(pendingID: pending.id, decision: "accept") }
                        }
                        .buttonStyle(.borderedProminent)
                        .tint(.teal)
                    }
                    if pending.decisions.isEmpty || pending.decisions.contains("decline") {
                        Button("拒绝") {
                            Task { await relay.respondApproval(pendingID: pending.id, decision: "decline") }
                        }
                        .buttonStyle(.bordered)
                        .tint(.red)
                    }
                    if pending.decisions.contains("cancel") {
                        Button("取消") {
                            Task { await relay.respondApproval(pendingID: pending.id, decision: "cancel") }
                        }
                        .buttonStyle(.bordered)
                    }
                }
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color(red: 1.0, green: 0.96, blue: 0.89), in: RoundedRectangle(cornerRadius: 16))
        .overlay(RoundedRectangle(cornerRadius: 16).stroke(Color.orange.opacity(0.6), lineWidth: 1))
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
                            Text(msg.text)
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
                    Task { await voice.toggleListening() }
                }
                .buttonStyle(.borderedProminent)
                .tint(voice.isListening ? .red : .cyan)
                .controlSize(.small)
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
        HStack(alignment: .bottom, spacing: 8) {
            Button {
                withAnimation { showVoiceDeck.toggle() }
                if !showVoiceDeck && voice.isListening {
                    voice.stopByUser()
                }
            } label: {
                Image(systemName: voice.isListening ? "waveform.circle.fill" : "mic.circle.fill")
                    .font(.title2)
                    .foregroundStyle(voice.isListening ? .cyan : (showVoiceDeck ? .teal : .secondary))
            }
            .accessibilityLabel("连续语音输入")

            TextField("给\(FeiyuRole.displayName(relay.roleID))派任务…",
                      text: Binding(
                        get: { voice.draft },
                        set: { voice.setDraftFromEditor($0) }
                      ),
                      axis: .vertical)
                .lineLimit(1...4)
                .textFieldStyle(.roundedBorder)
                .accessibilityIdentifier("remote-task-input")

            if relay.snapshot?.isActive == true {
                Button("中断") {
                    Task { await relay.interruptActiveSession() }
                }
                .buttonStyle(.bordered)
                .tint(.red)
            } else {
                Button(relay.isSubmitting ? "发送中" : "发送") {
                    let payload = voice.draft.trimmingCharacters(in: .whitespacesAndNewlines)
                    guard !payload.isEmpty else { return }
                    let mode = showVoiceDeck ? "voice" : "text"
                    if voice.isListening { voice.stopByUser("任务已派发") }
                    voice.clearDraft()
                    Task { await relay.sendTask(payload, inputMode: mode) }
                }
                .buttonStyle(.borderedProminent)
                .tint(.teal)
                .disabled(relay.isSubmitting || voice.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                .accessibilityIdentifier("remote-task-send")
            }
        }
    }

    private func maybeSpeakCompletedReply() {
        guard voice.speakReplyEnabled,
              let snap = relay.snapshot,
              snap.status == "completed",
              let latest = snap.messages.last(where: { $0.role == "assistant" && !$0.text.isEmpty }),
              latest.id != lastSpokenMessageID else { return }
        lastSpokenMessageID = latest.id
        voice.speakReplyIfEnabled(latest.text)
    }
}

private struct RemoteHostSettingsSheet: View {
    @ObservedObject var relay: RemoteRelayCoordinator
    @Environment(\.dismiss) private var dismiss

    @State private var editingID: String?
    @State private var label: String = ""
    @State private var url: String = ""
    @State private var token: String = ""
    @State private var testing = false
    @State private var resultText: String = ""
    @State private var resultIsError = false

    var body: some View {
        NavigationStack {
            Form {
                if !relay.hosts.isEmpty {
                    Section("已保存的电脑") {
                        ForEach(relay.hosts) { host in
                            HStack {
                                Button {
                                    editingID = host.id
                                    label = host.label
                                    url = host.baseURLString
                                    token = relay.store.token(for: host.id)
                                    relay.selectHost(host.id)
                                } label: {
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text((host.id == relay.activeHost?.id ? "✓ " : "") + host.label)
                                            .font(.subheadline.weight(.medium))
                                        Text(host.baseURLString)
                                            .font(.caption2)
                                            .foregroundStyle(.secondary)
                                    }
                                }
                                .buttonStyle(.plain)
                                Spacer()
                                Button(role: .destructive) {
                                    relay.removeHost(id: host.id)
                                    if editingID == host.id {
                                        editingID = nil; label = ""; url = ""; token = ""
                                    }
                                } label: {
                                    Image(systemName: "trash")
                                }
                            }
                        }
                        Button("+ 新增另一台电脑") {
                            editingID = nil; label = ""; url = ""; token = ""; resultText = ""
                        }
                    }
                }

                Section("Tailscale HTTPS 中继配置") {
                    TextField("主机名称（例如 MacBook Air）", text: $label)
                    TextField("https://marks-macbook-air-1.tail117efd.ts.net:8443", text: $url)
                        .keyboardType(.URL)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                    SecureField("配对 Token（仅保存在 iOS Keychain）", text: $token)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                    Button {
                        Task { await testAndSave() }
                    } label: {
                        HStack {
                            Text(testing ? "正在测试连接…" : "测试连接并保存")
                            if testing { Spacer(); ProgressView() }
                        }
                    }
                    .disabled(testing)
                }

                if !resultText.isEmpty {
                    Section("连通性结果") {
                        Text(resultText)
                            .font(.footnote)
                            .foregroundStyle(resultIsError ? .red : .teal)
                    }
                }
            }
            .navigationTitle("远程电脑配对")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("完成") { dismiss() }
                }
            }
            .onAppear {
                if let active = relay.activeHost {
                    editingID = active.id
                    label = active.label
                    url = active.baseURLString
                    token = relay.store.token(for: active.id)
                }
            }
        }
    }

    private func testAndSave() async {
        testing = true
        defer { testing = false }
        do {
            let hs = try await relay.saveHost(existingID: editingID, label: label, baseURL: url, token: token)
            editingID = relay.activeHost?.id
            let backends = hs.availableBackendIDs.map(FeiyuRole.backendDisplayName).joined(separator: "、")
            let workspaces = hs.workspaces.map(\.name).joined(separator: "、")
            resultIsError = false
            resultText = """
            连接成功 · 主机：\(hs.hostName)
            keepwork-mcp：\(hs.daemonOnline ? "在线 (\(hs.daemonEngine) \(hs.daemonVersion))" : "未运行")
            可用引擎：\(backends.isEmpty ? "无" : backends)
            白名单工作区：\(workspaces.isEmpty ? "未配置" : workspaces)
            灵动岛跨设备摘要流：\(hs.capabilities.liveSummary ? "支持" : "旧版中继（仅本机同步）")
            """
        } catch {
            resultIsError = true
            resultText = "连接失败：\(error.localizedDescription)"
        }
    }
}
