import SwiftUI
import WebKit
import CryptoKit
import AIPetCore

actor ExtensionRPC {
    static let shared = ExtensionRPC()
    private let root = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
        .appendingPathComponent("KeepWork", isDirectory: true)

    func exchange(_ input: String) throws -> String {
        guard input.utf8.count <= 2_000_000, !input.utf8.contains(0) else { throw WorkspaceIssue("请求过大或无效。") }
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        guard let reply = kw_extension_rpc(root.path, input) else { throw WorkspaceIssue("Rust 工作区不可用。") }
        defer { kw_extension_free(reply) }
        return String(cString: reply)
    }

    func call(_ name: String, _ arguments: [String: any Sendable] = [:]) throws -> String {
        let request: [String: Any] = ["jsonrpc":"2.0", "id":1, "method":"tools/call",
                                      "params":["name":name, "arguments":arguments]]
        let body = String(decoding: try JSONSerialization.data(withJSONObject: request), as: UTF8.self)
        let bytes = Data(try exchange(body).utf8)
        guard let response = try JSONSerialization.jsonObject(with: bytes) as? [String: Any] else {
            throw WorkspaceIssue("Rust 没有返回有效结果。")
        }
        if let error = response["error"] as? [String: Any] { throw WorkspaceIssue(error["message"] as? String ?? "请求失败。") }
        guard let result = response["result"] as? [String: Any], let items = result["content"] as? [[String: Any]],
              let text = items.first?["text"] as? String else { throw WorkspaceIssue("未收到工作区工具结果。") }
        if result["isError"] as? Bool == true { throw WorkspaceIssue(text) }
        return text
    }

    func save(name: String, content: String, original: String?) throws {
        var request: [String: any Sendable] = ["path": name, "content": content]
        if let original {
            guard try call("read_file", ["path":name]).utf8.elementsEqual(original.utf8) else {
                throw WorkspaceIssue("文件已在其他地方更改。请复制当前文字，再重新打开文件。")
            }
            // Another local client can write between our read and the save.
            request["expectedSha256"] = SHA256.hash(data: Data(original.utf8))
                .map { String(format: "%02x", $0) }.joined()
        } else {
            // read_file also fails for binary and oversized files. Check the parent
            // without yielding this actor between the listing and the write.
            let path = name as NSString
            let leaf = path.lastPathComponent
            let entries = try files(in: path.deletingLastPathComponent)
            if entries.contains(where: { entry in
                let base = entry.hasSuffix("/") ? String(entry.dropLast()) : entry
                return base.caseInsensitiveCompare(leaf) == .orderedSame
            }) {
                throw WorkspaceIssue("文件名已存在。")
            }
            request["createOnly"] = true
        }
        do {
            _ = try call("write_file", request)
        } catch {
            throw WorkspaceIssue("保存失败，文件可能已更改。编辑内容已保留，请核对原文件或另存。")
        }
    }

    func files(in folder: String = "") throws -> [String] {
        try JSONDecoder().decode([String].self, from: Data(call("workspace_list", folder.isEmpty ? [:] : ["path":folder]).utf8))
    }
}

struct WorkspaceIssue: LocalizedError {
    let message: String
    init(_ message: String) { self.message = message }
    var errorDescription: String? { message }
}

struct KeepWorkExtensionHome: View {
    @AppStorage("kw.v5.enabled") private var useV5 = false
    @State private var tab = 2
    @State private var legacyLogin = false
    @State private var openChat = false
    @State private var openStage = false
    @State private var petLink: URL?
    @Environment(\.scenePhase) private var scenePhase
    @StateObject private var standby = PetStandby()
    @StateObject private var relay = RemoteRelayCoordinator()

    var body: some View {
        Group {
            if useV5 {
                V5Home(relay: relay, standby: standby, link: $petLink, chatRequested: $openChat,
                       stageRequested: $openStage, enabled: $useV5)
            } else { legacy }
        }
        .background(StandbyWindowProbe(monitor: standby))
        .overlay(alignment: .top) {
            if !useV5 && !relay.toastMessage.isEmpty {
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
            }
        }
        .onAppear {
            standby.openChat = { if useV5 { openChat = true } else { tab = 1 } }
            standby.openStage = { if useV5 { openStage = true } else { tab = 2 } }
            standby.blocksStandby = { [weak relay] in
                guard let relay else { return false }
                return relay.realtime.phoneScreen.mode != .off || relay.realtime.isActive || relay.realtime.connecting || relay.voiceListening || relay.pendingVoiceTask != nil || relay.sendingText || relay.isSubmitting ||
                    relay.snapshot?.pending.isEmpty == false || !relay.macPendingApprovals.isEmpty || relay.switching ||
                    relay.awaitingReceipt != nil || !relay.realtime.pendingMacApprovalNotice.isEmpty ||
                    relay.previousTasks.values.contains(where: { !$0.pending.isEmpty })
            }
        }
        .onReceive(NotificationCenter.default.publisher(for: .init("baifan.auth.changed"))) { _ in
            relay.refreshLoginScope()
        }
        .onReceive(NotificationCenter.default.publisher(for: UIApplication.protectedDataWillBecomeUnavailableNotification)) { _ in
            relay.realtime.phoneScreen.stop()
        }
        .onChange(of: useV5) { _, _ in
            relay.realtime.phoneScreen.stop()
            tab = 2
            relay.dismissLoginRequest()
            legacyLogin = false
        }
        .onChange(of: relay.loginRequested) { _, value in
            if !useV5 && value { legacyLogin = true; tab = 1 }
        }
        .onChange(of: relay.isLoggedIn) { _, value in
            if !useV5 && legacyLogin && value { tab = 2; legacyLogin = false; relay.dismissLoginRequest() }
        }
        .onChange(of: tab) { _, next in
            if !useV5 && next != 2 { relay.realtime.phoneScreen.stop() }
            if !useV5 && next != 1 && legacyLogin { legacyLogin = false; relay.dismissLoginRequest() }
        }
        .onChange(of: scenePhase, initial: true) { _, phase in
            relay.handleScenePhaseChanged(phase)
            if phase == .active {
                Task { await AppIconManager.shared.syncRemoteIfNeeded(force: false) }
            }
        }
        .onOpenURL { url in
            if url == PetActivityAttributes.standbyURL {
                standby.wake(openChat: true)
            } else {
                standby.wake(openChat: false)
                petLink = url
                tab = 2
            }
        }
    }
    private var legacy: some View {
        TabView(selection: $tab) {
            WorkspaceView().tabItem { Label("工作区", systemImage: "folder") }.tag(0)
            ExtensionChatView(visible: tab == 1).tabItem { Label("Chat", systemImage: "bubble.left.and.bubble.right") }.tag(1)
            PetCompanionView(pendingLink: $petLink, relay: relay).tabItem { Label("AI Pet", systemImage: "pawprint") }.tag(2)
            CompanionSettings().tabItem { Label("设置", systemImage: "gearshape") }.tag(3)
        }
    }
}

private struct EditorItem: Identifiable {
    let id = UUID()
    let name: String
    let initial: String
    let folder: String
}

struct WorkspaceView: View {
    let openComputer: (() -> Void)?
    let showFloating: (() -> Void)?
    let active: Bool
    @Binding private var editing: Bool

    init(openComputer: (() -> Void)? = nil, showFloating: (() -> Void)? = nil,
         active: Bool = true, editing: Binding<Bool> = .constant(false)) {
        self.openComputer = openComputer
        self.showFloating = showFloating
        self.active = active
        self._editing = editing
    }
    @State private var query = ""
    @State private var reverse = false
    @State private var request = UUID()
    @State private var opening: UUID?
    @Environment(\.scenePhase) private var phase
    @State private var names: [String] = []
    @State private var editor: EditorItem?
    @State private var problem: String?
    @State private var finished = false
    @State private var folder = ""
    var body: some View {
        // Retain the current folder, filter and sort. Remove the navigation
        // controller itself so hidden work actions cannot be reached by VoiceOver.
        if active { browser }
    }

    private var browser: some View {
        NavigationStack {
            List {
                if !folder.isEmpty {
                    Button("返回上一级") {
                        opening = nil
                        names = []
                        finished = false
                        folder = (folder as NSString).deletingLastPathComponent
                        Task { await refresh() }
                    }
                }
                if let openComputer {
                    Section("电脑工作区") {
                        Button("连接电脑、任务与审批", systemImage: "desktopcomputer") {
                            opening = nil
                            openComputer()
                        }
                            .accessibilityIdentifier("open-remote-console")
                    }
                }
                Section(folder.isEmpty ? "本机文件" : folder) {
                    if names.isEmpty && finished {
                        Text("点右上角新建文件，或在 Chat 中让 AI 写入工作区。").foregroundStyle(.secondary)
                    }
                    ForEach(names.filter { query.isEmpty || $0.localizedCaseInsensitiveContains(query) }
                        .sorted(by: { reverse ? $0 > $1 : $0 < $1 }), id: \.self) { name in
                        Button {
                            let id = UUID()
                            opening = id
                            let parent = folder
                            Task {
                                let component = name.hasSuffix("/") ? String(name.dropLast()) : name
                                let path = parent.isEmpty ? component : parent + "/" + component
                                do {
                                    if name.hasSuffix("/") {
                                        let entries = try await ExtensionRPC.shared.files(in: path)
                                        guard opening == id, folder == parent, editor == nil else { return }
                                        folder = path
                                        names = entries
                                    } else {
                                        let text = try await ExtensionRPC.shared.call("read_file", ["path":path])
                                        guard opening == id, folder == parent, editor == nil else { return }
                                        editor = EditorItem(name: name, initial: text, folder: parent)
                                    }
                                } catch {
                                    if opening == id, folder == parent, editor == nil { problem = error.localizedDescription }
                                }
                            }
                        } label: { Label(name, systemImage: name.hasSuffix("/") ? "folder" : "doc.text") }
                    }
                }
            }
            .searchable(text: $query, prompt: "搜索本机当前目录")
            .navigationTitle(openComputer == nil ? BrandConfig.shared.displayName : "本机文件")
            .toolbar {
                if let showFloating {
                    ToolbarItem(placement: .topBarLeading) {
                        Button("显示悬浮伙伴") {
                            opening = nil
                            showFloating()
                        }
                        .accessibilityIdentifier("v5-show-floating")
                    }
                }
                ToolbarItem {
                    Button(reverse ? "按名称升序" : "按名称降序", systemImage: "arrow.up.arrow.down") { reverse.toggle() }
                }
            }
            .toolbar { Button { opening = nil; editor = EditorItem(name: "", initial: "", folder: folder) } label: { Label("新建文件", systemImage: "square.and.pencil") }.accessibilityIdentifier("create-file") }
            .task { await refresh() }
            .onDisappear { opening = nil }
            .onChange(of: phase) { _, value in if value == .active { Task { await refresh() } } }
            .refreshable { await refresh() }
            .onChange(of: editor?.id) { _, id in if id != nil { editing = true } }
            .sheet(item: $editor, onDismiss: {
                editing = false
                Task { await refresh() }
            }) { FileEditor(item: $0) }
            .alert("工作区", isPresented: Binding(get: { problem != nil }, set: { if !$0 { problem = nil } })) { Button("好") {} } message: { Text(problem ?? "") }
        }
    }
    private func refresh() async {
        let id = UUID()
        request = id
        let parent = folder
        do {
            let entries = try await ExtensionRPC.shared.files(in: parent)
            guard id == request, parent == folder else { return }
            names = entries
            finished = true
        } catch { if id == request && parent == folder { problem = error.localizedDescription } }
    }
}

private struct FileEditor: View {
    @Environment(\.dismiss) private var dismiss
    let item: EditorItem
    @State private var name: String
    @State private var content: String
    @State private var busy = false
    @State private var problem: String?
    @State private var discard = false
    init(item: EditorItem) {
        self.item = item; _name = State(initialValue: item.name); _content = State(initialValue: item.initial)
    }
    private var dirty: Bool { name != item.name || !content.utf8.elementsEqual(item.initial.utf8) }
    var body: some View {
        NavigationStack {
            VStack(alignment: .leading) {
                if item.name.isEmpty {
                    TextField("文件名，例如 notes.md", text: $name).textInputAutocapitalization(.never).autocorrectionDisabled()
                        .textFieldStyle(.roundedBorder).accessibilityIdentifier("file-name")
                }
                TextEditor(text: $content).font(.body.monospaced()).accessibilityLabel("文件内容").accessibilityIdentifier("file-content")
            }.padding().disabled(busy)
            .navigationTitle(item.name.isEmpty ? "新建文件" : item.name).navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("取消") { if dirty { discard = true } else { dismiss() } }.disabled(busy) }
                ToolbarItem(placement: .confirmationAction) { Button("保存") { Task { await save() } }.disabled(busy || name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty).accessibilityIdentifier("save-file") }
            }
            .interactiveDismissDisabled(dirty || busy)
            .confirmationDialog("放弃未保存的更改？", isPresented:$discard) { Button("放弃更改",role:.destructive){dismiss()} }
            .alert("保存失败", isPresented: Binding(get: { problem != nil }, set: { if !$0 { problem = nil } })) { Button("好") {} } message: { Text(problem ?? "") }
        }
    }
    private func save() async {
        guard !busy else { return }; busy = true; defer { busy = false }
        do {
            try await ExtensionRPC.shared.save(name: item.folder.isEmpty ? name : item.folder + "/" + name, content: content, original: item.name.isEmpty ? nil : item.initial)
            dismiss()
        } catch { problem = error.localizedDescription }
    }
}
