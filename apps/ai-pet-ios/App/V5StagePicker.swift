import SwiftUI
import CryptoKit
import AIPetCore

struct V5PickerCurrent {
    let workspace: String
    let session: String
}

private enum V5PickerCurrentKey: EnvironmentKey {
    static let defaultValue = V5PickerCurrent(workspace: "", session: "")
}

extension EnvironmentValues {
    var v5PickerCurrent: V5PickerCurrent {
        get { self[V5PickerCurrentKey.self] }
        set { self[V5PickerCurrentKey.self] = newValue }
    }
}

struct V5Choice: Identifiable, Equatable {
    let id: String
    let title: String
    var detail = ""
    var current = false
    var enabled = true
    var workspaceName = ""
    var updatedAt: Int64?
    var isInCurrentWorkspace: Bool?
    var session: RelaySessionSummary?

    // Group before filtering so searching and reordering never change a row's code.
    static func sessionTags(_ rows: [(id: String, title: String)]) -> [String: String] {
        var tags: [String: String] = [:]
        for group in Dictionary(grouping: rows, by: \.title).values where group.count > 1 {
            let ids = Set(group.map(\.id))
            guard ids.count > 1 else { continue }
            var pending = ids.map { id in
                (id, SHA256.hash(data: Data(id.utf8)).map { String(format: "%02X", $0) }.joined())
            }
            for length in stride(from: 4, through: 64, by: 2) {
                let groups = Dictionary(grouping: pending) { String($0.1.prefix(length)) }
                pending.removeAll(keepingCapacity: true)
                for (code, group) in groups {
                    if group.count == 1 { tags[group[0].0] = code }
                    else { pending.append(contentsOf: group) }
                }
                if pending.isEmpty { break }
            }
        }
        return tags
    }

    var updateLabel: String {
        // Missing and placeholder timestamps must not display as a real update.
        guard let updatedAt, updatedAt >= 946_684_800_000 else { return "" }
        let date = Date(timeIntervalSince1970: Double(updatedAt) / 1000)
        return date.formatted(.dateTime.month(.twoDigits).day(.twoDigits).hour().minute())
    }
}

struct V5StagePicker: View {
    let kind: V5Picker
    let choices: [V5Choice]
    let rowHeight: CGFloat
    let sheet: Bool
    @Binding var query: String
    @Binding var searching: Bool
    let close: () -> Void
    let select: (V5Choice) -> Void
    let footer: () -> Void

    @Environment(\.v5PickerCurrent) private var current
    @Environment(\.verticalSizeClass) private var verticalSizeClass
    @FocusState private var focus: Bool
    @State private var allSessions = false
    @State private var showCurrent = false
    private var workspace: Bool { kind == .workspace }
    private var localOnly: Bool { !workspace && !allSessions }
    private var title: String { workspace ? "工作区" : "会话" }
    private var currentName: String {
        let name = [current.workspace, current.session].filter { !$0.isEmpty }.joined(separator: " · ")
        return name.isEmpty ? choices.first(where: \.current)?.title ?? "未选择" : name
    }

    private func clearSearch() {
        query = ""
    }

    var body: some View {
        let tags = V5Choice.sessionTags(choices.map { ($0.id, $0.title) })
        let localCount = choices.filter { $0.isInCurrentWorkspace == true }.count
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines)
        let filtering = searching && !needle.isEmpty
        VStack(spacing: 0) {
            toolbar
            context(localCount: localCount)
            // Preserve the live list, including partial rows and the exact bottom offset.
            // Filtered results have their own scroll position and never route by short code.
            list(localOnly ? choices.filter { $0.isInCurrentWorkspace == true } : choices, tags: tags, original: true)
                .opacity(filtering ? 0 : 1)
                .accessibilityHidden(filtering)
                .allowsHitTesting(!filtering)
                .overlay {
                    if filtering {
                        let matches = choices.filter { item in
                            (!localOnly || item.isInCurrentWorkspace == true) &&
                            (needle.isEmpty || [item.title, item.workspaceName, item.detail, tags[item.id] ?? ""]
                                .contains { $0.localizedCaseInsensitiveContains(needle) })
                        }
                        list(matches, tags: tags, original: false)
                    }
                }
            // Landscape search needs the space above the keyboard for a full result
            // and its workspace. Closing search restores the normal footer.
            if !searching || verticalSizeClass != .compact {
                Button(action: footer) {
                    Label(workspace ? "管理电脑" : "新建会话", systemImage: workspace ? "desktopcomputer" : "plus")
                        .lineLimit(sheet ? nil : 1)
                        .frame(maxWidth: .infinity, minHeight: rowHeight)
                        .foregroundStyle(Color.stageJade)
                }.overlay(alignment: .top) { Divider() }
            }
        }
        .padding(.horizontal, 4)
        .font(.subheadline)
        .buttonStyle(V5Press())
        .stageSurface(RoundedRectangle(cornerRadius: 20))
        .environment(\.colorScheme, .light)
        .tint(.stageJade)
    }

    private var toolbar: some View {
        HStack(spacing: 0) {
            if searching {
                TextField("搜索", text: $query)
                    .accessibilityLabel("搜索已加载的" + title)
                    .textFieldStyle(.plain).focused($focus).onAppear { focus = true }
                    .submitLabel(.search)
                    .autocorrectionDisabled()
                if !query.isEmpty {
                    Button(action: clearSearch) {
                        Text("清空").font(.footnote).frame(width: 44, height: 44)
                    }.accessibilityLabel("清空搜索")
                }
            } else {
                Text(title).fontWeight(.semibold).lineLimit(1)
                Spacer(minLength: 0)
                Button { searching = true } label: {
                    Image(systemName: "magnifyingglass").frame(width: 44, height: 44)
                }.accessibilityLabel("搜索已加载的" + title)
            }
            Button {
                if searching { focus = false; clearSearch(); searching = false }
                else { close() }
            } label: {
                Image(systemName: "xmark").frame(width: 44, height: 44)
            }.accessibilityLabel(searching ? "关闭搜索" : "关闭")
        }
        .padding(.leading, 6)
        .frame(height: rowHeight)
    }

    private func context(localCount: Int) -> some View {
        let count = localOnly ? localCount : choices.count
        let scope = localOnly ? "本区" : "全部"
        let canScope = !workspace
        return Button {
            if canScope { allSessions.toggle() }
            else { showCurrent = true }
        } label: {
            VStack(alignment: .leading, spacing: 2) {
                Text("当前 " + currentName).fontWeight(.medium)
                HStack(spacing: 3) {
                    Text("\(scope) · 已加载 \(count) 项")
                    if canScope { Image(systemName: "arrow.left.arrow.right") }
                }
                .foregroundStyle(Color.stageJade)
            }
            .font(.caption).lineLimit(1)
            .padding(.horizontal, 6)
            .frame(maxWidth: .infinity, minHeight: rowHeight, alignment: .leading)
            .contentShape(Rectangle())
        }
        .accessibilityHint(canScope ? (localOnly ? "切换到全部已加载会话" : "只浏览所选工作区") : "查看当前工作区和会话全称")
        .alert("当前工作区和会话", isPresented: $showCurrent) {
            Button("知道了", role: .cancel) {}
        } message: { Text(currentName) }
        .overlay(alignment: .bottom) { Divider() }
    }

    private func list(_ items: [V5Choice], tags: [String: String], original: Bool) -> some View {
        ScrollViewReader { reader in
            ScrollView {
                LazyVStack(spacing: 0) {
                    ForEach(items) { item in
                        row(item, tag: tags[item.id]).id(item.id)
                    }
                    if items.isEmpty {
                        Text(original ? "暂无已加载的" + title : "没有匹配项")
                            .font(.footnote).frame(minHeight: 44)
                    }
                }
            }
            .scrollIndicators(.visible)
            .onAppear {
                if original, let selected = items.first(where: \.current) {
                    reader.scrollTo(selected.id, anchor: .center)
                }
            }
            .onChange(of: items.map(\.id)) { _, ids in
                if !original, let first = ids.first { reader.scrollTo(first, anchor: .top) }
            }
        }
    }

    private func row(_ item: V5Choice, tag: String?) -> some View {
        let updated = item.updateLabel
        let subtitle = [item.workspaceName, updated, sheet || workspace ? item.detail : ""]
            .filter { !$0.isEmpty }.joined(separator: " · ")
        return Button { select(item) } label: {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 4) {
                    if let tag {
                        Text(tag).font(.system(.caption2, design: .monospaced).weight(.semibold))
                            .lineLimit(1).fixedSize(horizontal: true, vertical: false)
                    } else if sheet || workspace {
                        Image(systemName: workspace ? "folder" : "text.bubble")
                    }
                    Text(item.title).lineLimit(sheet ? nil : 2)
                    Spacer(minLength: 0)
                    if item.current {
                        HStack(spacing: 2) { Image(systemName: "checkmark"); Text("当前") }
                            .font(.caption2.weight(.semibold))
                            .fixedSize(horizontal: true, vertical: false)
                            .foregroundStyle(Color.stageJade)
                    }
                }
                if !subtitle.isEmpty {
                    Text(subtitle).font(.caption2).lineLimit(sheet ? nil : 1)
                }
            }
            .padding(.horizontal, 6)
            .frame(maxWidth: .infinity, minHeight: rowHeight, alignment: .leading)
            .background(item.current ? Color.stageMint : .clear, in: RoundedRectangle(cornerRadius: 10))
            .contentShape(Rectangle())
        }
        .disabled(!item.enabled)
        .accessibilityLabel([item.title, item.workspaceName, tag ?? "", updated, item.detail, item.current ? "当前" : ""]
            .filter { !$0.isEmpty }.joined(separator: " "))
        .accessibilityAddTraits(item.current ? .isSelected : [])
    }
}
