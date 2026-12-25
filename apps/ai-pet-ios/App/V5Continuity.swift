import ActivityKit
import SwiftUI
import AIPetCore

/// System cards are return links. They have no access to transcripts, host data or audio controls.
@MainActor final class V5VoiceCard: ObservableObject {
    private var update: Task<Void, Never>?
    private var sessionID: String?

    func sync(active: Bool, paused: Bool, muted: Bool, cleanupOnly: Bool = false) {
        if active && sessionID == nil { sessionID = UUID().uuidString }
        if !active { sessionID = nil }
        let id = sessionID
        let label = paused ? "语音已暂停" : muted ? "语音已静音" : "语音通话中"
        let previous = update
        update = Task.detached(priority: .utility) {
            await previous?.value
            let existing = Activity<PetActivityAttributes>.activities.filter { $0.attributes.kind == .voice }
            let allowed = id != nil && ActivityAuthorizationInfo().areActivitiesEnabled
            for item in existing where !allowed || item.attributes.sessionID != id {
                await item.end(nil, dismissalPolicy: .immediate)
            }
            guard !cleanupOnly, let id, allowed else { return }
            let current = existing.first { $0.attributes.sessionID == id }
            let start = current?.content.state.startedAt ?? Date()
            let deadline = start.addingTimeInterval(Double(BrandConfig.shared.realtimeMaxSessionMins) * 60)
            let state = PetActivityAttributes.ContentState(startedAt: start, endsAt: deadline,
                                                           ended: false, statusHeadline: label)
            let content = ActivityContent(state: state, staleDate: deadline)
            if let current { await current.update(content) }
            else {
                _ = try? Activity.request(attributes: PetActivityAttributes(petID: "voice", sessionID: id, kind: .voice),
                                          content: content, pushType: nil)
            }
        }
    }
}

struct V5Focus: View {
    @ObservedObject var model: PetCompanionModel
    @AppStorage("kw.v5.focusDeadline") private var deadline: Double = 0
    @AppStorage("kw.v5.focusPaused") private var paused: Double = 0
    @State private var minutes = 25
    @State private var busy = false

    var body: some View {
        Form {
            Section {
                if paused > 0 {
                    Text("已暂停 · 还剩 \(Int(ceil(paused))) 秒")
                    Button("继续") { run { await start(seconds: paused) } }
                } else if deadline > Date().timeIntervalSince1970 {
                    Text(Date(timeIntervalSince1970: deadline), style: .timer)
                        .font(.largeTitle.monospacedDigit())
                    Button("暂停") {
                        run {
                            paused = max(0, deadline - Date().timeIntervalSince1970)
                            deadline = 0
                            await model.stop(preservingPause: true)
                        }
                    }
                } else {
                    Picker("专注时长", selection: $minutes) {
                        Text("25 分钟").tag(25)
                        Text("50 分钟").tag(50)
                    }.pickerStyle(.segmented)
                    Button("开始专注") { run { await start(seconds: Double(minutes * 60)) } }
                }
                if paused > 0 || deadline > 0 {
                    Button("结束专注", role: .destructive) {
                        run { deadline = 0; paused = 0; await model.stop() }
                    }
                }
            } footer: {
                Text("未开启实时活动时，专注仍会在应用内计时。暂停和结束不会更改通话。")
            }
        }
        .disabled(busy || model.busy).navigationTitle("专注计时")
    }

    private func run(_ work: @escaping @MainActor () async -> Void) {
        guard !busy else { return }
        busy = true
        Task { await work(); busy = false }
    }
    private func start(seconds: TimeInterval) async {
        guard seconds > 0, model.activity == nil else { return }
        let now = Date()
        let end = now.addingTimeInterval(seconds)
        deadline = end.timeIntervalSince1970
        paused = 0
        guard ActivityAuthorizationInfo().areActivitiesEnabled else { return }
        let state = PetActivityAttributes.ContentState(startedAt: now, endsAt: end, ended: false)
        model.activity = try? Activity.request(
            attributes: PetActivityAttributes(petID: "dev-pet", sessionID: UUID().uuidString),
            content: ActivityContent(state: state, staleDate: end), pushType: nil)
    }
}

// Keep the timer alive when the user dismisses the sheet or follows a return link.
struct V5FocusClock: View {
    @ObservedObject var model: PetCompanionModel
    @AppStorage("kw.v5.focusDeadline") private var deadline: Double = 0
    @AppStorage("kw.v5.focusPaused") private var paused: Double = 0
    let presented: Bool
    @Environment(\.scenePhase) private var phase

    var body: some View {
        Color.clear.allowsHitTesting(false)
            .task(id: presented) { if presented { await reconcile() } }
            .task(id: phase) {
                if phase == .active && (deadline > 0 || paused > 0) { await reconcile() }
            }
            .task(id: deadline) {
                guard deadline > 0 else { return }
                do { try await Task.sleep(for: .seconds(max(0, deadline - Date().timeIntervalSince1970))) }
                catch { return }
                await reconcile()
            }
    }

    private func reconcile() async {
        // A suspended Activity.end can still be visible while the app returns.
        guard !model.busy else { return }
        model.busy = true
        defer { model.busy = false }
        await model.restore(focusDeadline: deadline, paused: paused > 0)
        if let activity = model.activity {
            deadline = activity.content.state.endsAt.timeIntervalSince1970
            paused = 0
        } else if deadline <= Date().timeIntervalSince1970 { deadline = 0 }
    }
}
