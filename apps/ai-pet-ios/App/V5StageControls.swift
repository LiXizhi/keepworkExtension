import SwiftUI
import AIPetCore

extension Color {
    static let stageJade = Color(red: 0, green: 0.42, blue: 0.35)
    static let stageInk = Color(red: 0.14, green: 0.25, blue: 0.25)
    static let stageMint = Color(red: 0.87, green: 0.96, blue: 0.93)
}

struct V5Press: ButtonStyle {
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .background(configuration.isPressed ? Color.black.opacity(0.12) : .clear, in: Capsule())
            .opacity(enabled ? 1 : 0.48)
    }
}

extension View {
    func stageSurface(_ shape: some Shape) -> some View {
        background(.white, in: shape)
            .overlay(shape.stroke(.black.opacity(0.06), lineWidth: 1).allowsHitTesting(false))
            .shadow(color: .black.opacity(0.12), radius: 6, y: 3)
            .foregroundStyle(Color.stageInk)
    }
}

private extension V5Control {
    var label: (name: String, symbol: String) {
        switch self {
        case .start: ("开始语音", "mic")
        case .resume: ("继续语音", "mic")
        case .keyboard: ("键盘输入", "keyboard")
        case .more: ("快捷操作", "ellipsis")
        case .interrupt: ("打断回答", "waveform")
        case .mute: ("静音", "mic")
        case .unmute: ("取消静音", "mic.slash")
        case .hangUp: ("挂断", "phone.down.fill")
        case .close: ("关闭输入", "xmark")
        case .send: ("发送文字", "arrow.up")
        }
    }

    var identifier: String {
        switch self {
        case .start, .resume: "start-doubao-realtime"
        case .hangUp: "stop-doubao-realtime"
        case .send: "send-chat"
        default: "v5-\(self)"
        }
    }
}

struct V5Toolbar: View {
    let controls: [V5Control]
    let busy: Bool
    @Binding var draft: String
    let perform: (V5Control) -> Void
    @FocusState private var editing: Bool

    var body: some View {
        HStack(spacing: 0) {
            ForEach(controls, id: \.self) { item in
                if item == .hangUp && controls.count > 1 {
                    Color.gray.opacity(0.32).frame(width: 1, height: 16)
                }
                if item == .send {
                    TextField("输入消息", text: $draft)
                        .textFieldStyle(.plain).font(.subheadline).focused($editing)
                        .accessibilityIdentifier("chat-input")
                        .onAppear { editing = true }
                        .submitLabel(.send)
                        .onSubmit { if canSend { perform(.send) } }
                }
                let primary = item == .start || item == .send
                Button { perform(item) } label: {
                    Image(systemName: item.label.symbol)
                        .resizable().scaledToFit()
                        .frame(width: V5StageLayout.icon, height: V5StageLayout.icon)
                        .foregroundStyle(primary ? Color.white : tint(item))
                        .frame(width: V5StageLayout.mic, height: V5StageLayout.mic)
                        .background(primary ? Color.stageJade : .clear, in: Circle())
                        .frame(width: V5StageLayout.hit, height: V5StageLayout.hit)
                        .contentShape(Rectangle())
                }
                .accessibilityLabel(item.label.name)
                .accessibilityIdentifier(item.identifier)
                .disabled((item == .send && !canSend) || (busy && [.keyboard, .start, .resume].contains(item)))
            }
        }
        .frame(maxHeight: .infinity)
        .buttonStyle(V5Press())
        .stageSurface(Capsule())
        .tint(.stageJade)
        .environment(\.colorScheme, .light)
    }

    private var canSend: Bool { !busy && !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

    private func tint(_ item: V5Control) -> Color {
        switch item {
        case .hangUp: .red
        case .interrupt: .purple
        default: .stageJade
        }
    }
}

struct V5Targets: View {
    let workspace: String
    let session: String
    let selected: V5Picker?
    let open: (V5Picker) -> Void
    @ScaledMetric(relativeTo: .footnote) private var labelHeight: CGFloat = 18

    var body: some View {
        HStack(spacing: 0) {
            target(.workspace, workspace, "folder")
            Color.gray.opacity(0.3).frame(width: 1, height: 14)
            target(.session, session, "text.bubble")
        }
        .frame(height: 34)
        .buttonStyle(V5Press())
        .stageSurface(Capsule())
        .frame(height: 44)
    }

    private func target(_ kind: V5Picker, _ title: String, _ icon: String) -> some View {
        Button { open(kind) } label: {
            HStack(spacing: 4) {
                Image(systemName: icon).foregroundStyle(Color.stageJade)
                if labelHeight < 28 { Text(title).lineLimit(1) }
            }
            .font(.footnote.weight(.medium))
            .padding(.horizontal, 5)
            .frame(maxWidth: .infinity, minHeight: 34, maxHeight: 34)
            .background(selected == kind ? Color.stageMint : .clear, in: Capsule())
            .frame(height: 44)
            .contentShape(Rectangle())
        }
        .accessibilityLabel((kind == .workspace ? "选择工作区 " : "选择会话 ") + title)
        .accessibilityIdentifier("quick-" + kind.rawValue)
    }
}

struct V5Message: Identifiable, Equatable {
    let id: String
    let speaker: String
    let text: String
    var user = false
    var truncated = false
    var spokenText: String { speaker + (truncated ? "，来源已截断，" : "，") + text }
}

struct V5Messages: View {
    let messages: [V5Message]
    let status: String
    let alignment: HorizontalAlignment
    @State private var expandedID: String?

    var body: some View {
        VStack(alignment: alignment, spacing: 7) {
            if let line = messages.first(where: { $0.id == expandedID }) {
                VStack(alignment: .leading, spacing: 4) {
                    ScrollView {
                        if line.truncated {
                            Text("来源已截断").font(.caption.bold())
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }
                        Text(line.text).font(.subheadline)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .textSelection(.enabled)
                    }
                    HStack(spacing: 0) {
                        Text(line.speaker).lineLimit(1).minimumScaleFactor(0.8)
                        Spacer(minLength: 6)
                        Button { expandedID = nil } label: {
                            Text("回到最新")
                                .fixedSize(horizontal: true, vertical: false)
                                .frame(minHeight: 44)
                                .contentShape(Rectangle())
                        }
                        .layoutPriority(1)
                    }.font(.footnote)
                }
                .padding(.horizontal, 12).padding(.top, 8)
                .stageSurface(RoundedRectangle(cornerRadius: 18))
                .tint(.stageJade)
                .environment(\.colorScheme, .light)
            } else {
                ViewThatFits(in: .vertical) {
                    previews(messages)
                    previews(Array(messages.suffix(1)))
                    if let last = messages.last {
                        Button { expandedID = last.id } label: {
                            Image(systemName: "text.bubble").frame(width: 44, height: 44)
                        }
                        .stageSurface(Circle()).accessibilityLabel(last.spokenText)
                    }
                }
                if !status.isEmpty {
                    Text(status).font(.footnote.weight(.medium)).lineLimit(1)
                        .padding(.horizontal, 12).padding(.vertical, 8)
                        .stageSurface(Capsule()).layoutPriority(1)
                }
            }
        }
        .buttonStyle(V5Press())
        .frame(maxWidth: .infinity, maxHeight: .infinity,
               alignment: Alignment(horizontal: alignment, vertical: .bottom))
        .clipped()
    }

    private func previews(_ lines: [V5Message]) -> some View {
        VStack(alignment: alignment, spacing: 7) {
            ForEach(lines) { line in
                Button { expandedID = line.id } label: {
                    VStack(alignment: .leading, spacing: 3) {
                        Text(line.speaker + (line.truncated ? " · 来源已截断" : ""))
                            .font(.caption.weight(.semibold)).lineLimit(1)
                        Text(line.text).font(.subheadline).lineLimit(line.user ? 2 : 3)
                    }
                    .multilineTextAlignment(.leading)
                    .padding(.horizontal, 13).padding(.vertical, 9)
                    .foregroundStyle(line.user ? Color.white : Color.stageInk)
                    .background(line.user ? Color.stageJade : .white, in: RoundedRectangle(cornerRadius: 18))
                    .shadow(color: .black.opacity(0.12), radius: 4, y: 2)
                }
                .accessibilityLabel(line.spokenText)
                .accessibilityHint("点按展开，长按复制")
                .contextMenu {
                    Button("复制", systemImage: "doc.on.doc") {
                        #if os(iOS)
                        UIPasteboard.general.string = line.text
                        #endif
                    }
                }
            }
        }.fixedSize(horizontal: false, vertical: true)
    }
}
