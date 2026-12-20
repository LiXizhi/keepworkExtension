package com.keepwork.mobile;

/**
 * Single mutual-exclusion owner between full-duplex cloud realtime voice calls
 * (`VoiceSessionService`, platform_credits, background/lock-screen capable) and
 * foreground local ASR dictation, task reply playback and trusted WebView capture.
 */
final class VoiceArbiter {
    enum Mode {
        NONE,
        WEB_CAPTURE,
        REALTIME_CALL,
        REPLY_PLAYBACK,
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
    private long acquisitionEpoch;
    private Runnable activeTeardown = null;
    // Android WebView grants are document-scoped, with no stream-ended callback.
    // Native capture waits for navigation to actually release the old document.
    private String webOwner;

    // A local animation cue is never an audio owner. It cannot interrupt a call,
    // change the dictation epoch, request focus, or prevent any real acquisition.
    private Runnable cue;

    boolean registerCue(Runnable cancel, boolean preview) {
        Runnable previous;
        synchronized (lock) {
            if (activeMode != Mode.NONE || webOwner != null || (cue != null && !preview)) return false;
            previous = cue;
            cue = cancel;
        }
        cancelCue(previous);
        return true;
    }

    void forgetCue(Runnable cancel) {
        synchronized (lock) {
            if (cue == cancel) cue = null;
        }
    }

    void quietCue() {
        Runnable previous;
        synchronized (lock) {
            previous = cue;
            cue = null;
        }
        cancelCue(previous);
    }

    private static void cancelCue(Runnable cancel) {
        if (cancel != null) try { cancel.run(); } catch (RuntimeException ignored) {}
    }

    boolean acquireWebCapture(String owner, Runnable stop) {
        Runnable interrupt = null;
        synchronized (lock) {
            if (activeMode == Mode.REPLY_PLAYBACK) interrupt = activeTeardown;
            else if (activeMode != Mode.NONE && !(activeMode == Mode.WEB_CAPTURE && owner.equals(webOwner))) return false;
            if (webOwner != null && !owner.equals(webOwner)) return false;
            acquisitionEpoch++;
            activeMode = Mode.WEB_CAPTURE;
            webOwner = activeOwnerId = owner;
            activeTeardown = stop;
        }
        quietCue();
        if (interrupt != null) interrupt.run();
        return true;
    }

    /** Playback holds no mic. Any explicit capture can preempt it, never vice versa. */
    boolean acquirePlayback(String owner, Runnable stop) {
        synchronized (lock) {
            if (webOwner != null || (activeMode != Mode.NONE &&
                    !(activeMode == Mode.DICTATION && owner.equals(activeOwnerId)))) return false;
            acquisitionEpoch++;
            activeMode = Mode.REPLY_PLAYBACK;
            activeOwnerId = owner;
            activeTeardown = stop;
        }
        quietCue();
        return true;
    }

    void stopPlayback() {
        Runnable stop;
        synchronized (lock) {
            stop = activeMode == Mode.REPLY_PLAYBACK ? activeTeardown : null;
        }
        if (stop != null) stop.run();
    }

    boolean webCaptureOutstanding() {
        synchronized (lock) {
            return webOwner != null;
        }
    }

    Mode activeMode() {
        synchronized (lock) {
            return activeMode;
        }
    }

    boolean isRealtimeCallActive() {
        return activeMode() == Mode.REALTIME_CALL;
    }

    boolean ownsRealtimeCall(String owner) {
        synchronized (lock) {
            return activeMode == Mode.REALTIME_CALL && owner != null && owner.equals(activeOwnerId);
        }
    }

    boolean isDictationActive() {
        return activeMode() == Mode.DICTATION;
    }

    // Release preserves a completed single utterance. Even a short-lived takeover
    // between two countdown ticks must invalidate that utterance.
    long acquisitionEpoch() {
        synchronized (lock) { return acquisitionEpoch; }
    }

    long dictationEpoch(String owner) {
        synchronized (lock) {
            return activeMode == Mode.DICTATION && owner != null && owner.equals(activeOwnerId)
                    ? acquisitionEpoch : -1;
        }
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
            acquisitionEpoch++;
            activeMode = Mode.REALTIME_CALL;
            activeOwnerId = ownerId;
            activeTeardown = onPauseForDictation;
        }
        quietCue();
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
            } else if ((activeMode == Mode.DICTATION || activeMode == Mode.WEB_CAPTURE || activeMode == Mode.REPLY_PLAYBACK)
                    && !ownerId.equals(activeOwnerId)) {
                previousTeardown = activeTeardown;
                stoppedPrevious = true;
            }
            acquisitionEpoch++;
            activeMode = Mode.DICTATION;
            activeOwnerId = ownerId;
            activeTeardown = onStopForRealtimeCall;
        }
        quietCue();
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
            if (mode == Mode.WEB_CAPTURE && ownerId != null && ownerId.equals(webOwner)) webOwner = null;
            if (activeMode == mode && ownerId != null && ownerId.equals(activeOwnerId)) {
                activeMode = Mode.NONE;
                activeOwnerId = null;
                activeTeardown = null;
            }
        }
    }
}
