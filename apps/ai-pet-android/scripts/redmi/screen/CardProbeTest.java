package com.keepwork.mobile;

/** JVM-only. Not included in the card APK. */
public final class CardProbeTest {
    private static void check(boolean value) {
        if (!value) throw new AssertionError();
    }
    public static void main(String[] ignored) {
        int[] waves = {1,2,3,2,3};
        check(CardProbe.MAX_TURNS == waves.length);
        for (int i=0; i<waves.length; ++i) check(CardProbe.wav(i+1) == waves[i]);
        CardProbe.Selection<Integer> tile = new CardProbe.Selection<>();
        check(!tile.ready(null));
        tile.add(1);
        tile.add(1);
        check(!tile.ready(null) && !tile.ready(2) && tile.ready(1));
        tile.add(2);
        check(tile.ambiguous && !tile.ready(1));
        CardProbe.Selection<Integer> bad = new CardProbe.Selection<>();
        bad.add(null);
        check(bad.ambiguous && !bad.ready(null));
        String tail = "了，请重新看手机屏幕，只说颜色、形状和数字。";
        check(CardProbe.promptFlags(2,"我换页"+tail).equals("ASR wav=2 page=1 night=0 liquid=0 screen=1 phone=1 again=1"));
        check(CardProbe.promptFlags(2,"我换夜"+tail).equals("ASR wav=2 page=0 night=1 liquid=0 screen=1 phone=1 again=1"));
        check(CardProbe.promptFlags(2,"我换液"+tail.replace("屏幕","画面")).equals("ASR wav=2 page=0 night=0 liquid=1 screen=0 phone=1 again=1"));
        check(CardProbe.promptFlags(1,"请看我现在的手机屏幕，直接说出图形的颜色、形状和三位数字。").contains("screen=1 phone=1"));
        check(CardProbe.promptFlags(3,"再看一次我现在的屏幕，告诉我图形颜色、形状和号码。").contains("screen=1 phone=0"));
        check(CardProbe.promptFlags(3,"不匹配的测试句").isEmpty());
        check(CardProbe.promptFlags(1,"我换夜"+tail).isEmpty());
        check(CardProbe.promptFlags(0,"我换页"+tail).isEmpty());
        check(CardProbe.promptFlags(2,"我换页"+tail+"示例文字").indexOf("示例文字") == -1);
        System.out.println("PASS unique tile, bounded WAV order and fixed ASR categories");
    }
}
