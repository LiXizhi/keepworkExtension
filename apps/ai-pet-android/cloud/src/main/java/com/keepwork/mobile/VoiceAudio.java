package com.keepwork.mobile;

import java.util.function.Consumer;
import java.util.function.Supplier;

/** Main-thread ownership of two independently prepared devices and the Rust session barrier. */
final class VoiceAudio<R, P> {
    private final Consumer<R> releaseRecorder;
    private final Consumer<P> releasePlayer;
    private volatile Device<R> recorder;
    private volatile Device<P> player;
    boolean sessionReady;

    VoiceAudio(Consumer<R> releaseRecorder, Consumer<P> releasePlayer) {
        this.releaseRecorder = releaseRecorder;
        this.releasePlayer = releasePlayer;
    }

    Device<R> recorder() { return recorder; }
    Device<P> player() { return player; }

    Device<R> newRecorder() {
        if (recorder != null) throw new IllegalStateException();
        return recorder = new Device<>(releaseRecorder);
    }

    Device<P> newPlayer() {
        if (player != null) throw new IllegalStateException();
        return player = new Device<>(releasePlayer);
    }

    // Called after audio admission for the current call. Give an unmuted recorder
    // priority until recording actually starts. A completed WebSocket upgrade
    // or session acknowledgement can bring an early greeting, so reserve its
    // player immediately. Muted calls have no recorder to wait for.
    boolean shouldPreparePlayer(boolean muted, boolean recording, boolean socketOpen) {
        return player == null && (muted || recording || socketOpen || sessionReady);
    }

    boolean ready(boolean muted, boolean recording) {
        return sessionReady && player != null && player.get() != null
                && (muted || (recording && recorder != null && recorder.get() != null));
    }

    void stopRecorder() {
        Device<R> old = recorder;
        recorder = null;
        if (old != null) old.close();
    }

    void close() {
        sessionReady = false;
        stopRecorder();
        Device<P> old = player;
        player = null;
        if (old != null) old.close();
    }

    // Never hold the device lock during a driver call. If close wins, the
    // worker releases its late result without publishing it to a later call.
    static final class Device<T> {
        private final Consumer<T> release;
        private volatile T value;
        private boolean started, closed;

        private Device(Consumer<T> release) { this.release = release; }
        T get() { return value; }

        void prepare(Supplier<T> create) {
            synchronized (this) {
                if (closed || started) return;
                started = true;
            }
            T result = create.get();
            synchronized (this) {
                if (!closed) {
                    value = result;
                    return;
                }
            }
            release.accept(result);
        }

        private void close() {
            T old;
            synchronized (this) {
                closed = true;
                old = value;
                value = null;
            }
            if (old != null) release.accept(old);
        }
    }
}
