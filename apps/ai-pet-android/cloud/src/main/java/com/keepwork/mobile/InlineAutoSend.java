package com.keepwork.mobile;

import android.app.KeyguardManager;
import android.content.Context;
import android.media.AudioManager;
import android.os.PowerManager;

/** The countdown and “send now” compete for one immutable selection and text. */
final class InlineAutoSend {
    private long epoch;
    private String key, policy, payload;

    static boolean allowed(boolean autoSend, boolean targetChecks, boolean blocked) {
        return autoSend && targetChecks && !blocked;
    }

    static boolean canContinue(Context context, VoiceSessionController.State state) {
        PowerManager power = context.getSystemService(PowerManager.class);
        KeyguardManager keyguard = context.getSystemService(KeyguardManager.class);
        AudioManager audio = context.getSystemService(AudioManager.class);
        if (power == null || keyguard == null || audio == null) return false;
        return canContinue(deviceReady(power.isInteractive(), keyguard.isDeviceLocked(), audio.getMode()),
                state, VoiceArbiter.shared());
    }

    static boolean deviceReady(boolean interactive, boolean locked, int audioMode) {
        // Require normal audio, including on newer platforms with redirected call modes.
        return interactive && !locked && audioMode == AudioManager.MODE_NORMAL;
    }

    // A successful single utterance releases the mic before the countdown starts.
    // Callers also check their own controller's acquisition epoch, including in IDLE.
    static boolean canContinue(boolean deviceReady, VoiceSessionController.State state, VoiceArbiter arbiter) {
        if (!deviceReady || arbiter.webCaptureOutstanding()) return false;
        VoiceArbiter.Mode mode = arbiter.activeMode();
        return (state == VoiceSessionController.State.LISTENING && mode == VoiceArbiter.Mode.DICTATION)
                || (state == VoiceSessionController.State.IDLE && mode == VoiceArbiter.Mode.NONE);
    }

    void arm(long epoch, String key, String policy, String payload) {
        this.epoch = epoch;
        this.key = key;
        this.policy = policy;
        this.payload = payload;
    }

    void cancel() { key = policy = payload = null; }
    boolean pending() { return payload != null; }

    boolean matches(long epoch, String key, String policy, String draft) {
        return pending() && this.epoch == epoch && this.key.equals(key)
                && this.policy.equals(policy) && payload.equals(draft);
    }

    String take(boolean ready, long epoch, String key, String policy, String draft) {
        String text = ready && matches(epoch, key, policy, draft) ? payload : null;
        cancel();
        return text;
    }
}
