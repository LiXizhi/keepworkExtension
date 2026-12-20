package com.keepwork.mobile;

/** Per-call limits shared by the Rust core and the Android service watchdog. */
final class VoiceSessionLimits {
    final int idleSilenceWarnSecs, idleSilencePauseSecs, maxSessionMins;
    private final boolean continuousChat;
    private final long inactiveLimitMs;
    private long inactiveSince = -1;

    VoiceSessionLimits(boolean continuousChat, int warnSecs, int pauseSecs, int maxMins) {
        this.continuousChat = continuousChat;
        // The core treats zero as unlimited. Omitting a value restores its default timer.
        idleSilenceWarnSecs = continuousChat ? 0 : warnSecs;
        idleSilencePauseSecs = continuousChat ? 0 : pauseSecs;
        maxSessionMins = continuousChat ? 0 : maxMins;
        inactiveLimitMs = pauseSecs * 1000L;
    }

    boolean sessionExpired(long elapsedMs) {
        return maxSessionMins > 0 && elapsedMs >= maxSessionMins * 60_000L;
    }

    // Continuous chat may wait through any natural silence. Once capture is
    // explicitly muted or interrupted, keep the existing idle release deadline.
    void captureState(boolean paused, boolean muted, long now) {
        if (!paused && !(continuousChat && muted)) inactiveSince = -1;
        else if (inactiveSince < 0) inactiveSince = now;
    }

    boolean inactiveExpired(long now) {
        return inactiveLimitMs > 0 && inactiveSince >= 0 && now - inactiveSince >= inactiveLimitMs;
    }
}
