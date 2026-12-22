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
    private byte[] boundaryFrame;
    private Runnable boundaryAction;
    private volatile boolean ready;
    private volatile boolean closed;

    private final boolean personal;
    private boolean reduceIdle;
    private int quietFrames;

    VoiceUplink() { this(false); }

    VoiceUplink(boolean reduceIdle) { this(reduceIdle, false); }

    private VoiceUplink(boolean screen, boolean personal) {
        this.personal = personal;
        reduceIdle = screen && !personal;
    }

    synchronized void setScreenSharing(boolean enabled) {
        reduceIdle = enabled && !personal;
        quietFrames = 0;
    }

    // The personal realtime socket uses the PCM sample clock for endpointing.
    // Keep the existing 40 ms startup queue (relay limit 300 frames), then
    // deliver continuous 20 ms slices, including silence, to the personal
    // relay. Attaching or detaching projection must not change its VAD clock.
    static VoiceUplink forCall(boolean screen, boolean personal) {
        return new VoiceUplink(screen, personal);
    }

    int readBytes() { return personal && ready ? 640 : 1280; }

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

    boolean offer(byte[] pcm, int length) { return offer(pcm, length, null); }

    synchronized boolean offer(byte[] pcm, int length, Runnable after) {
        if (closed) return false;
        if (reduceIdle && skipIdle(pcm, length)) return true;
        if (frames.size() >= MAX_FRAMES) {
            close();
            return false;
        }
        frames.addLast(Arrays.copyOf(pcm, length));
        if (after != null) {
            boundaryFrame = frames.getLast();
            boundaryAction = after;
        }
        notifyAll();
        return true;
    }

    // The socket writer invokes the action outside the queue lock. It cannot
    // overtake the trailing audio, even if the network stalls.
    synchronized Runnable afterSending(byte[] frame) {
        if (frame != boundaryFrame) return null;
        Runnable result = boundaryAction;
        boundaryFrame = null;
        boundaryAction = null;
        return result;
    }

    synchronized void close() {
        closed = true;
        boundaryFrame = null;
        boundaryAction = null;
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
