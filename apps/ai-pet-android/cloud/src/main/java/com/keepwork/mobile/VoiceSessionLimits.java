package com.keepwork.mobile;

/** Per-call limits shared by the Rust core and the Android service watchdog. */
final class VoiceSessionLimits {
    // All companion calls use the same policy, independent of desktop context consent.
    // The core restores the brand timers if any of the three zeros is omitted.
    final int idleSilenceWarnSecs = 0, idleSilencePauseSecs = 0, maxSessionMins = 0;
    private static final long RENEWAL_INTERVAL_MS = 5 * 60_000L;
    private static final long QUIET_SEGMENT_MS = 9 * 60_000L + 30_000L;
    private final long inactiveLimitMs;
    private long inactiveSince = -1;
    private long nextRenewal;
    private long lastInteraction;

    VoiceSessionLimits(int pauseSecs) {
        inactiveLimitMs = pauseSecs * 1000L;
    }

    static boolean silenceExpiry(String type, Object code) {
        return "error".equals(type) && ("45000003".equals(code)
                || Integer.valueOf(45000003).equals(code) || Long.valueOf(45000003).equals(code));
    }

    void interaction(long now) { lastInteraction = now; }

    // Leave 30 seconds before the provider's idle close. Only renew a healthy
    // stream, and never split a phrase while waiting for its transcription.
    boolean quietSegmentDue(long now, long lastSignal, long lastSent) {
        return inactiveSince < 0 && now >= nextRenewal && now - lastInteraction >= QUIET_SEGMENT_MS
                && now - lastSignal >= 5000 && lastSent > 0 && now - lastSent < 2000;
    }

    // The provider expires a segment after ten minutes without interaction.
    // A repeated error during startup must never cause a retry loop.
    boolean allowRenewal(long now, boolean ready, boolean captured) {
        if (!ready || !captured || inactiveSince >= 0 || now < nextRenewal) return false;
        nextRenewal = now + RENEWAL_INTERVAL_MS;
        return true;
    }

    // Continuous chat may wait through any natural silence. Once capture is
    // explicitly muted or interrupted, keep the existing idle release deadline.
    void captureState(boolean paused, boolean muted, long now) {
        if (!paused && !muted) inactiveSince = -1;
        else if (inactiveSince < 0) inactiveSince = now;
    }

    boolean inactiveExpired(long now) {
        return inactiveLimitMs > 0 && inactiveSince >= 0 && now - inactiveSince >= inactiveLimitMs;
    }
}
