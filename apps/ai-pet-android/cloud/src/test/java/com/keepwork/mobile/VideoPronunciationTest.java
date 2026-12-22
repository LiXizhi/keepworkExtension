package com.keepwork.mobile;

import java.util.Arrays;

/** Synthetic bytes and an explicit monotonic clock. No audio device or TTS connection. */
public final class VideoPronunciationTest {
    private static void check(boolean ok, String message) {
        if (!ok) throw new AssertionError(message);
    }

    private static void erased(byte[] data) {
        for (byte value : data) check(value == 0, "retained PCM");
    }

    private static void vocabulary() {
        VideoPronunciation cache = new VideoPronunciation();
        String[] words = {"红色。", "橙色。", "黄色。", "绿色。", "蓝色。", "紫色。", "粉色。"};
        byte[][] samples = new byte[words.length][];
        for (int i = 0; i < words.length; i++) {
            check(VideoPronunciation.color(words[i]) == i, words[i]);
            check(cache.copy(i, 0) == null, "initial miss");
            samples[i] = new byte[]{(byte) (i + 1), -1};
            cache.put(i, samples[i], 0);
        }
        for (String other : new String[]{null, "", "红", "红色", "红色.", "红色！", "红色。\n",
                " 红色。", "红色。 ", "红色。蓝色。", "蓝\u200b色。", "紅色。", "绿色？", "粉红色。",
                "黑色。", "白色。", "灰色。", "蓝色的。", "按钮是红色。", "标志是GO。", "GO", "未确认。"})
            check(VideoPronunciation.color(other) == -1, "unexpected key");
        for (int i = 0; i < words.length; i++) {
            byte[] copy = cache.copy(i, 1);
            check(copy != samples[i] && Arrays.equals(copy, samples[i]), "isolated sound");
            copy[0] = 0;
            check(cache.copy(i, 1)[0] == i + 1, "copy cannot mutate owner");
        }
        cache.clear();
        cache.clear();
        for (int i = 0; i < words.length; i++) {
            erased(samples[i]);
            check(cache.copy(i, 1) == null, "cleared entry");
        }
    }

    private static void bounds() {
        VideoPronunciation cache = new VideoPronunciation();
        check(VideoPronunciation.MAX_BYTES == 72000, "byte budget");
        byte[] largest = new byte[72000];
        Arrays.fill(largest, (byte) 4);
        cache.put(0, largest, 0);
        cache.put(0, null, 0);
        for (int size : new int[]{0, 1, 3, 71999, 72001, 72002}) {
            byte[] invalid = new byte[size];
            Arrays.fill(invalid, (byte) 7);
            cache.put(0, invalid, 0);
            erased(invalid);
        }
        for (int key : new int[]{Integer.MIN_VALUE, -1, 28, Integer.MAX_VALUE}) {
            byte[] invalid = {5, 6};
            cache.put(key, invalid, 0);
            erased(invalid);
            check(cache.copy(key, 0) == null, "invalid key");
        }
        check(Arrays.equals(largest, cache.copy(0, 0)) && largest[0] == 4, "valid maximum");
        byte[] next = {1, 2};
        cache.put(0, next, 1);
        erased(largest);
        byte[] copy = cache.copy(0, 1);
        cache.clear();
        erased(next);
        check(Arrays.equals(copy, new byte[]{1, 2}), "independent playback");
    }

    private static void expiry() {
        VideoPronunciation cache = new VideoPronunciation();
        check(VideoPronunciation.TTL_MS == 120000L, "time budget");
        byte[] first = {1, 2}, second = {3, 4}, third = {5, 6};
        cache.put(0, first, 0);
        cache.put(1, second, 1);
        check(cache.copy(0, 119999) != null, "before deadline");
        check(cache.copy(0, 120000) == null, "deadline is exclusive");
        erased(first);
        check(cache.copy(1, 120000) != null, "separate deadlines");
        cache.put(2, third, 120001);
        erased(second);
        cache.expire(240001);
        erased(third);
        check(cache.copy(2, 240001) == null, "scheduled eviction");
        byte[] late = {7, 8};
        cache.put(3, late, Long.MAX_VALUE - 1);
        check(cache.copy(3, Long.MAX_VALUE) != null, "no expiration overflow");
        check(cache.copy(3, 0) == null, "clock moved backwards");
        erased(late);
        byte[] invalid = {1, 2};
        cache.put(4, invalid, -1);
        erased(invalid);
        check(cache.copy(4, 0) == null, "invalid time");
    }

    private static void fixedLabels() {
        VideoPronunciation cache = new VideoPronunciation();
        String[] words = {"GO", "OK", "LIVE", "PLAY", "STOP", "NEXT", "HOME", "MENU", "BACK", "SKIP",
                "AUTO", "MUTE", "LOOP", "START", "PAUSE", "REPLAY", "RETRY"};
        byte[][] audio = new byte[words.length][];
        for (int i = 0; i < words.length; i++) {
            int slot = VideoPronunciation.label("标志是" + words[i] + "。");
            check(slot >= 7 && slot < 24 && cache.copy(slot, i) == null, "distinct label");
            check(VideoPronunciation.limit(slot) == 144000, "unchanged label limit");
            audio[i] = new byte[]{(byte)(i+1), 1};
            cache.put(slot, audio[i], i);
            check(Arrays.equals(cache.copy(slot, i), audio[i]), "fixed readout");
            if (i >= 7) erased(audio[i-7]);
        }
        for (String other : new String[]{null, "", "GO", "标志是ok。", "标志是STOP！", "标志是 STOP。",
                "标志是MENU。再见", "标志是PLAY。\n", "标志是G0。", "标志是OPEN。", "红色。"})
            check(VideoPronunciation.label(other) == -1, "untrusted label");
        cache.put(0, new byte[]{1,2}, 18);
        erased(audio[10]);
        cache.put(0, new byte[]{3,4}, 19);
        check(audio[11][0] == 12, "replace, do not evict a second sound");
        cache.clear();
        for (byte[] clip : audio) erased(clip);
    }

    private static void sharedBudget() {
        VideoPronunciation cache = new VideoPronunciation();
        int pose = VideoPronunciation.pose("上身接近水平。");
        int label = VideoPronunciation.label("标志是PLAY。");
        check(VideoPronunciation.limit(pose)==144000 && VideoPronunciation.limit(label)==144000
                && VideoPronunciation.limit(6)==72000, "limits");
        byte[] labelVoice = new byte[90000];
        Arrays.fill(labelVoice,(byte)7);
        cache.put(label,labelVoice,0);
        check(Arrays.equals(labelVoice,cache.copy(label,1)), "complete spoken label");
        cache.clear();
        erased(labelVoice);
        byte[][] small = new byte[7][72000];
        for (int i = 0; i < small.length; i++) {
            Arrays.fill(small[i],(byte)9);
            cache.put(i, small[i], i);
        }
        byte[] speech = new byte[144000];
        Arrays.fill(speech,(byte)3);
        cache.put(pose, speech, 9);
        erased(small[0]);
        erased(small[1]);
        check(small[2][0] == 9 && Arrays.equals(speech,cache.copy(pose,10)), "two evictions");
        byte[] tooLong = new byte[144002];
        Arrays.fill(tooLong,(byte)1);
        cache.put(pose,tooLong,11);
        erased(tooLong);
        check(speech[0]==3,"oversize did not replace a valid phrase");
        check(cache.copy(pose,120009)==null,"no TTL extension");
        erased(speech);
        for (byte[] old : small) erased(old);
    }

    private static void leaningPhrases() {
        VideoPronunciation cache = new VideoPronunciation();
        int left = VideoPronunciation.pose("上身向画面左侧倾斜。");
        int right = VideoPronunciation.pose("上身向画面右侧倾斜。");
        check(left != right && VideoPronunciation.limit(left) == 192000
                && VideoPronunciation.limit(right) == 192000, "four seconds for either lean");
        check(VideoPronunciation.limit(VideoPronunciation.pose("站着。")) == 144000, "standing limit");
        // Adding the second lean evicts two whole sounds and leaves exactly 504000 bytes.
        int[] keys = {0, 1, 2, 3, left, right};
        byte[][] clips = {new byte[72000], new byte[72000], new byte[72000], new byte[48000],
                new byte[192000], new byte[192000]};
        for (int i = 0; i < keys.length; i++) {
            Arrays.fill(clips[i], (byte)(i + 1));
            cache.put(keys[i], clips[i], i);
        }
        erased(clips[0]);
        erased(clips[1]);
        for (int i = 2; i < keys.length; i++)
            check(clips[i][0] == i + 1 && Arrays.equals(cache.copy(keys[i], 6), clips[i]), "whole sound");
        for (int key : new int[]{left, right}) {
            byte[] oversized = new byte[192002];
            Arrays.fill(oversized, (byte)7);
            cache.put(key, oversized, 7);
            erased(oversized);
        }
        check(clips[2][0] == 3, "rejected sound did not evict an older entry");
        cache.put(4, new byte[]{1, 2}, 8);
        erased(clips[2]);
        check(clips[3][0] == 4, "only the oldest sound evicted for one more sample");
        check(Arrays.equals(cache.copy(left, 120003), clips[4]) && clips[4][0] == 5
                && cache.copy(left, 120004) == null, "left expires");
        erased(clips[4]);
        check(Arrays.equals(cache.copy(right, 120004), clips[5]) && clips[5][0] == 6
                && cache.copy(right, 120005) == null, "right expires");
        erased(clips[5]);
        cache.clear();
    }

    public static void main(String[] args) {
        sharedBudget();
        leaningPhrases();
        VideoPronunciation cache = new VideoPronunciation();
        for (String word : new String[]{"站着。","上身接近水平。","上身向画面左侧倾斜。","上身向画面右侧倾斜。"}) {
            int slot = VideoPronunciation.pose(word);
            check(slot >= 24 && slot < 28 && cache.copy(slot, 2) == null, "distinct fixed pose");
            cache.put(slot, new byte[]{1,2}, 2);
            check(cache.copy(slot, 2).length == 2, "pose available");
        }
        cache.clear();
        for (String word : new String[]{null,"站着","上身接近水平。别的","上身向画面右侧倾斜。\n","蓝色。","他站着。"})
            check(VideoPronunciation.pose(word) == -1,"other speech");
        vocabulary();
        fixedLabels();
        bounds();
        expiry();
        System.out.println("PASS exact colors and labels, PCM ownership, limits, expiry and erasure");
    }
}
