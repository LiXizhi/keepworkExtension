package com.keepwork.mobile;

import java.util.Arrays;

public final class PlaybackBufferTest {
    private static void need(boolean check) {
        if (!check) throw new AssertionError();
    }

    private static void adaptiveVideo() {
        PlaybackBuffer queue = new PlaybackBuffer();
        byte[] empty = new byte[0], quarter = new byte[12000], eighth = new byte[6000];
        Object normal = new Object(), late = new Object(), poor = new Object();
        // 250 + 125 ms is one common provider burst. It shouldn't wait for
        // the next network write just to reach 400 ms.
        need(queue.offer(normal, quarter, false, true, 1) == null);
        int initial = queue.waitMs(normal);
        need(initial > 0 && initial <= 120);
        need(queue.offer(normal, eighth, false, true, 2).length == 18000);
        need(queue.offer(normal, quarter, false, true, 53) == quarter);
        need(queue.offer(normal, quarter, false, true, 54) == quarter);
        need(queue.offer(normal, empty, true, true, 56) == empty);
        // A clean readout should reduce delay. A real gap should increase it.
        need(queue.offer(late, quarter, false, true, 1000) == quarter);
        need(queue.waitMs(late) < initial);
        need(queue.offer(late, eighth, false, true, 1001) == eighth);
        need(queue.offer(late, quarter, false, true, 1670) == quarter);
        need(queue.offer(late, empty, true, true, 1830) == empty);
        need(queue.offer(poor, quarter, false, true, 2400) == null);
        int elevated = queue.waitMs(poor);
        need(elevated > initial && elevated <= 250);
        // No timer from the prior stream may play or consume these bytes.
        need(queue.expire(late) == null);
        need(queue.offer(poor, eighth, false, true, 2402) == null);
        need(queue.offer(poor, empty, true, true, 2404).length == 18000);
        need(queue.expire(poor) == null);

        // Device feedback can spot starvation invisible to network timing.
        queue.configure(false);
        need(queue.offer(normal, quarter, false, true, 3200) == null);
        need(queue.waitMs(normal) == initial);
        need(queue.expire(normal).length == quarter.length);
        queue.underrun(normal);
        need(queue.offer(normal, quarter, false, true, 3300) == quarter);
        need(queue.offer(normal, empty, true, true, 3305) == empty);
        byte[] run = new byte[48 * 100];
        for (int i = 0; i < 5; i++) {
            Object fresh = new Object();
            long now = 4000L + 2000L * i;
            need(queue.offer(fresh, run, false, true, now) == null);
            queue.underrun(normal); // obsolete owner
            if (i == 0) need(queue.waitMs(fresh) > initial);
            if (i == 4) need(queue.waitMs(fresh) < initial);
            int bytes = 0;
            for (int j = 1; j < 12; j++) {
                byte[] output = queue.offer(fresh, run, false, true, now + j * 24L);
                if (output != null) bytes += output.length;
            }
            need(bytes == run.length * 12 && queue.expire(fresh) == null);
            need(queue.offer(fresh, empty, true, true, now + 300) == empty);
        }
        need(queue.offer(new Object(), quarter, false, false, 20000) == quarter);
    }

    private static void splitBursts() {
        PlaybackBuffer queue = new PlaybackBuffer();
        byte[] source = new byte[48 * 1500];
        for (int i = 0; i < source.length; i++) source[i] = (byte)(i * 19 + 7);
        for (int gap : new int[]{0, 40, 80, 160, 240, 500}) {
            for (int size : new int[]{2400, 6000, 12000}) {
                Object token = new Object();
                java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream();
                long start = 10000;
                for (int p = 0; p < source.length; p += size) {
                    int elapsed = p / size * gap;
                    if (queue.pending(token) && elapsed >= queue.waitMs(token)) {
                        byte[] held = queue.expire(token);
                        out.write(held,0,held.length);
                    }
                    byte[] pcm = Arrays.copyOfRange(source,p,p+size);
                    byte[] ready = queue.offer(token,pcm,false,true,start + elapsed);
                    if (ready != null) out.write(ready,0,ready.length);
                }
                byte[] last = queue.offer(token,new byte[0],true,true,start + 20000);
                out.write(last,0,last.length);
                need(queue.expire(token) == null && Arrays.equals(source,out.toByteArray()));
            }
        }
    }

    private static void realtimeVideo() {
        PlaybackBuffer q = new PlaybackBuffer();
        PlaybackBuffer.Source realtime = PlaybackBuffer.Source.REALTIME;
        Object rt = new Object(), next = new Object(), direct = new Object();
        byte[] quarter = new byte[12000], tiny = {3, 4}, empty = {};
        // 153 forwarded personal realtime frames immediately with boost off.
        need(q.offer(rt, empty, false, realtime, 0) == empty && !q.pending(rt));
        need(q.offer(rt, quarter, false, false, 20) == null);
        need(q.waitMs(rt) == 80 && q.pending(rt));
        need(Arrays.equals(q.expire(rt), quarter) && q.expire(rt) == null);
        need(q.offer(rt, tiny, false, true, 100) == tiny && q.source(rt) == realtime);
        q.underrun(rt);
        need(q.offer(rt, empty, true, false, 101) == empty);
        // Direct and takeover streams share the queue but never the risk.
        need(q.offer(direct, quarter, false, true, 200) == null && q.waitMs(direct) == 80);
        need(q.offer(next, tiny, false, realtime, 300) == null && q.waitMs(next) == 240);
        need(q.expire(direct) == null && !q.pending(direct));
        need(Arrays.equals(q.offer(next, empty, true, false, 301), tiny));
        need(q.expire(next) == null);
        byte[] plenty = new byte[48 * 800];
        need(q.offer(rt, plenty, false, realtime, 500) == plenty && q.waitMs(rt) == 240);
        need(q.offer(rt, empty, true, false, 501) == empty);
        need(q.offer(direct, plenty, false, true, 600) == plenty);
        q.underrun(direct);
        need(q.offer(next, quarter, false, realtime, 800) == null && q.waitMs(next) == 160);
        need(q.offer(next, quarter, false, false, 1280).length == quarter.length * 2);
        need(q.offer(rt, tiny, false, realtime, 1400) == null && q.waitMs(rt) == 240);
        need(q.offer(direct, tiny, false, false, 1500) == tiny && q.expire(rt) == null);
        q.configure(true);
        need(q.offer(next, tiny, false, realtime, 1600) == null && q.waitMs(next) == 80);
        q.configure(false);
        need(q.expire(next) == null);
    }

    private static void deadlineRouting() {
        for (PlaybackBuffer.Source route : new PlaybackBuffer.Source[]{
                PlaybackBuffer.Source.DIRECT, PlaybackBuffer.Source.REALTIME}) {
            PlaybackBuffer q = new PlaybackBuffer();
            Object token = new Object(), replacement = new Object();
            byte[] tiny = {3,4}, reserve = new byte[48 * 250], empty = {};
            need(q.offer(token, tiny, false, route, 10) == null);
            need(q.deadline(token) == PlaybackBuffer.Deadline.MAIN);
            // The player deadline sees all fragments queued before it, not just the first.
            need(q.offer(token, Arrays.copyOf(reserve, reserve.length - 2), false, false, 11) == null);
            need(q.deadline(token) == PlaybackBuffer.Deadline.PLAYER);
            need(q.expire(token).length == reserve.length && q.expire(token) == null);
            need(q.deadline(token) == PlaybackBuffer.Deadline.STALE);
            need(q.offer(token, tiny, false, false, 100) == tiny);
            need(q.offer(replacement, tiny, false, route, 200) == null);
            need(q.deadline(replacement) == PlaybackBuffer.Deadline.MAIN);
            need(Arrays.equals(q.offer(replacement, empty, true, false, 201), tiny));
            need(q.expire(replacement) == null);
            need(q.offer(token, reserve, false, route, 300) == null);
            need(q.offer(replacement, reserve, false, route, 301) == null);
            need(q.deadline(token) == PlaybackBuffer.Deadline.STALE && q.expire(token) == null);
            q.configure(true);
            need(q.deadline(replacement) == PlaybackBuffer.Deadline.STALE);
            need(q.offer(token, reserve, false) == null && q.deadline(token) == PlaybackBuffer.Deadline.MAIN);
        }
    }

    public static void main(String[] args) {
        deadlineRouting();
        realtimeVideo();
        adaptiveVideo();
        splitBursts();
        PlaybackBuffer queue = new PlaybackBuffer();
        byte[] empty = new byte[0];
        byte[] tiny = {1,2};
        Object first = new Object(), next = new Object();
        need(queue.offer(first, tiny, false) == tiny);
        queue.configure(true);
        need(queue.offer(first, empty, false) == empty && !queue.pending(first));
        need(queue.offer(first, tiny, false) == null && queue.pending(first));
        need(Arrays.equals(queue.offer(first, empty, true), tiny));
        need(queue.expire(first) == null);
        need(queue.offer(next, tiny, false) == null && queue.expire(first) == null);
        need(Arrays.equals(queue.expire(next), tiny));
        need(queue.expire(next) == null && queue.offer(next, tiny, false) == tiny);
        need(queue.offer(first, tiny, false) == null);
        need(queue.offer(next, tiny, false) == null);
        need(queue.expire(first) == null && Arrays.equals(queue.expire(next), tiny));
        queue.configure(true);
        need(queue.offer(first, tiny, false) == null);
        queue.configure(false);
        need(queue.expire(first) == null && queue.offer(next, tiny, false) == tiny);

        byte[] phrase = new byte[PlaybackBuffer.BYTES + 12];
        for (int i = 0; i < phrase.length; i++) phrase[i] = (byte)(i * 17 + 3);
        for (int n : new int[] {2, 480, 1920, 7000, PlaybackBuffer.BYTES - 2}) {
            queue.configure(true);
            need(queue.offer(first, Arrays.copyOfRange(phrase,0,n), false) == null);
            need(Arrays.equals(phrase, queue.offer(first,
                    Arrays.copyOfRange(phrase,n,phrase.length), false)));
            need(queue.expire(first) == null);
        }
        queue.configure(true);
        byte[] threshold = new byte[PlaybackBuffer.BYTES];
        need(queue.offer(first, threshold, false) == threshold);
        byte[] quarter = Arrays.copyOf(phrase,12000);
        need(queue.offer(next, quarter, false, true) == null);
        need(Arrays.equals(queue.expire(next),quarter));
        need(queue.offer(first, quarter, false, false) == null);
        need(Arrays.equals(queue.offer(first, empty, true, false), quarter));
        byte[] video = Arrays.copyOf(phrase,19200);
        need(queue.offer(next, Arrays.copyOf(video,11998), false, true) == null);
        need(Arrays.equals(queue.offer(next, Arrays.copyOfRange(video,11998,19200), false, false), video));
        need(queue.waitMs(next) <= 150);
        need(queue.offer(first, tiny, false, true) == null);
        need(Arrays.equals(queue.offer(first, empty, true, true), tiny));
        need(queue.offer(next, tiny, false, true) == null);
        need(queue.offer(first, quarter, false, false) == null && queue.expire(next) == null);
        need(Arrays.equals(queue.expire(first), quarter));
        need(PlaybackBuffer.played(75904,75904) == 0);
        need(PlaybackBuffer.played(75904,78204) == 2300);
        need(PlaybackBuffer.played(75904,800) == 0);
        need(PlaybackBuffer.played(-1,3000) == 3000);
        need(PlaybackBuffer.played(Integer.MAX_VALUE,Integer.MIN_VALUE+10) == 11);
        need(PlaybackBuffer.WAIT_MS <= 300);
        // A direct video reply also arrives in bursts on the normal route.
        // No speaker boost, no modification of the bytes, no mixed answers.
        queue.configure(false);
        need(queue.offer(first, quarter, false, true) == null && queue.pending(first));
        byte[] joined = queue.offer(first, quarter, false, true);
        need(joined.length == 24000 && Arrays.equals(quarter,Arrays.copyOf(joined,12000)));
        need(Arrays.equals(quarter,Arrays.copyOfRange(joined,12000,24000)));
        need(queue.offer(next, tiny, false, true) == null);
        need(Arrays.equals(queue.offer(next, empty, true, true), tiny));
        need(queue.offer(first, tiny, false, true) == null);
        need(queue.offer(next, tiny, false) == tiny && queue.expire(first) == null);
        System.out.println("Playback preroll OK: exact threshold, splits, done, timer, replacement, opt-out");
    }
}
