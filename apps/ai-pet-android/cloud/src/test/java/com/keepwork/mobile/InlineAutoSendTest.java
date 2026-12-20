package com.keepwork.mobile;

import android.media.AudioManager;
import com.keepwork.mobile.VoiceSessionController.State;

/** Standalone JVM test. Use cloud's compiled classes and the SDK android.jar. */
public final class InlineAutoSendTest {
    private static final String DRAFT = "核对预算\n保留原文";

    private static void check(boolean ok, String message) {
        if (!ok) throw new AssertionError(message);
    }

    private static InlineAutoSend countdown() {
        InlineAutoSend send = new InlineAutoSend();
        send.arm(3, "workspace-A", "on-request", DRAFT);
        return send;
    }

    private static String fire(InlineAutoSend send) {
        return send.take(true, 3, "workspace-A", "on-request", DRAFT);
    }

    private static void rejected(boolean ready, long epoch, String owner, String policy, String draft) {
        InlineAutoSend send = countdown();
        check(send.take(ready, epoch, owner, policy, draft) == null, "sent stale task");
        check(!send.pending() && fire(send) == null, "stale countdown revived");
    }

    private static void deviceInterruptions() {
        check(InlineAutoSend.deviceReady(true, false, AudioManager.MODE_NORMAL), "unlocked and idle");
        check(!InlineAutoSend.deviceReady(false, false, AudioManager.MODE_NORMAL), "screen off");
        rejected(InlineAutoSend.deviceReady(true, true, AudioManager.MODE_NORMAL),
                3, "workspace-A", "on-request", DRAFT);
        for (int mode : new int[] { AudioManager.MODE_RINGTONE, AudioManager.MODE_IN_CALL,
                AudioManager.MODE_IN_COMMUNICATION, AudioManager.MODE_CALL_SCREENING,
                AudioManager.MODE_CALL_REDIRECT, AudioManager.MODE_COMMUNICATION_REDIRECT }) {
            rejected(InlineAutoSend.deviceReady(true, false, mode), 3, "workspace-A", "on-request", DRAFT);
        }
    }

    private static void interruptions() {
        VoiceArbiter arbiter = new VoiceArbiter();
        arbiter.acquireDictation("overlay", false, null);
        long epoch = arbiter.dictationEpoch("overlay");
        check(epoch >= 0 && InlineAutoSend.canContinue(true, State.LISTENING, arbiter), "continuous");
        check(!InlineAutoSend.canContinue(true, State.IDLE, arbiter), "idle before release");
        for (State state : State.values()) {
            rejected(InlineAutoSend.canContinue(false, state, arbiter), 3, "workspace-A", "on-request", DRAFT);
            if (state != State.LISTENING) {
                rejected(InlineAutoSend.canContinue(true, state, arbiter), 3, "workspace-A", "on-request", DRAFT);
            }
        }

        arbiter.release(VoiceArbiter.Mode.DICTATION, "overlay");
        check(arbiter.acquisitionEpoch() == epoch && InlineAutoSend.canContinue(true, State.IDLE, arbiter),
                "single utterance lost on normal release");
        check(!InlineAutoSend.canContinue(false, State.IDLE, arbiter), "screen off after single utterance");
        check(!InlineAutoSend.canContinue(true, State.LISTENING, arbiter), "listener no longer owns mic");
        for (State state : new State[] { State.PAUSED, State.UNAVAILABLE, State.SPEAKING }) {
            rejected(InlineAutoSend.canContinue(true, state, arbiter), 3, "workspace-A", "on-request", DRAFT);
        }

        arbiter.acquireRealtimeCall("call", null);
        check(!InlineAutoSend.canContinue(true, State.LISTENING, arbiter), "call replaces listener");
        check(!InlineAutoSend.canContinue(true, State.IDLE, arbiter), "call during single countdown");
        arbiter.release(VoiceArbiter.Mode.REALTIME_CALL, "call");
        check(arbiter.acquisitionEpoch() != epoch, "short call hid takeover between ticks");

        arbiter.acquireDictation("overlay", false, null);
        long live = arbiter.dictationEpoch("overlay");
        arbiter.acquireDictation("fullscreen", false, null);
        check(live >= 0 && arbiter.dictationEpoch("overlay") != live, "same-mode takeover");
        arbiter.release(VoiceArbiter.Mode.DICTATION, "fullscreen");
        check(arbiter.acquireWebCapture("web", null), "web capture setup");
        check(!InlineAutoSend.canContinue(true, State.IDLE, arbiter), "web capture active");
        arbiter.acquireDictation("overlay", false, null);
        check(!InlineAutoSend.canContinue(true, State.LISTENING, arbiter), "unreleased web document");
    }

    public static void main(String[] args) {
        deviceInterruptions();
        interruptions();
        check(!InlineAutoSend.allowed(true, false, false), "legacy peer without target checks");
        check(!InlineAutoSend.allowed(false, true, false), "no opt-in");
        check(!InlineAutoSend.allowed(true, true, true), "busy, unverified or unknown receipt");
        check(InlineAutoSend.allowed(true, true, false), "valid auto-send");
        rejected(InlineAutoSend.allowed(true, false, false), 3, "workspace-A", "on-request", DRAFT);
        rejected(false, 3, "workspace-A", "on-request", DRAFT);
        rejected(true, 4, "workspace-A", "on-request", DRAFT);
        rejected(true, 3, "workspace-B", "on-request", DRAFT);
        rejected(true, 3, "workspace-A", "default", DRAFT);
        rejected(true, 3, "workspace-A", "on-request", DRAFT + "（已编辑）");

        InlineAutoSend cancelled = countdown();
        cancelled.cancel();
        check(fire(cancelled) == null, "manual cancel did not revoke send now");
        InlineAutoSend once = countdown();
        check(DRAFT.equals(fire(once)), "first action did not receive the complete draft");
        check(fire(once) == null, "timer and send now both sent");
        check(!once.pending(), "submission rejection must not rearm");
        System.out.println("Inline auto-send interruptions, capability, ownership, draft edits and single-use checks passed");
    }
}
