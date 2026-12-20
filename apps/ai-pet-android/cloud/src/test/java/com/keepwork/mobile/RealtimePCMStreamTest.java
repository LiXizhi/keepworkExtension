package com.keepwork.mobile;

import java.io.ByteArrayOutputStream;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.util.Arrays;
import java.util.Random;
import static com.keepwork.mobile.RealtimePCMStream.Format.*;

/** Standalone JVM checks with numeric, synthetic input only. */
public final class RealtimePCMStreamTest {
    private static int assertions;

    static void expect(boolean ok, String name) {
        if (!ok) throw new AssertionError(name);
        assertions++;
    }

    static byte[] floats(float... values) {
        ByteBuffer b = ByteBuffer.allocate(4 * values.length).order(ByteOrder.LITTLE_ENDIAN);
        for (float v : values) b.putFloat(v);
        return b.array();
    }

    static byte[] pcm(int... values) {
        ByteBuffer b = ByteBuffer.allocate(2 * values.length).order(ByteOrder.LITTLE_ENDIAN);
        for (int v : values) b.putShort((short) v);
        return b.array();
    }

    static float[] wave(int count, int leading, double amplitude) {
        float[] samples = new float[count + leading];
        for (int i = 0; i < count; i++)
            samples[i + leading] = (float) (amplitude * Math.sin(i * 2 * Math.PI * 440 / 24000));
        return samples;
    }

    static byte[] quantized(float[] samples) {
        int[] values = new int[samples.length];
        for (int i = 0; i < samples.length; i++) {
            double x = Math.max(-1, Math.min(1, (double) samples[i]));
            values[i] = Math.min(32767, (int) Math.floor(x * 32768 + 0.5));
        }
        return pcm(values);
    }

    private static void split(byte[] input, byte[] expected, RealtimePCMStream.Format declared,
                              RealtimePCMStream.Format actual, int size) {
        RealtimePCMStream s = new RealtimePCMStream(declared);
        ByteArrayOutputStream output = new ByteArrayOutputStream();
        Random r = new Random(112);
        for (int pos = 0; pos < input.length;) {
            int n = Math.min(input.length - pos, size == 0 ? r.nextInt(511) + 1 : size);
            byte[] out = s.decode(Arrays.copyOfRange(input, pos, pos + n));
            output.write(out, 0, out.length);
            pos += n;
            if (declared != null)
                expect(output.size() == 2 * (pos / (declared == INT16 ? 2 : 4)), "immediate whole samples");
            expect(s.decode(new byte[0]).length == 0, "empty delta");
        }
        expect(s.format() == actual, "format at size " + size);
        byte[] tail = s.finish();
        output.write(tail, 0, tail.length);
        expect(Arrays.equals(expected, output.toByteArray()), "sample mismatch at size " + size);
        expect(s.format() == declared && s.finish().length == 0, "finish resets");
    }

    public static void main(String[] args) {
        float[] all = new float[65536];
        int[] codes = new int[65536];
        for (int i = 0; i < all.length; i++) {
            codes[i] = i - 32768;
            all[i] = codes[i] / 32768f;
        }
        byte[] original = pcm(codes);
        expect(Arrays.equals(new RealtimePCMStream(FLOAT32).decode(floats(all)), original), "all s16 roundtrips");
        expect(new RealtimePCMStream(INT16).decode(original) == original, "s16 fast path");
        RealtimePCMStream forced = new RealtimePCMStream(FLOAT32);
        expect(Arrays.equals(forced.decode(floats(Float.NaN, Float.POSITIVE_INFINITY, Float.NEGATIVE_INFINITY,
                -2, -1, -0.5f, -0.0f, 0, 0.5f, 1, 2)), pcm(0,0,0,-32768,-32768,-16384,0,0,16384,32767,32767)),
                "nonfinite, saturation, endian");
        float[] wave = wave(2400, 95, .25);
        byte[] raw = floats(wave), ints = quantized(wave);
        for (int n : new int[]{1,2,3,4,137,479,480,481,959,8641,0,10000}) {
            split(raw, ints, FLOAT32, FLOAT32, n);
            split(raw, ints, null, FLOAT32, n);
            split(ints, ints, INT16, INT16, n);
            split(ints, ints, null, INT16, n);
        }
        System.out.println("PASS exhaustive s16, Float32 edges, 48 fragmentation paths including single bytes");
        RealtimePCMStream s = new RealtimePCMStream();
        float[] loud = wave(2400, 0, 1.05);
        expect(Arrays.equals(s.decode(floats(loud)), quantized(loud)), "slight overshoot");
        expect(Arrays.equals(s.decode(floats(Float.NaN, -2, 2)), pcm(0,-32768,32767)), "locked format");
        for (int n = 1; n <= 3; n++) {
            s.reset();
            s.decode(raw);
            expect(s.decode(new byte[n]).length == 0 && s.finish().length == 0, "fractional f32 tail");
        }
        expect(s.decode(new byte[12288]).length == 0 && s.format() == null, "leading silence");
        expect(Arrays.equals(s.decode(raw), concat(new byte[6144], ints)), "restore silence");
        s.reset();
        expect(s.decode(new byte[220000]).length == 0, "long silence");
        // The cap includes the wave's 95 prefixed zeros and its initial sin(0).
        byte[] audible = Arrays.copyOfRange(ints, 96 * 2, ints.length);
        expect(Arrays.equals(s.decode(raw), concat(new byte[96000], audible)), "silence cap");
        s.reset();
        float[] negativeZeros = new float[160];
        Arrays.fill(negativeZeros, -0f);
        expect(s.decode(floats(negativeZeros)).length == 0 && s.format() == null, "negative zero");
        expect(Arrays.equals(s.decode(raw), concat(new byte[320], ints)), "negative-zero restore");
        s.reset();
        byte[] mixed = floats(-0.0f, 0f, -0.0f);
        byte[] real16 = concat(mixed, ints);
        byte[] signedFloat = concat(mixed, raw);
        for (int n : new int[]{1,2,3,4,5,127,997,8192,0,20000}) {
            split(real16, real16, null, INT16, n);
            split(signedFloat, concat(new byte[6], ints), null, FLOAT32, n);
            byte[] prefix16 = concat(pcm(0,-32768), ints);
            split(prefix16, prefix16, null, INT16, n);
            split(mixed, mixed, INT16, INT16, n);
            for (int tail = 0; tail < 4; tail++) {
                byte[] silence = concat(floats(negativeZeros), new byte[tail]);
                split(silence, new byte[silence.length & ~1], null, null, n);
            }
        }
        s.decode(mixed);
        s.reset();
        expect(Arrays.equals(s.decode(ints), ints), "reset clears saved sign bits");
        s.reset();
        float[] speech = new float[23853];
        for (int i=95; i<speech.length; i++) {
            double t=2*Math.PI*i/24000;
            speech[i]=(float)(.145*Math.sin(170*t)+.07*Math.cos(340*t)+.05*Math.sin(765*t));
        }
        for (int n:new int[]{1,3,997,23852,0,95412})
            split(floats(speech), quantized(speech), null, FLOAT32, n);
        System.out.println("PASS signed zero + PCM16, muted tail, reset and 95,412-byte harmonic voice proxy");
        for (int fill : new int[]{1,0x3e}) {
            byte[] constant = new byte[512];
            Arrays.fill(constant, (byte) fill);
            expect(Arrays.equals(s.decode(constant), constant) && s.format() == INT16, "constant int16");
            s.reset();
        }
        float[] tiny = wave(2400, 0, 1e-7);
        expect(Arrays.equals(s.decode(floats(tiny)), quantized(tiny)) && s.format()==FLOAT32, "tiny float");
        s.reset();
        float[] shortReply = wave(40, 0, .25);
        expect(s.decode(floats(shortReply)).length==0, "hold short");
        expect(Arrays.equals(s.finish(), quantized(shortReply)), "drain short float");
        expect(s.decode(new byte[]{1,0,2,0,3}).length==0, "hold tiny int");
        expect(Arrays.equals(s.finish(), pcm(1,2)), "drain tiny int");
        expect(s.decode(new byte[100]).length==0 && s.finish().length==100, "silent fallback");
        byte[] probe = new byte[8192];
        System.arraycopy(floats(.03f),0,probe,0,4);
        expect(Arrays.equals(s.decode(probe), probe) && s.format()==INT16, "probe hard limit");
        s.reset();
        s.decode(new byte[]{1,2,3});
        s.abort();
        expect(s.decode(raw).length == 0 && s.finish().length == 0, "no rejoin after corruption");
        expect(Arrays.equals(s.decode(raw),ints), "new reply after abort");
        s.reset();
        s.decode(new byte[]{9,8,7});
        s.reset();
        expect(Arrays.equals(s.decode(raw),ints), "cancelled residue");
        System.out.println("PASS detection, bounded silence, limits, tail and reset. Assertions=" + assertions);
    }

    static byte[] concat(byte[] a, byte[] b) {
        byte[] result = Arrays.copyOf(a, a.length+b.length);
        System.arraycopy(b,0,result,a.length,b.length);
        return result;
    }
}
