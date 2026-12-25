import Foundation

/// Per-call limits for the shared realtime engine. Ordinary chat can wait for
/// speech indefinitely, but a muted or paused call must still release its ticket.
public struct RealtimeCallLimits: Sendable {
    public let idleSilenceWarnSecs: Int
    public let idleSilencePauseSecs: Int
    public let maxSessionMins: Int

    private let inactiveTimeout: TimeInterval?
    private var inactiveSince: TimeInterval?

    public init(continuousChat: Bool, warnSecs: Int, pauseSecs: Int, maxMins: Int) {
        // The Rust core reads zero as unlimited. Omitting a key restores its default.
        idleSilenceWarnSecs = continuousChat ? 0 : warnSecs
        idleSilencePauseSecs = continuousChat ? 0 : pauseSecs
        maxSessionMins = continuousChat ? 0 : maxMins
        // Authorized workspace calls keep their existing Rust billing timers.
        inactiveTimeout = continuousChat && pauseSecs > 0 ? TimeInterval(pauseSecs) : nil
    }

    public mutating func captureChanged(paused: Bool, muted: Bool, at uptime: TimeInterval) {
        if paused || muted {
            // Switching between mute and pause does not buy another timeout.
            if inactiveSince == nil { inactiveSince = uptime }
        } else {
            inactiveSince = nil
        }
    }

    public func shouldRelease(at uptime: TimeInterval) -> Bool {
        guard let inactiveSince, let inactiveTimeout else { return false }
        return uptime - inactiveSince >= inactiveTimeout
    }
}
