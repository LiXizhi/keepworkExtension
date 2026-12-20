package com.keepwork.mobile;

import java.io.Closeable;
import java.io.FileDescriptor;
import java.io.IOException;
import java.util.Comparator;
import java.util.PriorityQueue;

/** Host regression for DragonSound. Only Android dependencies and time are simulated. */
final class DragonSoundTest {
    private final Context context = new Context();
    private final DragonSound sound = new DragonSound(context);
    private final AudioManager audio = context.audio;

    private static void check(boolean ok, String why) {
        if (!ok) throw new AssertionError(why + " at " + SystemClock.now + " ms");
    }

    // DragonPreview stops the previous sound before handing off to the next WebP.
    private MediaPlayer select(String id) {
        sound.stop();
        MediaPlayer previous = MediaPlayer.latest;
        sound.play(id);
        check(MediaPlayer.latest != previous, "missing new player for " + id);
        return MediaPlayer.latest;
    }

    private void quiet(String reason) {
        check(MediaPlayer.active == null && MediaPlayer.latest.released, reason + " leaked player");
        check(Handler.pending.isEmpty(), reason + " leaked timer");
    }

    private void releasePlaying() {
        MediaPlayer first = select("first");
        first.ready();
        check(first.startedAt == SystemClock.now, "uncontested play must be immediate");
        Handler.advance(20);
        sound.stop();
        quiet("stopped first cue");
        audio.busy = true; // AudioManager still sees the just-released stream.
    }

    private MediaPlayer waiting(int elapsed) {
        releasePlaying();
        Handler.advance(elapsed / 2);
        MediaPlayer next = select("next");
        Handler.advance(elapsed - elapsed / 2);
        next.ready();
        check(next.startedAt < 0, "played over active music");
        return next;
    }

    private void recovers(int elapsed, int wait) {
        MediaPlayer next = waiting(elapsed);
        long preparedAt = SystemClock.now;
        int checks = audio.checks;
        Handler.advance(wait - 1);
        check(next.startedAt < 0 && audio.checks - checks == (wait - 1) / 30,
                "expected a music check every 30 ms without starting");
        audio.busy = false;
        Handler.advance(1);
        check(next.startedAt == preparedAt + wait,
                "lost final cue prepared " + elapsed + " ms after release, expected retry after " + wait + " ms");
        Handler.advance(350);
        check(MediaPlayer.active == next, "ended the replacement early");
        sound.stop();
        quiet("replacement");
    }

    private void externalMusic() {
        MediaPlayer next = select("first");
        audio.busy = true;
        next.ready();
        quiet("first cue must yield immediately to external music");
        audio.busy = false;
        Handler.advance(500);
        check(next.startedAt < 0, "resurrected first cue when music ended");
    }

    private void expires(int elapsed, boolean blockedLooper) {
        MediaPlayer next = waiting(elapsed);
        int budget = Math.min(120, 240 - elapsed);
        if (blockedLooper) {
            // A scheduled check is dispatched late. Wall time, not the number of polls, bounds it.
            SystemClock.now += budget + 1;
        } else {
            Handler.advance(budget);
            quiet("still busy at deadline");
        }
        audio.busy = false;
        Handler.advance(500);
        check(next.startedAt < 0, "started after the " + budget + " ms retry budget");
        quiet("expired retry");
    }

    private void interruptedPrepare(boolean stillRecent) {
        releasePlaying();
        MediaPlayer stale = select("next");
        Handler.advance(stillRecent ? 50 : 210);
        sound.stop(); // never prepared, never audible
        Handler.advance(10);
        sound.stop(); // empty stops must neither extend nor erase the last real release
        Handler.advance(stillRecent ? 14 : 21);
        MediaPlayer last = select("last");
        stale.ready(); // an old async callback may arrive after release
        last.ready();
        audio.busy = false;
        Handler.advance(120);
        check((last.startedAt >= 0) == stillRecent, "unstarted cue changed the release window");
        sound.stop();
        quiet("interrupted prepare");
    }

    private void replaced() {
        MediaPlayer stale = waiting(74);
        Handler.advance(10);
        MediaPlayer last = select("last");
        check(Handler.pending.isEmpty(), "switch failed to cancel pending retry");
        audio.busy = false;
        Handler.advance(40);
        check(stale.startedAt < 0 && stale.released && last.startedAt < 0, "stale retry crossed a switch");
        last.ready();
        stale.complete();
        check(MediaPlayer.active == last, "old completion stopped the new cue");
        last.complete();
        quiet("completion");
    }

    private void cancelled(String event, Runnable interrupt, Runnable reset) {
        MediaPlayer next = waiting(74);
        Handler.advance(15);
        interrupt.run();
        audio.busy = false;
        Handler.advance(15);
        quiet(event);
        reset.run();
        Handler.advance(300);
        check(next.startedAt < 0, event + " replayed stale sound");
    }

    private void duringPlayback() {
        MediaPlayer audible = select("first");
        audible.ready();
        check(MediaPlayer.active == audible, "missing active cue");
        audio.mode = AudioManager.MODE_RINGTONE;
        Handler.advance(150);
        quiet("incoming call during a playing cue");
        audio.mode = AudioManager.MODE_NORMAL;
    }

    private void personalPreview() {
        int[] ended = {0};
        Runnable finish = () -> ++ended[0];
        check(context.resources.opens == 0, "ordinary effects accessed the personal voice");
        // Explicit playback of the local voice sample works even with motion disabled.
        ValueAnimator.enabled = false;
        sound.demo(finish);
        MediaPlayer sample = MediaPlayer.latest;
        sample.ready();
        check(sound.demoPlaying() && MediaPlayer.active == sample && context.resources.opens == 1,
                "missing local personal preview");
        sample.complete();
        sound.stop();
        check(!sound.demoPlaying() && ended[0] == 0, "preview callback ran in the player callback");
        Handler.advance(1);
        check(ended[0] == 1, "preview should finish exactly once");
        quiet("preview completion");
        ValueAnimator.enabled = true;

        sound.demo(finish);
        MediaPlayer interrupted = MediaPlayer.latest;
        interrupted.ready();
        VoiceSessionService.running = true;
        Handler.advance(151);
        interrupted.complete();
        VoiceSessionService.running = false;
        check(!sound.demoPlaying() && ended[0] == 2, "call did not interrupt preview");
        quiet("preview interrupted by call");

        PhoneScreenService.sharing = true;
        sound.demo(finish);
        Handler.advance(1);
        PhoneScreenService.sharing = false;
        check(context.resources.opens == 2 && ended[0] == 3, "started a preview while sharing");
        quiet("preview blocked by screen sharing");

        context.resources.unavailable = true;
        sound.demo(finish);
        Handler.advance(1);
        check(!sound.demoPlaying() && ended[0] == 4, "unavailable preview stuck in playback");
        quiet("missing preview");
    }

    private void cases() {
        externalMusic();
        MediaPlayer failed = select("next");
        failed.failOnStart = true;
        failed.ready();
        quiet("failed start");
        externalMusic(); // failed start must not create a self-playback window
        recovers(74, 30);
        recovers(125, 90);
        recovers(74, 120); // exact limit from ready
        recovers(125, 115); // 30 + 30 + 30 + 25 reaches 240 ms from release
        expires(74, false);
        expires(125, false);
        expires(74, true);
        expires(185, true);
        interruptedPrepare(true);
        interruptedPrepare(false);
        replaced();
        // DragonPreview routes toggle-off, dismiss and window focus loss to this same stop().
        cancelled("mute/dismiss/loss of focus", sound::stop, () -> {});
        cancelled("incoming call", () -> audio.mode = AudioManager.MODE_RINGTONE,
                () -> audio.mode = AudioManager.MODE_NORMAL);
        cancelled("voice session", () -> VoiceSessionService.running = true, () -> VoiceSessionService.running = false);
        cancelled("screen sharing", () -> PhoneScreenService.sharing = true, () -> PhoneScreenService.sharing = false);
        cancelled("disabled animation", () -> ValueAnimator.enabled = false, () -> ValueAnimator.enabled = true);
        cancelled("audio service error", () -> audio.unavailable = true, () -> audio.unavailable = false);
        duringPlayback();
        personalPreview();
        System.out.println("PASS dragon sound: rapid replacement at 74/125 ms, 30 ms polls, 120/240 ms limits,"
                + " stale callbacks, external media, stop, calls, voice, sharing, disabled animation and personal preview");
    }

    public static void main(String[] args) {
        new DragonSoundTest().cases();
    }
}

class SystemClock {
    static long now = 10000;
    static long uptimeMillis() { return now; }
    static long elapsedRealtime() { return now; }
}

class Looper { static Looper myLooper() { return null; } static Looper getMainLooper() { return null; } }

class Handler {
    static final class Task {
        final long due;
        final Runnable action;
        Task(Runnable action, long delay) { this.action = action; due = SystemClock.now + delay; }
    }
    static final PriorityQueue<Task> pending = new PriorityQueue<>(Comparator.comparingLong(t -> t.due));
    Handler(Looper main) {}
    boolean post(Runnable callback) { return postDelayed(callback, 1); }
    boolean postDelayed(Runnable action, long delay) {
        if (delay <= 0) throw new AssertionError("unexpected nonpositive delay " + delay);
        return pending.add(new Task(action, delay));
    }
    void removeCallbacks(Runnable action) { pending.removeIf(t -> t.action == action); }
    static void advance(long ms) {
        long target = SystemClock.now + ms;
        while (!pending.isEmpty() && pending.peek().due <= target) {
            Task next = pending.remove();
            SystemClock.now = Math.max(next.due, SystemClock.now);
            next.action.run();
        }
        SystemClock.now = target;
    }
}

class ValueAnimator {
    static boolean enabled = true;
    static boolean areAnimatorsEnabled() { return enabled; }
}
class VoiceSessionService {
    static boolean running;
    static boolean isRunning() { return running; }
}
class PhoneScreenService {
    static boolean sharing;
    static PhoneScreenService active() { return sharing ? new PhoneScreenService() : null; }
    boolean reviewing() { return sharing; }
}
class AudioManager {
    static final int MODE_NORMAL = 0, MODE_RINGTONE = 1;
    int mode = MODE_NORMAL, checks;
    boolean busy, unavailable;
    static final int RINGER_MODE_NORMAL = 2, STREAM_MUSIC = 3;
    int ringer = 2, media = 7;
    int getRingerMode() { return ringer; }
    int getStreamVolume(int stream) { return media; }
    int getMode() { return mode; }
    boolean isMusicActive() {
        checks++;
        if (unavailable) throw new IllegalStateException("audio unavailable");
        return busy || MediaPlayer.active != null;
    }
}
class Context {
    final AudioManager audio = new AudioManager();
    final Resources resources = new Resources();
    Resources getResources() { return resources; }
    AssetManager getAssets() { return new AssetManager(); }
    final PowerManager power = new PowerManager();
    final KeyguardManager lock = new KeyguardManager();
    final NotificationManager notices = new NotificationManager();
    <T> T getSystemService(Class<T> service) {
        if (service == KeyguardManager.class) return service.cast(lock);
        if (service == NotificationManager.class) return service.cast(notices);
        if (service == PowerManager.class) return service.cast(power);
        return service.cast(audio);
    }
}
class BuildConfig {
    static final int PERSONAL_PREVIEW = 101;
}
class Resources {
    int opens;
    boolean unavailable;
    AssetFileDescriptor openRawResourceFd(int id) {
        if (id != BuildConfig.PERSONAL_PREVIEW) throw new AssertionError("unexpected raw resource");
        if (unavailable) throw new IllegalStateException("missing preview");
        ++opens;
        return new AssetFileDescriptor();
    }
}
class AssetManager {
    java.io.InputStream open(String name) throws IOException { throw new IOException(name); }
    String[] list(String folder) throws IOException { return new String[]{"first.mp3", "next.mp3", "last.mp3"}; }
    AssetFileDescriptor openFd(String name) throws IOException { return new AssetFileDescriptor(); }
}
class AssetFileDescriptor implements Closeable {
    FileDescriptor getFileDescriptor() { return null; }
    long getStartOffset() { return 0; }
    long getLength() { return 100; }
    public void close() {}
}
class AudioAttributes {
    static final int USAGE_MEDIA = 1, CONTENT_TYPE_SONIFICATION = 4;
    static class Builder {
        Builder setUsage(int usage) { return this; }
        Builder setContentType(int type) { return this; }
        AudioAttributes build() { return new AudioAttributes(); }
    }
}
class MediaPlayer {
    interface OnPreparedListener { void onPrepared(MediaPlayer ready); }
    interface OnCompletionListener { void onCompletion(MediaPlayer done); }
    interface OnErrorListener { boolean onError(MediaPlayer failed, int what, int extra); }
    static MediaPlayer active, latest;
    private OnPreparedListener prepared;
    private OnCompletionListener completion;
    long startedAt = -1;
    boolean released, failOnStart;
    MediaPlayer() { latest = this; }
    float volume;
    void setVolume(float left, float right) { volume = left; }
    void setAudioAttributes(AudioAttributes attributes) {}
    void setDataSource(FileDescriptor fd, long offset, long length) throws IOException {}
    void setOnPreparedListener(OnPreparedListener listener) { prepared = listener; }
    void setOnCompletionListener(OnCompletionListener listener) { completion = listener; }
    void setOnErrorListener(OnErrorListener listener) {}
    void prepareAsync() {}
    void ready() { prepared.onPrepared(this); }
    void complete() { completion.onCompletion(this); }
    void start() {
        if (released || active != null || startedAt >= 0) throw new AssertionError("stale, overlapping or duplicate start");
        if (failOnStart) throw new IllegalStateException("simulated start failure");
        startedAt = SystemClock.now;
        active = this;
    }
    void release() {
        if (released) throw new AssertionError("duplicate release");
        released = true;
        if (active == this) active = null;
    }
}
