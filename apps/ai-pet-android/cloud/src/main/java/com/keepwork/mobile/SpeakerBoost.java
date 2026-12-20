package com.keepwork.mobile;

/** Playback-thread PCM16 LE gain. The decoder's source stays intact across short writes. */
final class SpeakerBoost {
    static final int CHUNK_BYTES = 24 * 2 * 40; // 40 ms at 24 kHz mono
    private static final int RAMP_FRAMES = 480;
    private final byte[] output = new byte[CHUNK_BYTES];
    private int ramp;

    // Double quiet speech up to 1/8 scale. A smooth knee above that point
    // reaches full scale without wrapping or clipping the peaks flat.
    static int boosted(int sample) {
        int level = Math.abs(sample);
        if (level <= 4096) return sample * 2;
        int x = level - 4096;
        int y = 8192 + (int) ((2L * x * 21504 + (21504 + x) / 2) / (21504 + x));
        return sample < 0 ? -y : Math.min(y, 32767);
    }

    byte[] prepare(byte[] pcm, int offset, int bytes) {
        for (int i = 0; i < bytes; i += 2) {
            int v = (pcm[offset + i] & 255) | (pcm[offset + i + 1] << 8);
            int step = Math.min(RAMP_FRAMES, ramp + 1 + i / 2);
            int mixed = v + (boosted(v) - v) * step / RAMP_FRAMES;
            output[i] = (byte) mixed;
            output[i + 1] = (byte) (mixed >> 8);
        }
        return output;
    }

    void accepted(int bytes) { ramp = Math.min(RAMP_FRAMES, ramp + bytes / 2); }
    void reset() { ramp = 0; }
}
