package com.keepwork.mobile;

import java.util.Arrays;

/** One bounded preroll per reply, confined to the serial playback worker. */
final class PlaybackBuffer {
    static final int WAIT_MS = 300;
    static final int BYTES = 24 * 2 * 320; // 320 ms at 24 kHz mono PCM16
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
        if (!enabled) return pcm;
        if (reply != token) {
            reply = token;
            used = 0;
            streaming = false;
        }
        if (streaming || (pcm.length == 0 && !end)) return pcm;
        if (!end && pcm.length < BYTES - used) {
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

    byte[] expire(Object token) {
        if (!pending(token)) return null;
        streaming = true;
        byte[] result = Arrays.copyOf(held, used);
        used = 0;
        return result;
    }
}
