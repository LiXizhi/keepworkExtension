package com.keepwork.mobile;

/**
 * Single mutual-exclusion owner between full-duplex cloud realtime voice calls
 * (`VoiceSessionService`, platform_credits, background/lock-screen capable) and
 * foreground local ASR dictation (`VoiceSessionController`, local_cli, zero cloud voice fee).
 */
final class VoiceArbiter {
    enum Mode {
        NONE,
        REALTIME_CALL,
        DICTATION
    }

    enum Result {
        GRANTED,
        GRANTED_STOPPED_PREVIOUS,
        BLOCKED_BY_REALTIME_CALL
    }

    private static final VoiceArbiter SHARED = new VoiceArbiter();

    static VoiceArbiter shared() {
        return SHARED;
    }

    private final Object lock = new Object();
    private Mode activeMode = Mode.NONE;
    private String activeOwnerId = null;
    private Runnable activeTeardown = null;

    Mode activeMode() {
        synchronized (lock) {
            return activeMode;
        }
    }

    boolean isRealtimeCallActive() {
        return activeMode() == Mode.REALTIME_CALL;
    }

    boolean isDictationActive() {
        return activeMode() == Mode.DICTATION;
    }

    /**
     * Grants microphone authority to a realtime call, cleanly tearing down any
     * active foreground dictation session first.
     */
    Result acquireRealtimeCall(String ownerId, Runnable onPauseForDictation) {
        Runnable previousTeardown = null;
        boolean stoppedPrevious = false;
        synchronized (lock) {
            if (activeMode != Mode.NONE && !ownerId.equals(activeOwnerId)) {
                previousTeardown = activeTeardown;
                stoppedPrevious = true;
            }
            activeMode = Mode.REALTIME_CALL;
            activeOwnerId = ownerId;
            activeTeardown = onPauseForDictation;
        }
        if (previousTeardown != null) {
            try {
                previousTeardown.run();
            } catch (Exception ignored) {
            }
        }
        return stoppedPrevious ? Result.GRANTED_STOPPED_PREVIOUS : Result.GRANTED;
    }

    /**
     * Grants microphone authority to foreground local dictation. When a realtime call
     * is active, refuses by default unless `pauseRealtimeIfActive` is true.
     */
    Result acquireDictation(String ownerId, boolean pauseRealtimeIfActive, Runnable onStopForRealtimeCall) {
        Runnable previousTeardown = null;
        boolean stoppedPrevious = false;
        synchronized (lock) {
            if (activeMode == Mode.REALTIME_CALL) {
                if (!pauseRealtimeIfActive) {
                    return Result.BLOCKED_BY_REALTIME_CALL;
                }
                previousTeardown = activeTeardown;
                stoppedPrevious = true;
            } else if (activeMode == Mode.DICTATION && !ownerId.equals(activeOwnerId)) {
                previousTeardown = activeTeardown;
                stoppedPrevious = true;
            }
            activeMode = Mode.DICTATION;
            activeOwnerId = ownerId;
            activeTeardown = onStopForRealtimeCall;
        }
        if (previousTeardown != null) {
            try {
                previousTeardown.run();
            } catch (Exception ignored) {
            }
        }
        return stoppedPrevious ? Result.GRANTED_STOPPED_PREVIOUS : Result.GRANTED;
    }

    /** Releases ownership only when both mode and ownerId match the current holder. */
    void release(Mode mode, String ownerId) {
        synchronized (lock) {
            if (activeMode == mode && ownerId != null && ownerId.equals(activeOwnerId)) {
                activeMode = Mode.NONE;
                activeOwnerId = null;
                activeTeardown = null;
            }
        }
    }
}
