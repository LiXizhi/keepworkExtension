package com.keepwork.mobile;

import java.util.Arrays;

/** One bounded preroll per reply, confined to the serial playback worker. */
final class PlaybackBuffer {
    static final int WAIT_MS = 300;
    static final int BYTES = 24 * 2 * 320; // 320 ms at 24 kHz mono PCM16
    static final int VIDEO_BYTES = 24 * 2 * 250; // One full first packet from the personal relay.
    private int threshold;
    private boolean enabled, streaming;
    private Object reply;
    private byte[] held;
    private int used;

    void configure(boolean enabled) {
        this.enabled = enabled;
        reply = null;
        held = null;
        used = 0;
    }

    // null: still gathering. Empty: nothing to write. Non-empty: play now.
    byte[] offer(Object token, byte[] pcm, boolean end) {
        return offer(token, pcm, end, false);
    }

    byte[] offer(Object token, byte[] pcm, boolean end, boolean videoReadout) {
        if (!enabled) return pcm;
        if (reply != token) {
            reply = token;
            threshold = videoReadout ? VIDEO_BYTES : BYTES;
            used = 0;
            streaming = false;
        }
        if (streaming || (pcm.length == 0 && !end)) return pcm;
        if (!end && pcm.length < threshold - used) {
            if (held == null) held = new byte[BYTES];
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
