import ActivityKit
import Foundation
import AIPetCore

/// Companion, standby, and privacy-safe remote-agent Live Activity attributes.
/// Never include raw chat transcripts, credentials, command arguments, or disk paths.
struct PetActivityAttributes: ActivityAttributes {
    enum Kind: String, Codable, Hashable, Sendable {
        case companion
        case standby
        case remoteTask
    }

    struct ContentState: Codable, Hashable, Sendable {
        var startedAt: Date
        var endsAt: Date
        var ended: Bool
        var phase: RemoteTaskPhase
        var roleName: String
        var backendLabel: String
        var workspaceName: String
        var statusHeadline: String
        var actionSlug: String
        var pendingApprovalCount: Int

        init(startedAt: Date, endsAt: Date, ended: Bool,
             phase: RemoteTaskPhase = .idle, roleName: String = "小伴",
             backendLabel: String = "", workspaceName: String = "",
             statusHeadline: String = "", actionSlug: String = "",
             pendingApprovalCount: Int = 0) {
            self.startedAt = startedAt
            self.endsAt = endsAt
            self.ended = ended
            self.phase = phase
            self.roleName = roleName
            self.backendLabel = backendLabel
            self.workspaceName = workspaceName
            self.statusHeadline = statusHeadline
            self.actionSlug = actionSlug
            self.pendingApprovalCount = pendingApprovalCount
        }

        static func from(_ projection: RemoteActivityProjection) -> ContentState {
            ContentState(
                startedAt: projection.startedAt,
                endsAt: projection.endsAt,
                ended: projection.ended,
                phase: projection.phase,
                roleName: projection.roleName,
                backendLabel: projection.backendLabel,
                workspaceName: projection.workspaceName,
                statusHeadline: projection.statusHeadline,
                actionSlug: projection.actionSlug,
                pendingApprovalCount: projection.pendingApprovalCount
            )
        }
    }

    let petID: String
    let sessionID: String
    let kind: Kind

    init(petID: String, sessionID: String, kind: Kind? = nil) {
        self.petID = petID
        self.sessionID = sessionID
        self.kind = kind ?? (petID == "standby" ? .standby : .companion)
    }

    var isStandby: Bool { kind == .standby || petID == "standby" }
    var isRemoteTask: Bool { kind == .remoteTask }

    static let standbyURL = URL(string: "keepwork-extension://standby-chat")!
    // Fixed local links; never embed account tokens or conversation secrets in URLs.
    static let chatURL = URL(string: "keepwork-extension://chat")!
    static let remoteTaskURL = URL(string: "keepwork-extension://remote-task")!
    static let approvalURL = URL(string: "keepwork-extension://remote-approval")!
}
