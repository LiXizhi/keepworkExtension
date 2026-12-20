package com.keepwork.mobile;

import java.util.Arrays;

/** Run by scripts/check-voice-uplink.sh with no Android device or system volume changes. */
public final class SpeakerBoostTest {
    private static void require(boolean value) {
        if (!value) throw new AssertionError();
    }

    private static int sample(byte[] pcm, int i) {
        return (pcm[i] & 255) | (pcm[i + 1] << 8);
    }

    public static void main(String[] args) {
        int last = -32768;
        for (int v = -32768; v <= 32767; v++) {
            int y = SpeakerBoost.boosted(v);
            require(y >= last && y >= -32768 && y <= 32767);
            require(Math.abs(y) >= Math.abs(v) && Math.abs(y) <= 2 * Math.abs(v));
            if (Math.abs(v) <= 4096) require(y == 2 * v);
            if (v > 0) require(Math.abs(y + SpeakerBoost.boosted(-v)) <= 1);
            last = y;
        }
        byte[] input = new byte[SpeakerBoost.CHUNK_BYTES * 3];
        for (int i = 0; i < input.length; i += 2) {
            int v = (i % 4 == 0 ? -1 : 1) * 2400;
            input[i] = (byte) v;
            input[i + 1] = (byte) (v >> 8);
        }
        byte[] copy = input.clone();
        for (int limit : new int[] {2, 42, 402, 960, 1920}) {
            SpeakerBoost boost = new SpeakerBoost();
            for (int offset = 0; offset < input.length;) {
                int requested = Math.min(SpeakerBoost.CHUNK_BYTES, input.length - offset);
                byte[] block = boost.prepare(input, offset, requested);
                int accepted = Math.min(limit, requested);
                for (int i = 0; i < accepted; i += 2) {
                    int source = sample(input, offset + i);
                    int step = Math.min(480, 1 + (offset + i) / 2);
                    require(sample(block, i) == source + source * step / 480);
                }
                offset += accepted;
                boost.accepted(accepted);
            }
            boost.reset();
            require(sample(boost.prepare(input, 0, 2), 0) == -2405);
            require(Arrays.equals(input, copy));
        }
        System.out.println("Speaker gain OK: full PCM16 range, short writes, ramp, reset, source preservation");
    }
}
