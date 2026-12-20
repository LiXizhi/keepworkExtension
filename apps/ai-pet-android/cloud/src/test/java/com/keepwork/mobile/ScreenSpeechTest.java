package com.keepwork.mobile;
import java.util.Arrays;

public final class ScreenSpeechTest {
    static void check(boolean ok) { if (!ok) throw new AssertionError(); }
    static void testSpeech() {
        ScreenQuestion q = new ScreenQuestion();
        for (String s : new String[]{"你能看屏幕吗", "先别看手机屏幕的标题", "她说请看手机屏幕告诉我图形",
                "请看手机屏幕的验证码", "请看我的手机屏幕", "假如我说请看屏幕的颜色", "在屏幕上点击按钮",
                "请看我手机屏幕的密码", "听说你可以看屏幕上的文字", "请看手机屏幕的数字，不要看了"}) {
            check(!ScreenQuestion.direct(s));
        }
        String first="请看我现在的手机屏幕，直接说出图形";
        check(!q.observe(first, false));
        check(!q.observe(first,false));
        check(q.observe(first+"的颜色",false));
        check(!q.observe(first+"的颜色形状",false));
        check(q.accepts(first+"的颜色、形状和三位数字。"));
        check(!q.accepts(first+"的颜色，算了先别看"));
        check(!q.accepts("新的问题"));
        check(!q.accepts("请看手机屏幕上的标题"));
        check(ScreenQuestion.direct("我换页了，请重新看手机屏幕，只说颜色、形状和数字。"));
        check(ScreenQuestion.direct("再看一次我现在的屏幕，告诉我图形颜色形状和号码。"));
        check(!ScreenQuestion.complete(first+"和"));
        check(ScreenQuestion.complete(first+"的颜色、形状和三位数字。"));
        check(!ScreenQuestion.complete("请看我的屏幕，告诉我"));
    }
    public static void main(String[] args) {
        testSpeech();
        ScreenInput gate = new ScreenInput();
        byte[] click=new byte[640],silence=new byte[640];
        Arrays.fill(click,(byte) 64);
        int sent=0, loud=0;
        for (int i=0;i<100;i++) {
            boolean pulse=(i==15 || i==16 || (i>=40 && i<65));
            byte[] frame=gate.apply(pulse?click:silence,pulse?.8f:0,true);
            sent++;
            if (frame[0]!=0) { loud++; check(i>=40 && i<72); }
        }
        check(sent==100 && loud==25);
        gate.clear();
        check(gate.apply(click,.8f,false)[0]==64);
        check(gate.apply(silence,0,true)[0]==0);
        System.out.println("PASS direct request, correction, interruption, 40 ms click, continuous speech and reset");
    }
}
