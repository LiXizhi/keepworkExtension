package com.keepwork.mobile;

import java.util.BitSet;

/** One mono 24 kHz reply. Confine all mutations to the serial playback executor. */
final class RealtimePCMStream {
    enum Format { INT16, FLOAT32 }
    private static final byte[] EMPTY = new byte[0];
    private static final int PROBE_LIMIT = 8192;
    // Up to two seconds of Float32 leading silence. A -0f word is also
    // 0, -32768 in PCM16. Its sign must survive until the format is known.
    private static final int SILENCE_LIMIT = 192000;
    private final BitSet negativeZeros = new BitSet();
    private final Format declared;
    private final byte[] pending = new byte[PROBE_LIMIT];
    private Format format;
    private boolean broken;
    private int used, silentBytes, words, invalid, step;

    RealtimePCMStream() { this(null); }
    RealtimePCMStream(Format declared) { this.declared = format = declared; }
    Format format() { return format; }

    void reset() {
        used = silentBytes = words = invalid = step = 0;
        negativeZeros.clear();
        format = declared;
        broken = false;
    }

    // After a lost delta the subsequent byte alignment is unknowable.
    void abort() {
        reset();
        broken = true;
    }

    // Produce PCM16LE. An aligned PCM16 packet can be returned unchanged.
    byte[] decode(byte[] chunk) {
        if (broken) return EMPTY;
        int pos = 0;
        while (format == null && pos < chunk.length) {
            pending[used++] = chunk[pos++];
            if (used % 4 == 0) inspect(word(pending, used - 4));
        }
        if (format == null) return EMPTY;
        int width = format == Format.FLOAT32 ? 4 : 2;
        // After detection at most one incomplete sample carries into the next packet.
        if (used > 0 && used < width) {
            while (used < width && pos < chunk.length) pending[used++] = chunk[pos++];
            if (used < width) return EMPTY;
        }
        return emit(chunk, pos, width);
    }

    // Only for normal audio.done. Interruptions discard the entire reply instead.
    byte[] finish() {
        if (format == null) {
            format = words >= 16 && invalid == 0 && step > 2048 * words ? Format.FLOAT32 : Format.INT16;
        }
        // No informative word, even with a truncated zero tail: never turn
        // pure signed silence into alternating full-scale PCM16 samples.
        if (words == 0 && silentBytes > 0 && used < 4) {
            boolean silent = true;
            for (int i = 0; i < used; i++) if (pending[i] != 0) silent = false;
            if (silent) negativeZeros.clear();
        }
        byte[] tail = emit(EMPTY, 0, format == Format.FLOAT32 ? 4 : 2);
        reset();
        return tail;
    }

    // Mirror iOS 36's bounded first-word test without re-scanning fragmented packets.
    private void inspect(int bits) {
        float value = Math.abs(Float.intBitsToFloat(bits));
        if (value == 0) {
            if (words == 0) {
                if (silentBytes < SILENCE_LIMIT) {
                    if (bits < 0) negativeZeros.set(silentBytes / 4);
                    silentBytes += 4;
                }
                used = 0;
            }
        } else {
            words++;
            if (!(value >= 1e-20f && value <= 1.1f)) invalid++;
            step += Math.abs((short) (bits >>> 16) - (short) bits);
            if (invalid > 2) format = Format.INT16;
            else if (words == 64) format = step > 2048 * words ? Format.FLOAT32 : Format.INT16;
        }
        if (format == null && used == PROBE_LIMIT) format = Format.INT16;
    }

    private byte[] emit(byte[] chunk, int pos, int width) {
        if (width == 2 && used == 0 && silentBytes == 0 && pos == 0 && chunk.length % 2 == 0) return chunk;
        int zeros = silentBytes / width;
        int prefix = used / width;
        int count = (chunk.length - pos) / width;
        int size = (zeros + prefix + count) * 2;
        byte[] out = size == 0 ? EMPTY : new byte[size];
        if (width == 2) {
            for (int i = negativeZeros.nextSetBit(0); i >= 0; i = negativeZeros.nextSetBit(i + 1))
                out[4 * i + 3] = (byte) 0x80;
        }
        negativeZeros.clear();
        copy(pending, 0, prefix, out, zeros * 2, width);
        copy(chunk, pos, count, out, (zeros + prefix) * 2, width);
        silentBytes = 0;
        used = chunk.length - pos - count * width;
        if (used > 0) System.arraycopy(chunk, chunk.length - used, pending, 0, used);
        return out;
    }

    private static int word(byte[] src, int p) {
        return (src[p] & 255) | ((src[p + 1] & 255) << 8)
                | ((src[p + 2] & 255) << 16) | (src[p + 3] << 24);
    }

    private static void copy(byte[] src, int from, int count, byte[] dst, int to, int width) {
        if (width == 2) {
            System.arraycopy(src, from, dst, to, count * 2);
            return;
        }
        for (int i = 0; i < count; i++, from += 4) {
            float value = Float.intBitsToFloat(word(src, from));
            int sample = Float.isFinite(value)
                    ? Math.max(-32768, Math.min(32767, Math.round(value * 32768f))) : 0;
            dst[to++] = (byte) sample;
            dst[to++] = (byte) (sample >>> 8);
        }
    }
}
