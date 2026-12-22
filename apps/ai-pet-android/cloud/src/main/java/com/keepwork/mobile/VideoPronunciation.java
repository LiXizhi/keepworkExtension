package com.keepwork.mobile;

import java.util.Arrays;

/** Main-thread PCM for one personal voice and one sharing session. No frame or answer lookup. */
final class VideoPronunciation {
    static final long TTL_MS = 120000L;
    static final int MAX_BYTES = 72000;

    private static final String COLORS = "红橙黄绿蓝紫粉";
    private static final int CAPACITY = 7;
    private static final int TOTAL_BYTES = CAPACITY * MAX_BYTES;
    private static final int FIRST_POSE = COLORS.length() + VideoLabel.vocabularySize();
    private static final int LEFT_LEAN = pose("上身向画面左侧倾斜。");
    private static final int RIGHT_LEAN = pose("上身向画面右侧倾斜。");

    static int limit(int key) {
        // Only these longer directional readouts may use four seconds of 24 kHz mono PCM16.
        if (key >= FIRST_POSE && (key == LEFT_LEAN || key == RIGHT_LEAN)) return 4 * 24000 * 2;
        // Labels include a spoken introduction and may outlast a color name.
        return key >= COLORS.length() && key < FIRST_POSE + VideoPose.size() ? 2*MAX_BYTES : MAX_BYTES;
    }
    private final byte[][] sounds = new byte[COLORS.length() + VideoLabel.vocabularySize() + VideoPose.size()][];
    private final long[] storedAt = new long[sounds.length];

    static int color(String text) {
        if (text == null || text.length() != 3 || !text.endsWith("色。")) return -1;
        return COLORS.indexOf(text.charAt(0));
    }

    static int label(String text) {
        int word = VideoLabel.readout(text);
        return word < 0 ? -1 : COLORS.length() + word;
    }

    static int pose(String text) {
        if (text == null || !text.endsWith("。")) return -1;
        int slot = VideoPose.indexOf(text.substring(0, text.length()-1));
        return slot < 0 ? -1 : FIRST_POSE + slot;
    }

    /** Takes exclusive ownership, including on rejection. Only pass fully played direct speech. */
    void put(int key, byte[] pcm, long now) {
        expire(now);
        if (pcm == null) return;
        if (key < 0 || key >= sounds.length || now < 0
                || pcm.length == 0 || pcm.length > limit(key) || (pcm.length & 1) != 0) {
            Arrays.fill(pcm, (byte) 0);
            return;
        }
        erase(key);
        // Longer phrases share the same aggregate budget. Never trim an
        // utterance or keep the final syllable of an evicted entry.
        while (true) {
            int oldest = -1, count = 0, bytes = pcm.length;
            for (int i = 0; i < sounds.length; i++) {
                if (sounds[i] == null) continue;
                count++;
                bytes += sounds[i].length;
                if (oldest < 0 || storedAt[i] < storedAt[oldest]) oldest = i;
            }
            if (count < CAPACITY && bytes <= TOTAL_BYTES) break;
            erase(oldest);
        }
        sounds[key] = pcm;
        storedAt[key] = now;
    }

    /** A fresh verified fact selects the sound. The caller owns the copy. Reads never extend TTL. */
    byte[] copy(int key, long now) {
        expire(now);
        if (key < 0 || key >= sounds.length || sounds[key] == null) return null;
        return sounds[key].clone();
    }

    void expire(long now) {
        for (int i = 0; i < sounds.length; i++) {
            if (sounds[i] != null && (now < storedAt[i] || now - storedAt[i] >= TTL_MS)) erase(i);
        }
    }

    void clear() {
        for (int i = 0; i < sounds.length; i++) erase(i);
    }

    private void erase(int key) {
        if (sounds[key] != null) Arrays.fill(sounds[key], (byte) 0);
        sounds[key] = null;
        storedAt[key] = 0;
    }
}
