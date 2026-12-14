import SwiftUI
import WebKit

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

    func call(_ name: String, _ arguments: [String: String] = [:]) throws -> String {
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
        if let original {
            guard try call("read_file", ["path":name]) == original else {
                throw WorkspaceIssue("文件已在其他地方更改。请复制当前文字，再重新打开文件。")
            }
        } else if (try? call("read_file", ["path":name])) != nil {
            throw WorkspaceIssue("文件名已存在。")
        }
        _ = try call("write_file", ["path":name, "content":content])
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
    @State private var tab = 0
    @State private var petLink: URL?
    @State private var showStartupPairing = false
    @State private var checkedStartupPairing = false
    @Environment(\.scenePhase) private var scenePhase
    @AppStorage("standbyMinutes") private var standbyMinutes = 1
    @StateObject private var standby = PetStandby()
    @StateObject private var relay = RemoteRelayCoordinator()

    var body: some View {
        TabView(selection: $tab) {
            WorkspaceView().tabItem { Label("工作区", systemImage: "folder") }.tag(0)
            ExtensionChatView().tabItem { Label("Chat", systemImage: "bubble.left.and.bubble.right") }.tag(1)
            PetCompanionView(pendingLink: $petLink, relay: relay).tabItem { Label("AI Pet", systemImage: "pawprint") }.tag(2)
            StandbySettings(minutes: $standbyMinutes).tabItem { Label("设置", systemImage: "gearshape") }.tag(3)
        }
        .background(StandbyWindowProbe(monitor: standby))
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
            }
        }
        .sheet(isPresented: $showStartupPairing) {
            RemoteHostSettingsSheet(relay: relay, onConnected: {
                tab = 2
                petLink = PetActivityAttributes.remoteTaskURL
            })
        }
        .onAppear {
            standby.openChat = { tab = 1 }
            if !checkedStartupPairing {
                checkedStartupPairing = true
                if relay.activeHost == nil {
                    showStartupPairing = true
                }
            }
        }
        .onChange(of: standbyMinutes, initial: true) { _, value in standby.minutes = value }
        .onChange(of: scenePhase, initial: true) { _, phase in
            standby.active = phase == .active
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
}

private struct EditorItem: Identifiable {
    let id = UUID()
    let name: String
    let initial: String
    let folder: String
}

private struct WorkspaceView: View {
    @Environment(\.scenePhase) private var phase
    @State private var names: [String] = []
    @State private var editor: EditorItem?
    @State private var problem: String?
    @State private var finished = false
    @State private var folder = ""
    var body: some View {
        NavigationStack {
            List {
                if !folder.isEmpty {
                    Button("返回上一级") { folder = (folder as NSString).deletingLastPathComponent; Task { await refresh() } }
                }
                Section(folder.isEmpty ? "工作区文件" : folder) {
                    if names.isEmpty && finished {
                        Text("点右上角新建文件，或在 Chat 中让 AI 写入工作区。").foregroundStyle(.secondary)
                    }
                    ForEach(names, id: \.self) { name in
                        Button {
                            Task {
                                let component = name.hasSuffix("/") ? String(name.dropLast()) : name
                                let path = folder.isEmpty ? component : folder + "/" + component
                                if let entries = try? await ExtensionRPC.shared.files(in: path) { folder = path; names = entries; return }
                                do { editor = EditorItem(name: name, initial: try await ExtensionRPC.shared.call("read_file", ["path":path]), folder:folder) }
                                catch { problem = error.localizedDescription }
                            }
                        } label: { Label(name, systemImage: name.hasSuffix("/") ? "folder" : "doc.text") }
                    }
                }
            }
            .navigationTitle("白饭军团")
            .toolbar { Button { editor = EditorItem(name: "", initial: "", folder: folder) } label: { Label("新建文件", systemImage: "square.and.pencil") }.accessibilityIdentifier("create-file") }
            .task { await refresh() }.onAppear { Task { await refresh() } }
            .onChange(of: phase) { _, value in if value == .active { Task { await refresh() } } }
            .refreshable { await refresh() }
            .sheet(item: $editor, onDismiss: { Task { await refresh() } }) { FileEditor(item: $0) }
            .alert("工作区", isPresented: Binding(get: { problem != nil }, set: { if !$0 { problem = nil } })) { Button("好") {} } message: { Text(problem ?? "") }
        }
    }
    private func refresh() async {
        do { names = try await ExtensionRPC.shared.files(in: folder); finished = true } catch { problem = error.localizedDescription }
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
    private var dirty: Bool { name != item.name || content != item.initial }
    var body: some View {
        NavigationStack {
            VStack(alignment: .leading) {
                if item.name.isEmpty {
                    TextField("文件名，例如 notes.md", text: $name).textInputAutocapitalization(.never).autocorrectionDisabled()
                        .textFieldStyle(.roundedBorder).accessibilityIdentifier("file-name")
                }
                TextEditor(text: $content).font(.body.monospaced()).accessibilityLabel("文件内容").accessibilityIdentifier("file-content")
            }.padding()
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
