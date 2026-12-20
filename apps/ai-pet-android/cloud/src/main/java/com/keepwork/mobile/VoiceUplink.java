package com.keepwork.mobile;

import java.util.ArrayDeque;
import java.util.Arrays;

/** One microphone run. The reader never waits on the socket or the protocol. */
final class VoiceUplink {
    // 16 kHz, mono PCM16 in 40 ms reads. A stalled writer cannot grow memory
    // without bound. Never trim the start of a phrase and send the rest.
    static final int STARTUP_MS = 12000;
    private static final int MAX_FRAMES = STARTUP_MS / 40;
    private final ArrayDeque<byte[]> frames = new ArrayDeque<>();
    private volatile boolean ready;
    private volatile boolean closed;

    private final boolean reduceIdle;
    private int quietFrames;

    VoiceUplink() { this(false); }

    VoiceUplink(boolean reduceIdle) { this.reduceIdle = reduceIdle; }

    // The personal realtime socket uses the PCM sample clock for endpointing.
    // Keep the existing 40 ms startup queue (relay limit 300 frames), then
    // deliver continuous 20 ms slices, including silence, for screen calls.
    static VoiceUplink forCall(boolean screen, boolean personal) {
        return new VoiceUplink(screen && !personal);
    }

    int readBytes(boolean personalScreen) { return personalScreen && ready ? 640 : 1280; }

    // The voice gateway needs trailing audio for endpointing and regular packets
    // while processing tools. Avoid filling the TCP queue with prolonged silence.
    // Only filter complete 40 ms mono PCM16LE frames below -60 dBFS peak.
    private boolean skipIdle(byte[] pcm, int length) {
        if (length != 1280) { quietFrames = 0; return false; }
        for (int i = 0; i < length; i += 2) {
            int sample = (pcm[i] & 255) | (pcm[i + 1] << 8);
            if (sample < -32 || sample > 32) {
                quietFrames = 0;
                return false;
            }
        }
        // Keep 1.6 s unchanged, then send a 40 ms heartbeat every 200 ms.
        if (++quietFrames <= 40) return false;
        if (quietFrames < 45) return true;
        quietFrames = 40;
        return false;
    }

    static boolean startupExpired(boolean ready, long click, long now) {
        return !ready && now - click >= STARTUP_MS;
    }

    boolean closed() { return closed; }

    synchronized boolean offer(byte[] pcm, int length) {
        if (closed) return false;
        if (reduceIdle && skipIdle(pcm, length)) return true;
        if (frames.size() >= MAX_FRAMES) {
            close();
            return false;
        }
        frames.addLast(Arrays.copyOf(pcm, length));
        notifyAll();
        return true;
    }

    synchronized void close() {
        closed = true;
        for (byte[] pcm : frames) Arrays.fill(pcm, (byte) 0);
        frames.clear();
        notifyAll();
    }

    synchronized void ready() {
        ready = true;
        notifyAll();
    }

    synchronized byte[] poll() {
        return ready ? frames.pollFirst() : null;
    }

    synchronized byte[] take() throws InterruptedException {
        while (!closed && (!ready || frames.isEmpty())) wait();
        return poll();
    }
}
