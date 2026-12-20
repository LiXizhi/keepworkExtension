package com.keepwork.mobile;

import android.app.Activity;
import android.app.KeyguardManager;
import android.app.NotificationManager;
import android.content.Context;
import android.media.AudioManager;
import android.os.PowerManager;
import android.os.SystemClock;
import android.view.View;
import java.util.Calendar;
import static com.keepwork.mobile.DragonCuePolicy.Source;

/** Optional local reactions. No microphone, network, audio focus or volume changes. */
final class DragonLive {
    private static final DragonCuePolicy policy = new DragonCuePolicy();
    private final PetAnimView actor;
    private final Context context;
    private final DragonSound player;
    private CompanionSession session;
    private boolean panelQuiet, inConversation;
    private long idleSince = SystemClock.elapsedRealtime();

    DragonLive(PetAnimView actor) {
        this.actor = actor;
        context = actor.getContext();
        player = new DragonSound(context);
    }

    static int level(Context context) {
        return V5Placement.prefs(context).getInt(DragonCuePolicy.KEY, DragonCuePolicy.OCCASIONAL);
    }

    static int hour() { return Calendar.getInstance().get(Calendar.HOUR_OF_DAY); }

    private boolean voiceBusy() {
        return session == null || session.calling() || session.connecting || session.paused
                || session.muted || session.resumeRequested || VoiceSessionController.dragonAudible()
                || VoiceSessionService.isRunning() || PhoneScreenService.active() != null
                || VoiceArbiter.shared().activeMode() != VoiceArbiter.Mode.NONE;
    }

    void sync(CompanionSession next) {
        session = next;
        boolean busy = voiceBusy();
        if (inConversation && !busy) policy.afterVoice(SystemClock.elapsedRealtime());
        inConversation = busy;
        if (busy || next.switching || next.waitingForReply()) reset();
    }

    void quiet(boolean quiet) {
        if (quiet == panelQuiet) return;
        panelQuiet = quiet;
        reset();
    }

    void reset() {
        idleSince = SystemClock.elapsedRealtime();
        player.stop();
    }

    void stop() { player.stop(); }

    private boolean allowed(Source source) {
        if (panelQuiet || voiceBusy() || session.switching || session.waitingForReply()
                || !actor.isAttachedToWindow() || !actor.isShown() || actor.getWindowVisibility() != View.VISIBLE
                || actor.getWidth() == 0 || actor.getHeight() == 0
                || !DragonCuePolicy.enabled(level(context), source, hour())
                || V5Placement.prefs(context).getLong("focus-clock", 0) > System.currentTimeMillis())
            return false;
        // An overlay is deliberately FLAG_NOT_FOCUSABLE and never takes the foreground app's focus.
        if (context instanceof Activity ? !actor.hasWindowFocus() : V5Stage.visible()) return false;
        PowerManager power = context.getSystemService(PowerManager.class);
        KeyguardManager lock = context.getSystemService(KeyguardManager.class);
        AudioManager audio = context.getSystemService(AudioManager.class);
        NotificationManager notices = context.getSystemService(NotificationManager.class);
        return power != null && power.isInteractive() && lock != null && !lock.isKeyguardLocked()
                && audio != null && audio.getRingerMode() == AudioManager.RINGER_MODE_NORMAL
                && audio.getStreamVolume(AudioManager.STREAM_MUSIC) > 0 && notices != null
                && notices.getCurrentInterruptionFilter() == NotificationManager.INTERRUPTION_FILTER_ALL;
    }

    void start(String id, Source source) {
        if (!policy.accepts(id, source, level(context), hour(), SystemClock.elapsedRealtime(), idleSince)) return;
        player.play(id, () -> allowed(source),
                () -> policy.played(id, source, SystemClock.elapsedRealtime()),
                source == Source.AMBIENT ? .48f : .76f);
    }
}
