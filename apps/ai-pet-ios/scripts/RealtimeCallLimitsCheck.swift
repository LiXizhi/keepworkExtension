// Compile alongside Sources/AIPetCore/RealtimeCallLimits.swift. No audio, clock
// delays, authentication or network access are needed.
import Foundation

@main
enum RealtimeCallLimitsCheck {
    static func main() {
        var chat = RealtimeCallLimits(continuousChat: true, warnSecs: 120, pauseSecs: 180, maxMins: 30)
        precondition(chat.idleSilenceWarnSecs == 0 && chat.idleSilencePauseSecs == 0 && chat.maxSessionMins == 0)
        chat.captureChanged(paused: false, muted: false, at: 0)
        for second in stride(from: 0, through: 10_800, by: 5) {
            precondition(!chat.shouldRelease(at: TimeInterval(second)))
        }

        chat.captureChanged(paused: false, muted: true, at: 10_800)
        precondition(!chat.shouldRelease(at: 10_979.99))
        chat.captureChanged(paused: false, muted: false, at: 10_979.99)
        precondition(!chat.shouldRelease(at: 30_000))
        chat.captureChanged(paused: true, muted: false, at: 30_000)
        chat.captureChanged(paused: true, muted: true, at: 30_060)
        chat.captureChanged(paused: false, muted: true, at: 30_120)
        precondition(!chat.shouldRelease(at: 30_179))
        precondition(chat.shouldRelease(at: 30_180))

        var resumed = RealtimeCallLimits(continuousChat: true, warnSecs: 45, pauseSecs: 90, maxMins: 5)
        resumed.captureChanged(paused: false, muted: true, at: 0)
        precondition(resumed.shouldRelease(at: 90))
        resumed.captureChanged(paused: false, muted: false, at: 90)
        resumed.captureChanged(paused: true, muted: false, at: 200)
        precondition(!resumed.shouldRelease(at: 289) && resumed.shouldRelease(at: 290))

        var work = RealtimeCallLimits(continuousChat: false, warnSecs: 45, pauseSecs: 90, maxMins: 5)
        precondition(work.idleSilenceWarnSecs == 45 && work.idleSilencePauseSecs == 90 && work.maxSessionMins == 5)
        work.captureChanged(paused: false, muted: true, at: 0)
        precondition(!work.shouldRelease(at: 900), "Existing workspace limits are enforced by the Rust core")
        print("PASS ordinary chat for 3 hours, mute/pause release, unmute, initial mute and workspace limits")
    }
}
