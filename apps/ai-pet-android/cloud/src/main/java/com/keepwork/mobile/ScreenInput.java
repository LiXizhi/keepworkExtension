package com.keepwork.mobile;

import java.util.Arrays;

/** Per microphone, 20 ms frames. During the quiet gap before an answer, verify
 * a potential interruption over 100 ms. Emit a frame every tick, keeping the
 * actual onset of sustained speech. Never retain mic data across stop/mute. */
final class ScreenInput {
    private final byte[][] lookahead = new byte[5][640];
    private final byte[] out = new byte[640];
    private int cursor, bits;
    private boolean tracking;
    private int tail;

    byte[] apply(byte[] data, float rms, boolean waiting) {
        if (!tracking && !waiting) return data;
        tracking=true;
        int oldest = cursor;
        bits = ((bits<<1) | (rms>.055f ? 1 : 0)) & 31;
        if (Integer.bitCount(bits)>=3) tail=9;
        if (tail>0) {
            System.arraycopy(lookahead[oldest],0,out,0,out.length);
            --tail;
        } else Arrays.fill(out,(byte)0);
        System.arraycopy(data,0,lookahead[oldest],0,640);
        cursor=(cursor+1)%lookahead.length;
        if (!waiting && bits==0 && tail==0 && rms<=.055f) clear();
        return out;
    }

    void clear() {
        for (byte[] f:lookahead) Arrays.fill(f,(byte)0);
        Arrays.fill(out,(byte)0);
        cursor=bits=tail=0;
        tracking=false;
    }
}
