import SwiftUI
import AIPetCore

struct V5StageSnapshot {
    var voice: V5Voice = .idle
    var muted = false
    var busy = false
    var role = ""
    var workspace = "工作区"
    var session = "会话"
    var current = V5PickerCurrent(workspace: "", session: "")
    var messages: [V5Message] = []
    var status = ""
    var choices: [V5Choice] = []
    var generation = UUID()
}

enum V5StageAction {
    case control(V5Control)
    case petReaction
    case browse(V5Picker)
    case choose(V5Picker, V5Choice, generation: UUID)
    case footer(V5Picker)
    case dismissed(V5Picker)
    case sheetClosed
}

/// Place once inside the root's content bounds. Keep the same bindings across mode changes.
/// No background hit target: only the visible controls intercept touches.
struct V5StageView<Pet: View>: View {
    @Binding var state: V5StageState
    @Binding var draft: String
    let snapshot: V5StageSnapshot
    let perform: (V5StageAction) -> Void
    @ViewBuilder let pet: () -> Pet

    @ScaledMetric(relativeTo: .subheadline) private var typeSize: CGFloat = 15
    @GestureState private var displacement = CGSize.zero
    @State private var sheet = false
    @State private var searching = false
    @State private var query = ""
    @State private var order: [String] = []

    var body: some View {
        GeometryReader { proxy in
            let insets = proxy.safeAreaInsets
            let rect = CGRect(x: insets.leading, y: insets.top,
                              width: max(0, proxy.size.width - insets.leading - insets.trailing),
                              height: max(0, proxy.size.height - insets.top - insets.bottom))
            let layout = measured(rect)
            ZStack(alignment: .topLeading) {
                if state.mode == .fullScreen, snapshot.voice == .idle, snapshot.status.isEmpty,
                   snapshot.messages.isEmpty, !state.composing, state.picker == nil,
                   let toolbar = layout.toolbar, toolbar.minY - rect.minY >= 184 {
                    greeting.frame(width: rect.width, height: toolbar.minY - rect.minY)
                        .offset(x: rect.minX, y: rect.minY).allowsHitTesting(false)
                }
                if let frame = layout.peek {
                    Button { tap() } label: {
                        pet().allowsHitTesting(false)
                            .frame(width: frame.width, height: frame.height)
                            .clipShape(Circle()).stageSurface(Circle())
                    }
                    .buttonStyle(V5Press()).accessibilityLabel("展开" + snapshot.role)
                    .placed(frame)
                }
                if let frame = layout.pet {
                    character(layout).placed(frame)
                }
                if let frame = layout.targets {
                    V5Targets(workspace: snapshot.workspace, session: snapshot.session, selected: state.picker, open: browse)
                        .disabled(snapshot.busy).placed(frame)
                }
                if let frame = layout.bubbles {
                    V5Messages(messages: snapshot.messages, status: snapshot.status,
                               alignment: state.mode == .fullScreen ? .center : layout.side == .left ? .leading : .trailing)
                        .placed(frame)
                }
                if let frame = layout.toolbar {
                    V5Toolbar(controls: state.controls(voice: snapshot.voice, muted: snapshot.muted),
                              busy: snapshot.busy || state.picker != nil, draft: $draft, perform: control)
                        .placed(frame)
                } else if layout.peek == nil && snapshot.voice != .idle {
                    // Extremely narrow transient viewport. The host should collapse the stage here.
                    Button("挂断", systemImage: "phone.down.fill") { control(.hangUp) }
                        .labelStyle(.iconOnly).frame(width: 44, height: 44).tint(.red)
                }
                if let kind = state.picker, let frame = layout.panel, !sheet {
                    picker(kind, height: layout.rowHeight, sheet: false).placed(frame)
                }
            }
            .frame(width: proxy.size.width, height: proxy.size.height, alignment: .topLeading)
            .onChange(of: layout.panel == nil ? state.picker : nil, initial: true) { _, requested in
                // Once presented, retain the Sheet until dismissal even when the keyboard shrinks.
                if requested != nil { sheet = true }
            }
            // Changing from workspace to sessions must not dismiss the compact picker.
            .sheet(isPresented: $sheet, onDismiss: {
                dismiss()
                perform(.sheetClosed)
            }) {
                VStack {
                    if let kind = state.picker { picker(kind, height: layout.rowHeight, sheet: true) }
                    if snapshot.voice != .idle {
                        Button("挂断", systemImage: "phone.down.fill") { control(.hangUp) }
                            .frame(minHeight: 44).tint(.red)
                    }
                }.padding().v5StagePickerConfirmation()
            }
        }
        .onChange(of: state.picker) { _, kind in
            if kind == nil { sheet = false }
            query = ""
            searching = false
            order = snapshot.choices.map(\.id)
        }
        .onChange(of: snapshot.choices.map(\.id), initial: true) { _, ids in
            let alive = Set(ids)
            order = order.filter(alive.contains)
            let known = Set(order)
            order.append(contentsOf: ids.filter { !known.contains($0) })
        }
    }

    private func measured(_ rect: CGRect) -> V5StageLayout {
        func calculate(_ input: V5StageState) -> V5StageLayout {
            V5StageLayout(safe: rect, state: input, voice: snapshot.voice,
                          messageHeight: snapshot.messages.isEmpty && snapshot.status.isEmpty ? 0 : typeSize * 19,
                          measuredRow: typeSize * 1.6 + 18,
                          readableWidth: 136 + max(0, typeSize - 15) * 6, editorHeight: typeSize * 1.6 + 16)
        }
        let base = calculate(state)
        guard displacement != .zero else { return base }
        var temporary = state
        temporary.placement = moved(base, by: displacement, released: false)
        return calculate(temporary)
    }

    private func moved(_ layout: V5StageLayout, by delta: CGSize, released: Bool) -> V5Placement {
        var p = state.placement
        guard state.mode == .floating, state.picker == nil else { return p }
        let dx = layout.travel.width > 0 ? delta.width / layout.travel.width : 0
        let dy = layout.travel.height > 0 ? delta.height / layout.travel.height : 0
        p.move(x: p.x + dx, y: p.y + dy, released: released)
        return p
    }

    private func character(_ layout: V5StageLayout) -> some View {
        let drag = DragGesture(minimumDistance: 10, coordinateSpace: .global)
            .updating($displacement) { value, offset, _ in offset = value.translation }
        let gesture = LongPressGesture(minimumDuration: 0.56, maximumDistance: 10)
            .exclusively(before: drag.exclusively(before: TapGesture()))
            .onEnded { result in
                switch result {
                case .first: control(.more)
                case .second(.first(let value)):
                    state.placement = moved(layout, by: value.translation, released: true)
                case .second(.second): tap()
                }
            }
        return ZStack {
            pet().allowsHitTesting(false)
        }
        .contentShape(Rectangle())
        .gesture(gesture)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(snapshot.role)
        .accessibilityHint(snapshot.voice == .speaking ? "点按打断回答" : "点按收放，长按更多")
        .accessibilityAddTraits(.isButton)
        .accessibilityAction { tap() }
        .accessibilityAction(named: "更多") { control(.more) }
    }

    private func tap() {
        if state.picker != nil { dismiss(); return }
        if let action = state.tapPet(voice: snapshot.voice) { control(action) }
        else { perform(.petReaction) }
    }

    private func control(_ item: V5Control) {
        if state.picker != nil { dismiss() }
        if item == .close || item == .hangUp { state.setComposing(false) }
        if item == .hangUp { state.endCallPresentation() }
        perform(.control(item))
    }

    private func browse(_ kind: V5Picker) {
        if state.picker == kind { dismiss(); return }
        state.setPicker(kind)
        perform(.browse(kind))
    }

    private func dismiss() {
        guard let kind = state.picker else { return }
        state.setPicker(nil)
        sheet = false
        perform(.dismissed(kind))
    }

    private var greeting: some View {
        let hour = Calendar.current.component(.hour, from: Date())
        return VStack(spacing: 12) {
            Text(hour < 5 || hour >= 18 ? "晚上好" : hour < 12 ? "早上好" : "下午好")
                .font(.system(.largeTitle, design: .serif).weight(.medium))
            Text("今天想聊点什么？").font(.headline.weight(.regular))
        }
        .foregroundStyle(Color.stageInk)
        .accessibilityElement(children: .combine)
    }

    private func picker(_ kind: V5Picker, height: CGFloat, sheet: Bool) -> some View {
        let rows = Dictionary(snapshot.choices.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        let items = order.isEmpty ? snapshot.choices : order.compactMap { rows[$0] }
        return V5StagePicker(kind: kind, choices: items, rowHeight: height, sheet: sheet,
                             query: $query, searching: $searching, close: dismiss,
                             select: { row in perform(.choose(kind, row, generation: snapshot.generation)) },
                             footer: { perform(.footer(kind)) })
            .environment(\.v5PickerCurrent, snapshot.current)
            .id(kind)
    }
}

private extension View {
    func placed(_ rect: CGRect) -> some View {
        frame(width: rect.width, height: rect.height)
            .position(x: rect.midX, y: rect.midY)
    }
}
