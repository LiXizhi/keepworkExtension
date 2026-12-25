package com.keepwork.mobile;

/** Main-thread ownership, also read by the serial player before each write. */
final class VoicePlaybackFocus {
    static boolean eligible(int sdk, boolean personal, boolean floating, boolean sharing) {
        return sdk >= 31 && personal && (floating || sharing);
    }

    private volatile Object stream;
    private Object player;
    private long request;
    static final long STALL_MS = 10_000, PROBE_MS = 500;
    private static final long GRACE_MS = 3_000;
    private Object realtime;
    private long call, generation, round, lastPacket = -1, previousAt;
    private int samples, previousHead;
    private boolean done;
    private volatile boolean failed;

    // Only a Rust audio.started (never a flush with a reason or a local
    // readout) can qualify for a longer drain. The focus grant follows it.
    void realtime(Object reply, long epoch, long gen, long roundId) {
        if (stream != null || gen < 0 || roundId <= 0) return;
        realtime = reply;
        call = epoch;
        generation = gen;
        round = roundId;
    }

    void granted(Object reply, Object device, long sequence) {
        if (stream != null || realtime != reply) clear();
        player = device;
        request = sequence;
        stream = reply;
    }

    boolean owns(Object reply, Object device, long sequence) {
        return reply != null && stream == reply && player == device && sequence == request;
    }

    void packet(long now) {
        lastPacket = now;
        done = false;
        samples = 0;
    }

    // The serial player may invalidate a drain, but cannot authorize one.
    void failed(Object reply) {
        if (reply == stream) failed = true;
    }

    boolean completed(Object reply, long gen, long roundId) {
        if (reply == null || stream != reply || realtime != reply || lastPacket < 0
                || generation != gen || round != roundId || done || failed) return false;
        done = true;
        return true;
    }

    boolean draining(Object reply, Object device, long sequence, long epoch, long gen) {
        return done && !failed && realtime == reply && call == epoch && generation == gen
                && owns(reply, device, sequence);
    }

    long probeDelay(long now) {
        return lastPacket + STALL_MS - 2 * PROBE_MS - now;
    }

    // Two independent half-second advances of the same mono 24 kHz head.
    // Do not infer playback from enqueued bytes or tolerate a stalled/reset head.
    void probe(long now, int head) {
        if (!done || failed || head < 0 || now < lastPacket + STALL_MS - 2 * PROBE_MS) {
            done = false;
            return;
        }
        if (samples > 0) {
            long elapsed = now - previousAt;
            long advance = (long) head - previousHead;
            if (elapsed < 200 || elapsed > 1000 || advance < 12 * elapsed || advance > 36 * elapsed) {
                done = false;
                return;
            }
        }
        previousAt = now;
        previousHead = head;
        samples++;
    }

    long recheck(long now, int head) {
        probe(now, head);
        long left = lastPacket + STALL_MS + GRACE_MS - now;
        return done && !failed && samples >= 3 && now >= lastPacket + STALL_MS && left > 0
                ? Math.min(PROBE_MS, left) : 0;
    }

    boolean end(Object reply) {
        if (reply == null || stream != reply) return false;
        clear();
        return true;
    }

    void clear() {
        stream = null;
        player = null;
        realtime = null;
        lastPacket = -1;
        failed = done = false;
        samples = 0;
    }
}
