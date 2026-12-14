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
    @State private var questionAnswers: [String: String] = [:]

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                ScrollView {
                    VStack(alignment: .leading, spacing: 14) {
                        islandSyncCard
                        roleStrip
                        routingStrip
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
                        if let pendingList = relay.snapshot?.pending, !pendingList.isEmpty {
                            ForEach(pendingList) { pending in
                                approvalCard(pending)
                            }
                        }
                        if relay.handshake?.capabilities.macControl == true
                            || !relay.macPendingApprovals.isEmpty
                            || relay.latestMacScreenshotData != nil {
                            macControlSection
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
                VStack(alignment: .leading, spacing: 10) {
                    ForEach(pending.questions) { q in
                        let key = "\(pending.id)::\(q.id)"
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
                                let key = "\(pending.id)::\(q.id)"
                                let ans = (questionAnswers[key] ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                                if !ans.isEmpty { payload[q.id] = ans }
                            }
                            guard !payload.isEmpty else { return }
                            Task { await relay.respondApprovalAnswers(pendingID: pending.id, answers: payload) }
                        }
                        .buttonStyle(.borderedProminent)
                        .tint(.teal)

                        Button("取消") {
                            Task { await relay.respondApproval(pendingID: pending.id, decision: "cancel") }
                        }
                        .buttonStyle(.bordered)
                    }
                }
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

    private var macControlSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Label("Mac 远程操控", systemImage: "macwindow")
                    .font(.subheadline.weight(.bold))
                Spacer()
                Button {
                    Task { await relay.captureMacScreenshot() }
                } label: {
                    Label("截屏", systemImage: "camera.viewfinder")
                        .font(.caption.weight(.semibold))
                }
                .buttonStyle(.bordered)
                .controlSize(.small)

                if relay.macControlPaused {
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

            if let shotData = relay.latestMacScreenshotData, let uiImage = UIImage(data: shotData) {
                VStack(alignment: .trailing, spacing: 4) {
                    Image(uiImage: uiImage)
                        .resizable()
                        .scaledToFit()
                        .frame(maxHeight: 200)
                        .clipShape(RoundedRectangle(cornerRadius: 12))
                    Button("收起预览") {
                        relay.latestMacScreenshotData = nil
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
                            .lineLimit(3)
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
                            Task { await relay.respondMacApproval(approvalID: apr.id, decision: "accept") }
                        }
                        .buttonStyle(.borderedProminent)
                        .tint(.teal)
                        .controlSize(.small)

                        Button("拒绝") {
                            Task { await relay.respondMacApproval(approvalID: apr.id, decision: "decline") }
                        }
                        .buttonStyle(.bordered)
                        .tint(.red)
                        .controlSize(.small)
                    }
                }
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
              RelayRouteResolver.isSpeakableCompletionStatus(snap.status),
              let latest = snap.messages.last(where: { $0.role == "assistant" && !$0.text.isEmpty }),
              latest.id != lastSpokenMessageID else { return }
        lastSpokenMessageID = latest.id
        voice.speakReplyIfEnabled(latest.text)
    }
}

private struct RemoteHostSettingsSheet: View {
    @ObservedObject var relay: RemoteRelayCoordinator
    @Environment(\.dismiss) private var dismiss

    @StateObject private var discovery = LanDiscoveryIOS()
    @State private var editingID: String?
    @State private var label: String = ""
    @State private var url: String = ""
    @State private var token: String = ""
    @State private var activePinBadge: String = ""
    @State private var testing = false
    @State private var resultText: String = ""
    @State private var resultIsError = false
    @State private var pairingMac: LanDiscoveryIOS.DiscoveredMac?
    @State private var manualPairMac: LanDiscoveryIOS.DiscoveredMac?

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    VStack(alignment: .leading, spacing: 6) {
                        Text("无需 Tailscale、无需开 Mac 终端：点选附近 Mac，在 Mac 桌面弹窗点一下「允许连接」即可自动直连（SHA-256 证书固定加密）。")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        HStack(spacing: 6) {
                            Image(systemName: discovery.hosts.isEmpty ? "wifi" : "wifi.circle.fill")
                                .foregroundStyle(.teal)
                            Text(discovery.statusMessage)
                                .font(.caption.weight(.medium))
                                .foregroundStyle(discovery.hosts.isEmpty ? Color.secondary : Color.teal)
                        }
                    }
                    .padding(.vertical, 2)

                    ForEach(discovery.hosts) { mac in
                        let existing = relay.store.findByDeviceId(mac.deviceId)
                        let alreadyPaired = existing != nil && existing?.normalizedPin == mac.certSha256
                        Button {
                            if alreadyPaired {
                                let updated = relay.refreshPairedLanURLIfMatched(mac) ?? existing!
                                populate(from: updated)
                                relay.selectHost(updated.id)
                                Task { await testHost(updated) }
                            } else {
                                pairingMac = mac
                            }
                        } label: {
                            HStack(spacing: 10) {
                                Image(systemName: alreadyPaired ? "checkmark.seal.fill" : "macbook")
                                    .foregroundStyle(.teal)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(mac.hostName)
                                        .font(.subheadline.weight(.semibold))
                                        .foregroundStyle(.primary)
                                    Text("\(mac.ip):\(mac.port) · \(alreadyPaired ? "已配对（点此 Wi-Fi 直连）" : "点此一键请求配对")")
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
                    Text("同一 Wi-Fi 附近 Mac（免 Tailscale 自动发现）")
                }

                if !relay.hosts.isEmpty {
                    Section("已保存的电脑") {
                        ForEach(relay.hosts) { host in
                            HStack {
                                Button {
                                    populate(from: host)
                                    relay.selectHost(host.id)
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
                                    relay.removeHost(id: host.id)
                                    if editingID == host.id {
                                        clearForm()
                                    }
                                } label: {
                                    Image(systemName: "trash")
                                }
                            }
                        }
                        Button("+ 新增另一台电脑") {
                            clearForm()
                            resultText = ""
                        }
                    }
                }

                Section("手动配置 / Tailscale 远程地址（可选）") {
                    TextField("主机名称（例如 MacBook Air）", text: $label)
                    TextField("https://marks-macbook-air-1.tail117efd.ts.net:8443", text: $url)
                        .keyboardType(.URL)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                    if !activePinBadge.isEmpty {
                        Label("已启用 Wi-Fi 证书固定（SHA-256: \(activePinBadge)）", systemImage: "lock.shield.fill")
                            .font(.caption2)
                            .foregroundStyle(.teal)
                    }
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
            .navigationTitle("远程电脑（Wi-Fi / Tailscale）")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("完成") { dismiss() }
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
            .sheet(item: $pairingMac) { mac in
                InteractivePairSheet(
                    mac: mac,
                    relay: relay,
                    onPaired: { saved, hs in
                        populate(from: saved)
                        applySuccessResult(host: saved, hs: hs)
                    },
                    onSwitchToManualCode: {
                        pairingMac = nil
                        DispatchQueue.main.asyncAfter(deadline: .now() + 0.25) {
                            manualPairMac = mac
                        }
                    }
                )
            }
            .sheet(item: $manualPairMac) { mac in
                SixDigitPairSheet(mac: mac, relay: relay) { saved, hs in
                    populate(from: saved)
                    applySuccessResult(host: saved, hs: hs)
                }
            }
        }
    }

    private func populate(from host: RelayHostProfile) {
        editingID = host.id
        label = host.label
        url = host.baseURLString
        token = relay.store.token(for: host.id)
        activePinBadge = host.shortPin
    }

    private func clearForm() {
        editingID = nil
        label = ""
        url = ""
        token = ""
        activePinBadge = ""
    }

    private func applySuccessResult(host: RelayHostProfile, hs: RelayHandshake) {
        let backends = hs.availableBackendIDs.map(FeiyuRole.backendDisplayName).joined(separator: "、")
        let workspaces = hs.workspaces.map(\.name).joined(separator: "、")
        resultIsError = false
        resultText = """
        连接成功 · 主机：\(hs.hostName)\(host.isPinnedLan ? "（Wi-Fi 直连 · 证书固定）" : "（HTTPS）")
        本地 MCP 服务：\(hs.daemonOnline ? "在线 (\(hs.daemonEngine) \(hs.daemonVersion))" : "未运行")
        可用引擎：\(backends.isEmpty ? "无" : backends)
        白名单工作区：\(workspaces.isEmpty ? "未配置" : workspaces)
        灵动岛跨设备摘要流：\(hs.capabilities.liveSummary ? "支持" : "旧版中继（仅本机同步）")
        Mac 原生应用与屏幕控制：\(hs.capabilities.macControl ? "支持（分层审批）" : "未开启")
        云端 E2EE 离网隧道：\(hs.capabilities.cloudTunnel ? "已连通" : (hs.cloudTunnelUrl.isEmpty ? "未配置" : "待机中"))
        """
    }

    private func testHost(_ host: RelayHostProfile) async {
        testing = true
        defer { testing = false }
        let savedToken = relay.store.token(for: host.id)
        do {
            let hs = try await RelayHTTPClient.handshake(host: host, token: savedToken)
            await relay.refreshHandshake()
            applySuccessResult(host: host, hs: hs)
        } catch {
            resultIsError = true
            resultText = "连接失败：\(error.localizedDescription)"
        }
    }

    private func testAndSave() async {
        testing = true
        defer { testing = false }
        do {
            let hs = try await relay.saveHost(existingID: editingID, label: label, baseURL: url, token: token)
            if let active = relay.activeHost {
                populate(from: active)
                applySuccessResult(host: active, hs: hs)
            }
        } catch {
            resultIsError = true
            resultText = "连接失败：\(error.localizedDescription)"
        }
    }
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
                verifyCode = req.formattedVerifyCode
                statusText = "Mac 桌面已弹出授权窗，请核对上方 6 位码并点击「允许连接」（剩余 \(req.expiresInSeconds) 秒）"

                while !Task.isCancelled {
                    try await Task.sleep(for: .milliseconds(1100))
                    guard !Task.isCancelled else { return }
                    let poll = try await RelayHTTPClient.pollInteractivePairing(
                        lanURL: mac.httpsURLString,
                        expectedCertSha256: mac.certSha256,
                        requestID: req.requestId,
                        claimSecret: req.claimSecret
                    )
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
                        let hostLabel = approved.hostName.isEmpty ? mac.hostName : approved.hostName
                        let devID = approved.deviceId.isEmpty ? mac.deviceId : approved.deviceId
                        let hs = try await relay.savePairedHost(
                            label: hostLabel,
                            baseURL: mac.httpsURLString,
                            token: approved.pairingToken,
                            certSha256: approved.certSha256,
                            deviceId: devID,
                            fallbackURLString: approved.tailscaleURL,
                            tunnelURLString: approved.cloudTunnelURL.isEmpty ? nil : approved.cloudTunnelURL
                        )
                        if let saved = relay.activeHost {
                            onPaired(saved, hs)
                        }
                        dismiss()
                        return
                    }
                    isError = true
                    canRetry = true
                    statusText = poll.error.isEmpty ? "Mac 端未通过本次配对请求" : poll.error
                    return
                }
            } catch let relayErr as RelayError {
                guard !Task.isCancelled else { return }
                if relayErr.statusCode == 501 || relayErr.code == "INTERACTIVE_PAIR_UNAVAILABLE" {
                    onSwitchToManualCode()
                    return
                }
                isError = true
                canRetry = true
                statusText = "配对失败：\(relayErr.message)"
            } catch {
                guard !Task.isCancelled else { return }
                isError = true
                canRetry = true
                statusText = "连接中断：\(error.localizedDescription)"
            }
        }
    }

    private func cancelPending() {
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
    @State private var submitting = false
    @State private var errorText: String = ""

    var body: some View {
        NavigationStack {
            Form {
                Section("目标 Mac") {
                    Text(mac.hostName).font(.subheadline.weight(.semibold))
                    Text(mac.httpsURLString).font(.caption).foregroundStyle(.secondary)
                    Text("🔒 SHA-256: \(mac.shortPin)").font(.caption.monospaced()).foregroundStyle(.teal)
                }
                Section("在 Mac 终端运行 mobile-relay pair 后输入 6 位码") {
                    TextField("6 位数字配对码", text: $code)
                        .keyboardType(.numberPad)
                        .font(.title2.monospacedDigit())
                    Button {
                        Task { await claim() }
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
                    Button("取消") { dismiss() }
                }
            }
        }
    }

    private func claim() async {
        submitting = true
        errorText = ""
        defer { submitting = false }
        let clientName = UIDevice.current.name.isEmpty ? "iPhone" : UIDevice.current.name
        do {
            let approved = try await RelayHTTPClient.claimPairing(
                lanURL: mac.httpsURLString,
                expectedCertSha256: mac.certSha256,
                code: code,
                clientName: clientName
            )
            let hostLabel = approved.hostName.isEmpty ? mac.hostName : approved.hostName
            let devID = approved.deviceId.isEmpty ? mac.deviceId : approved.deviceId
            let hs = try await relay.savePairedHost(
                label: hostLabel,
                baseURL: mac.httpsURLString,
                token: approved.pairingToken,
                certSha256: approved.certSha256,
                deviceId: devID,
                fallbackURLString: approved.tailscaleURL,
                tunnelURLString: approved.cloudTunnelURL.isEmpty ? nil : approved.cloudTunnelURL
            )
            if let saved = relay.activeHost {
                onPaired(saved, hs)
            }
            dismiss()
        } catch {
            errorText = "配对失败：\(error.localizedDescription)"
        }
    }
}
