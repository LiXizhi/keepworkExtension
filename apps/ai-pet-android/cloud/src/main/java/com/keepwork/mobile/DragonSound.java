package com.keepwork.mobile;

import android.animation.ValueAnimator;
import android.content.Context;
import android.content.res.AssetFileDescriptor;
import android.content.res.AssetManager;
import android.content.res.Resources;
import android.media.AudioAttributes;
import android.media.AudioManager;
import android.media.MediaPlayer;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import java.io.IOException;
import java.util.HashSet;
import java.util.Set;
import java.util.function.BooleanSupplier;

/** Plays one local action cue, always subordinate to speech and capture. */
final class DragonSound {
    private static final String FOLDER = "dragon-sound";
    private final AssetManager assets;
    private final Resources resources;
    private Runnable onEnd;
    private final AudioManager audio;
    private final Set<String> tracks = new HashSet<>();
    private final Handler main = new Handler(Looper.getMainLooper());
    private MediaPlayer current;
    private boolean started;
    private long lastPlaybackEnd = -1;
    private Runnable recheck;
    private Runnable cancelCue, onStart;
    private BooleanSupplier liveAllowed;

    DragonSound(Context context) {
        resources = context.getResources();
        assets = context.getAssets();
        audio = context.getSystemService(AudioManager.class);
        try {
            String[] names = assets.list(FOLDER);
            if (names != null) for (String name : names) {
                if (name.endsWith(".mp3")) tracks.add(name);
            }
        } catch (IOException ignored) { /* A visual-only build is supported. */ }
    }

    boolean available() {
        return audio != null && !tracks.isEmpty();
    }

    private boolean allowed() {
        if ((onEnd == null && !ValueAnimator.areAnimatorsEnabled()) || VoiceSessionService.isRunning()
                || PhoneScreenService.active() != null) return false;
        try {
            VoiceArbiter voice = VoiceArbiter.shared();
            return audio.getMode() == AudioManager.MODE_NORMAL
                    && voice.activeMode() == VoiceArbiter.Mode.NONE && !voice.webCaptureOutstanding()
                    && (liveAllowed == null || liveAllowed.getAsBoolean());
        } catch (RuntimeException unavailable) { return false; }
    }

    // A call can start while the dialog still has focus. Only poll during an audible cue.
    private final Runnable guard = new Runnable() {
        @Override public void run() {
            if (current == null) return;
            if (allowed()) main.postDelayed(this, 150);
            else stop();
        }
    };

    void play(String id) {
        play(id, null, null, 1f);
    }

    void play(String id, BooleanSupplier permitted, Runnable onStart, float volume) {
        play(id, permitted, onStart, volume, null);
    }

    void demo(Runnable finished) { play(null, null, null, 1f, finished); }
    boolean demoPlaying() { return current != null && onEnd != null; }

    private void play(String id, BooleanSupplier permitted, Runnable onStart, float volume, Runnable finished) {
        stop();
        String file = id + ".mp3";
        if (audio == null || (finished == null && !tracks.contains(file))) return;
        onEnd = finished;
        liveAllowed = permitted;
        this.onStart = onStart;
        if (!allowed()) { stop(); return; }
        try (AssetFileDescriptor source = finished != null
                ? resources.openRawResourceFd(BuildConfig.PERSONAL_PREVIEW) : assets.openFd(FOLDER + "/" + file)) {
            MediaPlayer player = new MediaPlayer();
            current = player;
            Runnable cancel = () -> { if (current == player) stop(); };
            cancelCue = () -> {
                if (Looper.myLooper() == Looper.getMainLooper()) cancel.run();
                else main.post(cancel);
            };
            if (!VoiceArbiter.shared().registerCue(cancelCue, permitted == null)) { stop(); return; }
            player.setVolume(volume, volume);
            player.setAudioAttributes(new AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_MEDIA)
                    .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION).build());
            player.setDataSource(source.getFileDescriptor(), source.getStartOffset(), source.getLength());
            player.setOnPreparedListener(ready -> startWhenQuiet(ready, -1));
            player.setOnCompletionListener(done -> { if (current == done) stop(); });
            player.setOnErrorListener((failed, what, extra) -> {
                if (current == failed) stop();
                return true;
            });
            player.prepareAsync();
        } catch (IOException | RuntimeException unavailable) { stop(); }
    }

    private void startWhenQuiet(MediaPlayer ready, long deadline) {
        if (current != ready || started) return;
        try {
            long now = SystemClock.uptimeMillis();
            if (!allowed() || (deadline >= 0 && now > deadline)) { stop(); return; }
            // Android can still report our previous USAGE_MEDIA player after release.
            // Recheck briefly without taking focus or ever playing over active music.
            if (audio.isMusicActive()) {
                if (lastPlaybackEnd < 0) { stop(); return; }
                long until = deadline >= 0 ? deadline : Math.min(lastPlaybackEnd + 240, now + 120);
                if (now >= until) { stop(); return; }
                recheck = () -> startWhenQuiet(ready, until);
                main.postDelayed(recheck, Math.min(30, until - now));
                return;
            }
            recheck = null;
            ready.start();
            started = true;
            if (onStart != null) onStart.run();
            main.postDelayed(guard, 150);
        } catch (RuntimeException unavailable) { stop(); }
    }

    void stop() {
        if (cancelCue != null) VoiceArbiter.shared().forgetCue(cancelCue);
        cancelCue = null;
        liveAllowed = null;
        onStart = null;
        main.removeCallbacks(guard);
        if (recheck != null) {
            main.removeCallbacks(recheck);
            recheck = null;
        }
        MediaPlayer previous = current;
        current = null;
        if (started) lastPlaybackEnd = SystemClock.uptimeMillis();
        started = false;
        if (previous != null) previous.release();
        if (onEnd != null) main.post(onEnd);
        onEnd = null;
    }
}
