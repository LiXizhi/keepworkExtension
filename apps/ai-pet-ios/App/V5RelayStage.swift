import SwiftUI
import AIPetCore

/// A leaf of KeepWorkExtensionHome. The caller owns the single coordinator and
/// handles authorization, host routing, selection confirmation and action dispatch.
struct V5RelayStage: View {
    @ObservedObject private var relay: RemoteRelayCoordinator
    @ObservedObject private var engine: DoubaoRealtimeEngine
    @Binding private var state: V5StageState
    private let starting: Bool
    private let perform: (V5StageAction) -> Void

    init(relay: RemoteRelayCoordinator, state: Binding<V5StageState>, starting: Bool,
         perform: @escaping (V5StageAction) -> Void) {
        self.relay = relay
        self.engine = relay.realtime
        self._state = state
        self.starting = starting
        self.perform = perform
    }

    var body: some View {
        let generation = relay.switchID
        let draft = Binding(get: { relay.voiceDraft }, set: { value in
            guard generation == relay.switchID, !relay.switching else { return }
            relay.saveVoiceDraft(value)
        })
        V5StageView(state: $state, draft: draft, snapshot: projection, perform: perform) {
            PetAnimRotationView(relay: relay, compact: true)
        }
    }

    private var projection: V5StageSnapshot {
        let phase = V5Voice(resumeRequested: relay.resumeRequested, paused: engine.isPaused,
                            connecting: starting || engine.connecting, active: engine.isActive,
                            ready: engine.ready && engine.captureReady, state: engine.state)
        let role = FeiyuRole.displayName(relay.roleID)
        var result = V5StageSnapshot(voice: phase, muted: engine.isMuted,
                                     busy: relay.switching || relay.isSubmitting || relay.sendingText, role: role,
                                     generation: relay.switchID)
        if relay.activeHost != nil {
            let workspaces = relay.v5WorkspaceLabels
            let active = workspaces[relay.activeWorkspaceID] ?? (relay.currentWorkspaceName.isEmpty ? "工作区" : relay.currentWorkspaceName)
            let workspace = state.browsingWorkspace ?? relay.activeWorkspaceID
            let session = relay.activeWorkspaceID.isEmpty ? "会话" : relay.v5SessionLabel()
            result.current = V5PickerCurrent(workspace: active, session: session)
            result.workspace = workspaces[workspace] ?? active
            result.session = workspace == relay.activeWorkspaceID ? session : "选会话"
            switch state.picker {
            case .workspace:
                result.choices = (relay.handshake?.workspaces ?? []).map {
                    V5Choice(id: $0.id, title: $0.name, detail: $0.exists ? "" : "目录缺失",
                             current: $0.id == relay.activeWorkspaceID, enabled: !result.busy && $0.exists)
                }
            case .session:
                result.choices = relay.sessions.map {
                    let current = relay.isCurrentSession($0)
                    return V5Choice(id: $0.id, title: $0.displayTitle,
                             detail: [$0.backend, $0.status].filter { !$0.isEmpty }.joined(separator: " · "),
                             current: current,
                             enabled: !result.busy && (current || relay.canSelect($0, in: workspace)),
                             workspaceName: workspaces[$0.workspaceId] ?? $0.workspaceName, updatedAt: $0.updatedAt,
                             isInCurrentWorkspace: !workspace.isEmpty && $0.workspaceId == workspace, session: $0)
                }
            case nil: break
            }
        }
        if relay.switching { result.status = "正在接入…"; return result }
        switch phase {
        case .connecting: result.status = "连接中…"
        case .paused: result.status = "收音已暂停，点麦克风继续"
        case .thinking: result.status = "正在想…"
        case .listening: result.status = engine.isMuted ? "已静音" : "正在听…"
        case .idle: result.status = relay.sendingText ? "正在等待回复…" : ""
        case .speaking: break
        }
        var lines = engine.transcript.suffix(2).map {
            V5Message(id: $0.id.uuidString, speaker: $0.isUser ? "我" : role, text: $0.text, user: $0.isUser)
        }
        if !engine.liveUserSubtitle.isEmpty {
            lines.append(V5Message(id: "live-user", speaker: "我", text: engine.liveUserSubtitle, user: true))
        }
        if !engine.liveAssistantSubtitle.isEmpty {
            lines.append(V5Message(id: "live-assistant", speaker: role, text: engine.liveAssistantSubtitle))
        }
        if lines.isEmpty, phase == .idle,
           let reply = relay.snapshot?.messages.last(where: { $0.role == "assistant" && !$0.text.isEmpty }) {
            lines.append(V5Message(id: reply.id, speaker: "电脑", text: reply.text, truncated: reply.truncated))
        }
        result.messages = Array(lines.suffix(2))
        return result
    }
}
