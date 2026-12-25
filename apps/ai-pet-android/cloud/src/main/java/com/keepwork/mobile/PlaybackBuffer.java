package com.keepwork.mobile;

import java.util.Arrays;

/** One bounded preroll per reply, confined to the serial playback worker. */
final class PlaybackBuffer {
    static final int WAIT_MS = 300;
    private static final int BYTES_PER_MS = 24 * 2; // 24 kHz mono PCM16
    static final int BYTES = BYTES_PER_MS * 320;
    static final int VIDEO_BYTES = BYTES_PER_MS * 400; // AudioTrack capacity, independent of preroll
    // Clean, initial, variable, and starved. Reserve more on the next reply
    // only; rebuffering a stream already in play would itself introduce gaps.
    private static final int[] TARGET_MS = {250, 320, 480, 600};
    private static final int[] MAX_WAIT_MS = {40, 80, 160, 240};
    private static final int INITIAL = 1;
    private static final int STARVED = TARGET_MS.length - 1;
    enum Source { ORDINARY, DIRECT, REALTIME }
    private final int[] risks = new int[Source.values().length];
    private Source source = Source.ORDINARY;
    private int threshold, wait;
    private boolean late;
    private long firstArrival, received;
    private boolean enabled, streaming;
    private Object reply;
    private byte[] held;
    private int used;

    PlaybackBuffer() { configure(false); }

    void configure(boolean enabled) {
        this.enabled = enabled;
        Arrays.fill(risks, INITIAL);
        source = Source.ORDINARY;
        reply = null;
        held = null;
        used = 0;
    }

    // null: still gathering. Empty: nothing to write. Non-empty: play now.
    byte[] offer(Object token, byte[] pcm, boolean end) {
        return offer(token, pcm, end, false);
    }

    byte[] offer(Object token, byte[] pcm, boolean end, boolean videoReadout) {
        return offer(token, pcm, end, videoReadout, -1);
    }

    byte[] offer(Object token, byte[] pcm, boolean end, boolean videoReadout, long arrivalMs) {
        return offer(token, pcm, end, videoReadout ? Source.DIRECT : Source.ORDINARY, arrivalMs);
    }

    Source source(Object token) { return token == reply ? source : Source.ORDINARY; }

    // Use the arrival time captured before enqueuing the worker. Blocking
    // AudioTrack writes do not then masquerade as gaps in network delivery.
    byte[] offer(Object token, byte[] pcm, boolean end, Source origin, long arrivalMs) {
        if (reply != token) {
            reply = token;
            // The realtime winner is known only on its first packet, which
            // may still be waiting for format detection and contain no PCM.
            source = origin;
            boolean video = source != Source.ORDINARY;
            int risk = risks[source.ordinal()];
            threshold = video ? TARGET_MS[risk] * BYTES_PER_MS : BYTES;
            wait = video ? MAX_WAIT_MS[risk] : WAIT_MS;
            received = 0;
            late = false;
            used = 0;
            streaming = !enabled && !video;
        }
        if (source != Source.ORDINARY && arrivalMs >= 0) {
            int slot = source.ordinal();
            if (pcm.length > 0) {
                if (received == 0) firstArrival = arrivalMs;
                // A gap is harmless when a prior burst already covers it.
                long deficit = arrivalMs - firstArrival - received / BYTES_PER_MS;
                if (deficit > 40) {
                    late = true;
                    risks[slot] = Math.max(risks[slot], deficit > 160 ? STARVED : STARVED - 1);
                }
                received += pcm.length;
            }
            // A short tail or cancellation isn't evidence of a stable link.
            if (end && !late && received >= BYTES_PER_MS * 750) risks[slot] = Math.max(0, risks[slot] - 1);
        }
        if (streaming || (pcm.length == 0 && !end)) return pcm;
        if (!end && pcm.length < threshold - used) {
            if (held == null) held = new byte[TARGET_MS[STARVED] * BYTES_PER_MS];
            System.arraycopy(pcm, 0, held, used, pcm.length);
            used += pcm.length;
            return null;
        }
        streaming = true;
        if (used == 0) return pcm;
        byte[] result = Arrays.copyOf(held, used + pcm.length);
        System.arraycopy(pcm, 0, result, used, pcm.length);
        used = 0;
        return result;
    }

    boolean pending(Object token) { return token == reply && used > 0; }

    enum Deadline { STALE, PLAYER, MAIN }

    // Delivery of the next authorized chunk also needs the main thread.
    // Only skip its queue when we have at least the clean-link reserve.
    Deadline deadline(Object token) {
        if (!pending(token)) return Deadline.STALE;
        return source != Source.ORDINARY && used >= TARGET_MS[0] * BYTES_PER_MS
                ? Deadline.PLAYER : Deadline.MAIN;
    }

    int waitMs(Object token) { return token == reply ? wait : 0; }

    void underrun(Object token) {
        if (token != reply || source == Source.ORDINARY) return;
        late = true;
        risks[source.ordinal()] = STARVED;
    }

    // A reused track may already be well past this reply's length.
    // A reset with no generation change is not proof of completed playback.
    static long played(int start, int current) {
        long head = Integer.toUnsignedLong(current);
        return start < 0 ? head : Math.max(0L,head-start);
    }

    byte[] expire(Object token) {
        if (!pending(token)) return null;
        streaming = true;
        byte[] result = Arrays.copyOf(held, used);
        used = 0;
        return result;
    }
}
