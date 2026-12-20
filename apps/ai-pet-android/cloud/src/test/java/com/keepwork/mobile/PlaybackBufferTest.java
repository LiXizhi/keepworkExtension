package com.keepwork.mobile;

import java.util.Arrays;

public final class PlaybackBufferTest {
    private static void need(boolean check) {
        if (!check) throw new AssertionError();
    }

    public static void main(String[] args) {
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
        need(PlaybackBuffer.WAIT_MS <= 300);
        System.out.println("Playback preroll OK: exact threshold, splits, done, timer, replacement, opt-out");
    }
}
