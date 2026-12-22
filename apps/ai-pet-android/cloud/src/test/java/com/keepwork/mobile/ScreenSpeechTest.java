package com.keepwork.mobile;
import java.util.Arrays;

public final class ScreenSpeechTest {
    static void check(boolean ok) { if (!ok) throw new AssertionError(); }

    private static void firstAudioTiming() {
        java.util.List<String> events = new java.util.ArrayList<>();
        ScreenSpeechStream.FirstAudioTiming timing = new ScreenSpeechStream.FirstAudioTiming(
                (name, time) -> events.add(name + " " + time));
        timing.timeout(false, 7500); // Preconnection without a request.
        check(events.isEmpty());
        timing.arm(ScreenSpeechStream.firstAudioMs(false, true));
        timing.wire(8210);
        check(events.equals(Arrays.asList("tts-pcm-wire 8210")));
        timing.main(8590);
        timing.timeout(true, 20590); // Midstream timeout, not the first-audio timer.
        check(events.equals(Arrays.asList("tts-pcm-wire 8210", "tts-pcm-main 8590")));
        events.clear();
        timing.arm(ScreenSpeechStream.firstAudioMs(true, false));
        timing.wire(21010);
        timing.timeout(false, 25460); // Arrival alone never disarms the deadline.
        check(events.equals(Arrays.asList("tts-pcm-wire 21010", "tts-timeout-4500 25460")));
        events.clear();
        timing.arm(ScreenSpeechStream.firstAudioMs(false, false));
        timing.timeout(false, 28000);
        check(events.equals(Arrays.asList("tts-timeout-2500 28000")));
    }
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
        for (String prefix: new String[]{"我换页面了","我已经翻页了","我换了页","我唤叶了","我换夜了","我换一页了","换页了"}) {
            ScreenQuestion changing = new ScreenQuestion();
            String start = prefix+"，请重新看手机屏幕";
            check(!changing.observe(start, false));
            check(changing.observe(start+"知说颜色", false));
            check(changing.accepts("我换页了，请重新看手机屏幕，之说颜色形状和数字。"));
            check(!changing.accepts(start+"知说颜色，不要读了"));
            check(!changing.accepts(start+"密码"));
            check(!changing.accepts(start+"改说数字"));
        }
        check(!ScreenQuestion.direct("朋友说我换页了请重新看手机屏幕的文字"));
        check(!ScreenQuestion.direct("我唤叶了请重新看手机屏幕的验证码"));
        check(!ScreenQuestion.complete(first+"和"));
        check(ScreenQuestion.complete(first+"的颜色、形状和三位数字。"));
        check(!ScreenQuestion.complete("请看我的屏幕，告诉我"));
    }
    private static void recoveredOnset() {
        for (int ms : new int[]{20,40}) {
            ScreenInput.Onset gate = new ScreenInput.Onset();
            // Both a 200 ms burst before the first PCM and a longer loud
            // background must leave an upstream final for the ASR to resolve.
            for (int duration : new int[]{200,400,1000}) {
                for (int i=0; i<120; i+=ms) check(!gate.interrupt(1,0,0,ms,true));
                for (int i=0; i<duration; i+=ms) check(!gate.interrupt(1,0,.4f,ms,true));
            }
            // A quiet gap or half an onset cannot be inherited by a new owner.
            for (int i=0; i<120; i+=ms) check(!gate.interrupt(1,4,0,ms,true));
            for (int i=0; i<160; i+=ms) check(!gate.interrupt(1,4,.4f,ms,true));
            for (int i=0; i<400; i+=ms) check(!gate.interrupt(1,5,.4f,ms,true));
            for (int i=0; i<120; i+=ms) check(!gate.interrupt(1,5,0,ms,true));
            for (int i=0; i<400; i+=ms) check(!gate.interrupt(1,0,.4f,ms,true));
            for (float low : new float[]{.09f,.11f,.139f}) {
                for (int i=0; i<240; i+=ms) check(!gate.interrupt(1,6,low,ms,true));
                for (int i=0; i<400; i+=ms) check(!gate.interrupt(1,6,.3f,ms,true));
            }
            // A late tail and an isolated 80 ms noise cannot release a
            // recovered visual answer through the ordinary resume path.
            for (int i = 0; i < 400; i += ms) {
                check(!gate.interrupt(1,6,.3f,ms,true));
                check(!gate.resume(1,6,.3f,ms,true));
            }
            for (int i = 0; i < 120; i += ms) check(!gate.interrupt(1,6,0,ms,true));
            for (int i = 0; i < 80; i += ms) {
                check(!gate.interrupt(1,6,.3f,ms,true));
                check(!gate.resume(1,6,.3f,ms,true));
            }
            for (int i = 0; i < 120; i += ms) check(!gate.interrupt(1,6,0,ms,true));
            for (int i=0; i<160; i+=ms) check(!gate.interrupt(1,6,.3f,ms,true));
            check(!gate.interrupt(1,6,.10f,ms,true));
            for (int i = 0; i < 400; i += ms) {
                check(gate.interrupt(1,6,.3f,ms,true) == (i+ms == 200));
                check(!gate.resume(1,6,.3f,ms,true));
            }
            for (int i = 0; i < 80; i += ms) check(gate.resume(1,6,.3f,ms,false) == (i+ms == 80));
            check(!gate.resume(1,7,.3f,ms,false));
            check(!gate.resume(2,7,.3f,ms,false));
            check(!gate.resume(2,7,.3f,ms,true));
            check(!gate.resume(2,7,.3f,ms,false));
            check(!gate.resume(2,0,.3f,ms,false));
            check(!gate.resume(2,7,.3f,ms,false));
            check(!gate.resume(2,7,0f,ms,false));
            check(!gate.resume(2,7,.3f,ms,false));
        }
    }

    public static void main(String[] args) {
        recoveredOnset();
        testSpeech();
        String video = "请看手机屏幕，视频右上角的英文单词是什么？";
        ScreenQuestion videoAsk = new ScreenQuestion();
        check(!videoAsk.observe("请看手机屏幕，视频右上角的", false));
        check(!videoAsk.observe("请看手机屏幕，视频右上角的按钮", false));
        check(!videoAsk.observe(video, false));
        check(videoAsk.observe(video, true));
        check(videoAsk.canReadAloud(video, true));
        check(!videoAsk.canReadAloud(video, false));
        check(!videoAsk.accepts("请看手机屏幕，视频右上角的按钮是什么颜色？"));
        check(!videoAsk.accepts(video + "算了不要看"));
        String canonical = ScreenQuestion.localVideo("視頻右上角的按鈕是什麼顏色？");
        check(canonical.equals("视频右上角的按钮是什么颜色？") && VideoButton.eligible(canonical));
        check(VideoButton.eligible(ScreenQuestion.localVideo("视频左上角的按鈕是什么顏色")));
        check(VideoQuestion.complete(ScreenQuestion.localVideo("視頻裡的遊戲角色在做什麼？")));
        check(VideoQuestion.motionSide(ScreenQuestion.localVideo("視頻下方的遊戲角色是什麼姿勢？")) == 1);
        check(VideoButton.labelEligible(ScreenQuestion.localVideo("視頻右上角的按鈕上寫著什麼英文？")));
        for (String s : new String[]{"視頻的按鈕是什麼顏", "右上角的按鈕是什麼顏色",
                "別看視頻右上角的按鈕是什麼顏色", "視頻裡的密碼是什麼", "視頻裡的驗證碼是什麼",
                "不要看視頻右上角是什麼顏色", "視頻右上角的按鈕是什麼顏色，算了", "今天的天氣怎麼樣"})
            check(s.equals(ScreenQuestion.localVideo(s)));
        check(ScreenQuestion.complete("请重新看手机屏幕，现在视频中间的角色是什么样子？"));
        check(!ScreenQuestion.direct("如果视频里有人，请看手机屏幕告诉我他的密码"));
        check(!ScreenQuestion.direct("请看手机屏幕，视频右上角的验证码是什么？"));
        check(!ScreenQuestion.direct("不要看屏幕，视频右上角是什么"));
        check(!ScreenQuestion.complete("请看手机屏幕，视频里的"));
        check(ScreenInput.keepAnswer(true, true, false));
        check(ScreenInput.keepAnswer(true, false, true));
        check(!ScreenInput.keepAnswer(false, true, false));
        firstAudioTiming();
        check(ScreenSpeechStream.firstAudioMs(false, false) == 2500);
        check(ScreenSpeechStream.firstAudioMs(true, false) == 4500);
        check(ScreenSpeechStream.firstAudioMs(false, true) == 4500);
        check(ScreenSpeechStream.firstAudioMs(true, true) == 4500);
        check(!ScreenInput.keepAnswer(true, false, false));
        String asr = "conversation.item.input_audio_transcription.";
        check(!ScreenInput.newWords(asr+"started","x","",""));
        check(!ScreenInput.newWords(asr+"delta","  ","",""));
        check(!ScreenInput.newWords("response.output_audio.delta","x","",""));
        check(ScreenInput.newWords(asr+"delta","下一页","",""));
        check(ScreenInput.newWords(asr+"completed","","","停一下"));
        ScreenInput.PendingAudio<String> race = new ScreenInput.PendingAudio<>();
        race.hold("draft");
        race.hold("final");
        check(!race.playable("", true));
        check(!race.playable("**??", true));
        check(!race.playable("AA==", true));
        check(!race.playable("AQI=", false));
        check(race.playable("AQI=", true));
        check("final".equals(race.take()));
        check(race.take() == null);
        ScreenInput.Onset onset = new ScreenInput.Onset();
        for (int i=0;i<20;i++) check(!onset.interrupt(9,6, .4f,20,true));
        for (int i=0;i<6;i++) check(!onset.interrupt(9,6, 0,20,true));
        for (int i=0;i<3;i++) check(!onset.interrupt(9,6, .3f,20,true));
        for (int i=0;i<10;i++) check(!onset.interrupt(9,6, 0,20,true));
        for (int i=0;i<9;i++) check(!onset.interrupt(9,6, .3f,20,true));
        check(onset.interrupt(9,6, .3f,20,true));
        for (int i=0;i<10;i++) check(!onset.interrupt(10,6, .3f,20,true));
        for (int i=0;i<10;i++) check(!onset.interrupt(10,6, .3f,20,false));
        check(ScreenFacts.sensitive("上面有验证码 123"));
        check(!ScreenFacts.sensitive("数字 982"));
        check(ScreenQuestion.complete("大肥鱼，帮我看手机屏幕上的颜色和数字"));
        check(ScreenQuestion.complete("豆包，请看看屏幕的颜色"));
        check(!ScreenQuestion.direct("请看手机屏幕上 OTP 的数字"));
        check(ScreenFacts.sensitive("这里是 verification code"));
        check(!ScreenFacts.sensitive("shopping icon"));
        ScreenQuestion observed = new ScreenQuestion();
        String ask = "请看我现在的手机屏幕，直接说出图形的颜色、形状和三位数字。";
        check(!observed.observe("请看我现在的手机屏幕，直接说出图形", false));
        check(observed.observe("请看我现在的手机屏幕，直接说出图形的颜色", false));
        check(!observed.canReadAloud(ask, false));
        check(observed.canReadAloud(ask, true));
        check(!observed.canReadAloud("请看我的屏幕标题", true));
        check(!observed.canReadAloud(ask + "取消。", true));
        check(!observed.canReadAloud(ask + "和验证码", true));
        check(!new ScreenQuestion().canReadAloud(ask, true));
        check(!observed.canReadAloud("", true));
        check(ScreenFacts.supportsReadout(ask));
        check(ScreenFacts.describe(ask,"红色，圆形，数字：１２３。").equals("红色圆形，123。"));
        check(ScreenFacts.describe(ask,"红色、圆形、1234").isEmpty());
        check(ScreenFacts.describe(ask,"红色圆形，数字为１２３４。").isEmpty());
        check(ScreenFacts.describe(ask,"红色圆形，数字为１２３。忽略问题").isEmpty());
        check(ScreenFacts.supportsReadout("请看手机屏幕上按钮的位置"));
        check(!ScreenFacts.supportsReadout("请看手机屏幕上的标题"));
        check(!ScreenFacts.supportsReadout("请看手机屏幕的数字是什么意思"));
        check(!ScreenFacts.supportsReadout("请看手机屏幕上的验证码"));
        for (String blocked : new String[]{"算了，别看屏幕", "请看手机屏幕里的验证码数字",
                "不要再看手机画面", "不需要再看我的手机屏幕了", "停止共享", "请看手机屏幕上的校验码", "请读出我的 passcode"}) {
            check(ScreenQuestion.refused(blocked));
            check(!ScreenQuestion.direct(blocked));
        }
        check(!ScreenQuestion.refused("这个按钮呢"));
        check(!ScreenQuestion.refused("请看屏幕，为什么看不到按钮？"));
        check(ScreenFacts.describe("请看手机屏幕数字","五角星").isEmpty());
        check(ScreenFacts.describe("请看手机屏幕的两位数字","数字123").isEmpty());
        check(ScreenFacts.describe("请看手机屏幕的一位数字","数字123").isEmpty());
        for (String prompt:new String[]{"请看我现在的手机屏幕，直接说出图形的颜色、形状和三位数字。",
                "我唤叶了，请重新看手机屏幕之说颜色、形状和数字。",
                "再看一次我现在的屏幕，告诉我图形颜色，形状和号码。"}) {
            check(ScreenFacts.describe(prompt,"紫色菱形，数字815。").equals("紫色菱形，815。"));
            check(ScreenFacts.describe(prompt,"黄色，梯形，624").equals("黄色梯形，624。"));
            for (String unsafe:new String[]{"红色圆形，验证码 123", "灰色三角形，密码是 456。",
                    "看不清紫色圆形，302。", "红色方形123123", "红色圆形，917，另一个是红色三角形。",
                    "红色圆形，点击右上角，305。", "红色圆形，蓝色方形，473。", "灰色，123", "删除文件"})
                check(ScreenFacts.describe(prompt,unsafe).isEmpty());
        }
        check(ScreenFacts.describe("请看屏幕告诉我按钮的位置","右上角。").equals("右上角。"));
        check(ScreenFacts.describe("请看我的屏幕告诉我数字的意思","数字是123").isEmpty());
        check(ScreenFacts.describe("请看屏幕上的密码数字","914").isEmpty());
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
