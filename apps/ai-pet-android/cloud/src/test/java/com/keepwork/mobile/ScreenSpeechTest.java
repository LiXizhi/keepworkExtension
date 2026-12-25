package com.keepwork.mobile;
import java.util.Arrays;

public final class ScreenSpeechTest {
    static void check(boolean ok) { if (!ok) throw new AssertionError(); }

    private static void lateVideoAudio() {
        for (int flags = 0; flags < 16; ++flags) {
            ScreenInput.PendingAudio<String> race = new ScreenInput.PendingAudio<>();
            if ((flags & 8) != 0) race.realtimeDone();
            boolean keep = race.awaitRealtime((flags & 1) != 0, (flags & 2) != 0, (flags & 4) != 0);
            check(keep == (flags == 7) && race.realtimeOnly() == keep);
            check(race.waitingForWrite(false) == keep && !race.waitingForWrite(true));
        }
        for (boolean failedFirst : new boolean[]{false, true}) {
            ScreenInput.PendingAudio<String> race = new ScreenInput.PendingAudio<>();
            race.hold("文字");
            if (failedFirst) {
                check(race.awaitRealtime(true,true,true));
                check(!race.awaitRealtime(true,true,true));
                check("文字".equals(race.take()));
            }
            check(!race.playable("AA==",true) && !race.playable("AQI=",false));
            check(race.playable("AQI=",true));
            check(failedFirst ? race.take() == null : "文字".equals(race.take()));
            check(race.take() == null);
            race.realtimeDone();
            check(!race.realtimeOnly() && !race.awaitRealtime(true,true,true));
        }
        check(!VideoFallback.soleSpeaker(false,null));
        check(VideoFallback.soleSpeaker(true,null));
        check(VideoFallback.soleSpeaker(true,VideoFallback.UNCLEAR));
        check(ScreenSpeechStream.firstAudioMs(VideoFallback.soleSpeaker(false,VideoFallback.UNCLEAR),true) == 5500);
    }

    private static void postShareCaptions() {
        for (boolean early : new boolean[]{false, true}) {
            ScreenSpeechStream.PostShare chat = new ScreenSpeechStream.PostShare(4);
            check(chat.current(4,true) && !chat.current(3,true) && !chat.current(4,false));
            if (early) check(chat.waitForText());
            check(chat.received("三加五等于八。"));
            check(chat.prepareFailed() == early);
            check(!chat.waitForText());
            check(chat.takeCaption(true, false, true));
            check(!chat.takeCaption(true, false, true));
        }
        for (int flags = 0; flags < 8; flags++) {
            ScreenSpeechStream.PostShare chat = new ScreenSpeechStream.PostShare(2);
            check(chat.received("八"));
            check(chat.takeCaption((flags & 1) != 0, (flags & 2) != 0, (flags & 4) != 0) == (flags == 5));
        }
        for (String text : new String[]{null,"","  ","我的验证码是1234","共享口令","密码","1234567890".repeat(10)}) {
            ScreenSpeechStream.PostShare chat = new ScreenSpeechStream.PostShare(7);
            check(chat.waitForText() && !chat.received(text) && !chat.takeCaption(true, false, true));
        }
        ScreenSpeechStream.PostShare none = new ScreenSpeechStream.PostShare(0);
        check(!none.current(0,true) && !none.takeCaption(true, false, true));
    }

    private static void refusedSynthesis() {
        String denied = "语音服务拒绝了合成请求，请核对个人音色权限和可用额度";
        ScreenSpeechStream.Result refused = ScreenSpeechStream.Result.error(true, false, 0, 2, "error", denied);
        check(refused == ScreenSpeechStream.Result.REFUSED);
        for (ScreenSpeechStream.Result result : new ScreenSpeechStream.Result[]{
                ScreenSpeechStream.Result.error(false, false, 0, 2, "error", denied),
                ScreenSpeechStream.Result.error(true, true, 0, 2, "error", denied),
                ScreenSpeechStream.Result.error(true, false, 2, 2, "error", denied),
                ScreenSpeechStream.Result.error(true, false, 0, 3, "error", denied),
                ScreenSpeechStream.Result.error(true, false, 0, 2, "other", denied),
                ScreenSpeechStream.Result.error(true, false, 0, 2, "error", null),
                ScreenSpeechStream.Result.error(true, false, 0, 2, "error", 403),
                ScreenSpeechStream.Result.error(true, false, 0, 2, "error", denied + " "),
                ScreenSpeechStream.Result.error(true, false, 0, 2, "error", "个人豆包语音不可用，请检查网络、服务开通和额度")}) {
            check(result == ScreenSpeechStream.Result.FAILED);
        }
        for (ScreenSpeechStream.Result result : ScreenSpeechStream.Result.values()) {
            for (int flags = 0; flags < 8; flags++) {
                boolean eligible = (flags & 1) != 0, chosen = (flags & 2) != 0, sole = (flags & 4) != 0;
                check(result.explainRefusal(eligible, chosen, sole) == (result == refused && flags == 5));
            }
        }
    }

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
    private static void pcmBatches() throws Exception {
        // The reader posts exactly once on transition to pending. A same-reader
        // "done" must follow every delivery, even if the UI is still rendering.
        ScreenSpeechStream.PendingPcm queue = new ScreenSpeechStream.PendingPcm();
        byte[] pair = {1,2};
        int total = 12000;
        for (int i = 0; i < 4; i++) {
            pair[0] = (byte)(i+1);
            check(queue.offer(pair,total+=2) == (i==0 ? 1 : 0));
        }
        Arrays.fill(pair,(byte)0);
        ScreenSpeechStream.PendingPcm.Batch batch = queue.take();
        check(batch.total == total && queue.take() == null);
        check(Arrays.equals(java.util.Base64.getDecoder().decode(batch.delta),
                new byte[]{1,2,2,2,3,2,4,2}));
        check(queue.offer(new byte[]{9,10},total+=2)==1);
        check(Arrays.equals(java.util.Base64.getDecoder().decode(queue.take().delta),new byte[]{9,10}));
        check(queue.take()==null);
        for (boolean cancel : new boolean[]{false,true}) {
            for (int length : new int[]{2,12000,65536}) {
                ScreenSpeechStream.PendingPcm pending = new ScreenSpeechStream.PendingPcm();
                int limit = length == 65536 ? 1 : 4;
                byte[] bytes = new byte[length];
                for (int i=0;i<limit;i++) check(pending.offer(bytes,(i+1)*length)==(i==0 ? 1 : 0));
                java.util.concurrent.FutureTask<Integer> blocked = new java.util.concurrent.FutureTask<>(
                        () -> pending.offer(bytes,(limit+1)*length));
                Thread reader = new Thread(blocked);
                reader.start();
                if (cancel) {
                    pending.close();
                    check(blocked.get(2,java.util.concurrent.TimeUnit.SECONDS)==-1);
                    check(pending.take()==null && pending.offer(bytes,length)==-1);
                } else {
                    check(pending.take().total==limit*length);
                    check(blocked.get(2,java.util.concurrent.TimeUnit.SECONDS)==1);
                    check(pending.take().total==(limit+1)*length && pending.take()==null);
                }
            }
        }
    }
    static void testSpeech() {
        // PCM that keeps arriving beyond the old 12 s cutoff is still
        // playable. A gap or the absolute deadline cannot revive a turn.
        ScreenSpeechStream.PacketWindow packets = new ScreenSpeechStream.PacketWindow();
        int bytes = 0;
        for (long at = 704562; at <= 716562; at += 1500)
            check(packets.next(at,bytes += 12000) > 0);
        check(packets.next(716564,bytes += 12000) > 0);
        check(packets.next(721500,bytes += 12000) > 0);
        check(packets.next(722562,bytes + 12000) == 0);
        packets = new ScreenSpeechStream.PacketWindow();
        check(packets.next(1000,6000) <= 6000 && packets.next(7000,12000) == 0);
        // Only an established slow stream earns slack. One small fragment,
        // on-time delivery or a delayed "done" never moves the hard limit.
        packets = new ScreenSpeechStream.PacketWindow();
        check(packets.next(0,12000)==6000);
        check(packets.next(1500,18000)==6000);
        check(packets.next(2100,36000)==6000);
        long gap = packets.next(2800,48000);
        check(gap > 6000 && gap <= 8500);
        check(packets.next(9100,60000)>0);
        check(packets.next(17000,72000)==1000);
        check(packets.next(18000,84000)==0);
        packets = new ScreenSpeechStream.PacketWindow();
        check(packets.next(1000,12000)==6000 && packets.next(7000,24000)==0);
        packets = new ScreenSpeechStream.PacketWindow();
        check(packets.next(1000,12000)==6000 && packets.next(1400,48000)==6000);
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

    private static void recoveredRecall() {
        String prompt = "刚才那一帧里有什么？";
        for (int ms : new int[]{20,40}) for (boolean hasFact : new boolean[]{true,false}) {
            Object owner = new Object();
            VideoContext memory = new VideoContext();
            if (hasFact) memory.remember(owner,3,1,100,"吐槽一下这段视频","猫|睡觉|客厅");
            VoiceRecovery local = new VoiceRecovery();
            long id = local.request(200, () -> true);
            check(local.claim(id,300));
            ScreenQuestion question = new ScreenQuestion();
            check(question.observe(prompt,true) && question.canReadAloud(prompt,true));
            check(VideoCommentary.recallOnly(prompt));
            check(hasFact == !memory.recall(owner,3,1,301,prompt).isEmpty());
            ScreenInput.Onset gate = new ScreenInput.Onset();
            // Either a hit or a no-data readout is pending. Simulate a
            // short sound while waiting 520 ms for the first packet.
            for (int t=0; t<520; t+=ms) {
                float rms = t >= 200 && t < 280 ? .25f : 0f;
                check(!gate.resume(3,id,rms,ms,true));
                check(!gate.interrupt(3,id,rms,ms,true));
            }
            check(local.ownsTurn() && !local.confirmWords(830,prompt,prompt));
            for (int t=0; t<80; t+=ms) check(gate.resume(3,id,.25f,ms,false)==(t+ms==80));
            check(local.release(id));
        }
    }

    private static void recoveredVideoWording() {
        String typo = "这段视频效点在哪儿";
        check(!ScreenQuestion.complete(typo) && ScreenQuestion.refusedTool(typo));
        for (String[] pair : new String[][]{
                {typo, "这段视频笑点在哪儿"},
                {"這段視頻，效點在哪兒？", "这段视频，笑点在哪儿？"},
                {"这个视频的效点在哪里?", "这个视频的笑点在哪里?"},
                {"给这个镜头配具台词", "给这个镜头配具台词"},
                {"給這個鏡頭，配具臺詞。", "给这个镜头，配具台词。"}}) {
            String heard = ScreenQuestion.localVideo(pair[0]);
            check(heard.equals(pair[1]) && VideoCommentary.accepts(heard));
            check(!ScreenInvitation.requested(heard));
            ScreenQuestion question = new ScreenQuestion();
            check(!question.observe(heard,false) && question.observe(heard,true));
            check(!question.canReadAloud(heard,false) && question.canReadAloud(heard,true));
        }
        for (String s : new String[]{"效点在哪儿", "这个效点在哪儿", "这段视频效点在", "这段视频特效点在哪儿",
                "刚才的" + typo, typo + typo, "別看這段視頻效點在哪兒", typo + "，取消", typo + "，点击发送",
                typo + "，读验证码", "给这个配具台词", "给这个镜头配具", "给这个镜头配具台词给这个镜头配具台词",
                "給這個鏡頭配具臺詞，停止共享", "给这个镜头配具台词，发给朋友"}) {
            check(s.equals(ScreenQuestion.localVideo(s)) && !ScreenQuestion.complete(s)
                    && ScreenQuestion.refusedTool(s));
        }
    }

    private static void fixedVideoReplies() {
        String overview = "视频里有什么？", question = "视频里这只玩偶在干嘛";
        String old = "两个玩偶|并排坐着|排椅";
        check(VideoQuestion.wholeScene(overview) && VideoQuestion.answer(overview, "没看清").isEmpty());
        check(VideoFallback.rejectNonliteral(overview, false, true, false));
        check(!VideoFallback.rejectNonliteral("视频右上角的英文单词是什么", false, true, false));
        check(VideoFallback.UNCLEAR.allowCaption(overview, VideoFallback.UNCLEAR.words));
        check(!VideoFallback.UNCLEAR.allowCaption(overview, old));
        check(!VideoFallback.UNCLEAR.allowCaption("停止共享", VideoFallback.UNCLEAR.words));
        VideoFallback ambiguous = VideoFallback.commentary(question, old, "");
        check(ambiguous.stage.equals("screen-video-ambiguous") && ambiguous.discardFrame);
        check(ambiguous.allowCaption(question, ambiguous.words) && !ambiguous.words.contains("并排坐着"));
        check(VideoFallback.commentary(question, "没看清", old) == VideoFallback.UNCLEAR);
        check(VideoFallback.commentary(question, "", old).discardFrame);
        check(!VideoFallback.commentary("这段视频刚才发生了什么变化", old, "").discardFrame);
        for (String kind : new String[]{"stop_and_flush_playback", "subtitle", "audio_pcm24k_b64", "playback_done"}) {
            check(VideoFallback.blockOutput(true, kind, false, false));
            check(!VideoFallback.blockOutput(false, kind, false, false));
        }
        check(!VideoFallback.blockOutput(true, "subtitle", true, false));
        check(!VideoFallback.blockOutput(true, "stop_and_flush_playback", false, true));
        for (String kind : new String[]{"phone_screen_call", "pause_capture", "session_ready"})
            check(!VideoFallback.blockOutput(true, kind, false, false));
    }

    public static void main(String[] args) throws Exception {
        fixedVideoReplies();
        String story = "这段视频里发生了什么事？";
        String reply = "只看到这帧，几个角色并排坐着。";
        check(ScreenSpeechStream.allowVideoCaption(story,reply));
        for (String q : new String[]{"", "视频", "把这个视频发给我", "视频的字幕是什么", "看一下屏幕上的验证码"})
            check(!ScreenSpeechStream.allowVideoCaption(q,reply));
        for (String s : new String[]{"", "  ", "验证码是123456", "账号密码", new String(new char[97]).replace('\0','猫')})
            check(!ScreenSpeechStream.allowVideoCaption(story,s));
        pcmBatches();
        recoveredVideoWording();
        recoveredRecall();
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
        postShareCaptions();
        lateVideoAudio();
        refusedSynthesis();
        firstAudioTiming();
        // At 4.2 s the relay already has decoded speech but the first audio
        // frame can still be in transit. No extra time for an empty socket.
        check(ScreenSpeechStream.firstPacketGrace(4500, 0, 4500) == 0);
        check(ScreenSpeechStream.firstPacketGrace(4500, 4200, 4500) == 500);
        check(ScreenSpeechStream.firstPacketGrace(4500, 4200, 4980) == 20);
        check(ScreenSpeechStream.firstPacketGrace(4500, 4200, 5000) == 0);
        check(ScreenSpeechStream.firstPacketGrace(4500, 100, 4500) == 0);
        check(ScreenSpeechStream.firstPacketGrace(4500, 4499, 4500) == 799);
        check(ScreenSpeechStream.firstPacketGrace(4500, 4501, 4501) == 0);
        check(ScreenSpeechStream.firstPacketGrace(0, 4200, 4500) == 0);
        check(ScreenSpeechStream.firstPacketGrace(4500, 4499, 4498) == 0);
        check(ScreenSpeechStream.firstAudioMs(false, false) == 2500);
        check(ScreenSpeechStream.firstAudioMs(true, false) == 4500);
        check(ScreenSpeechStream.firstAudioMs(false, true) == 4500);
        // A sole verified video speaker needs to survive a late first packet
        // without delaying the parallel realtime path or resending text.
        check(ScreenSpeechStream.firstAudioMs(true, true) > 4500);
        check(ScreenSpeechStream.firstAudioMs(true, true) <= 5500);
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
        for (String chat : new String[]{"停止屏幕共享","请关闭手机屏幕共享","不要截屏","别共享屏幕",
                "我不想让你看屏幕","我没有叫你看屏幕","請關閉手機螢幕共享","刚才的画面里有什么",
                "请看屏幕，刚才的页面有什么","三加五等于几","今天天气怎么样","我喜欢蓝色"}) {
            check(ScreenQuestion.refusedTool(chat));
            check(!new ScreenQuestion().observe(chat,true));
        }
        for (String request : new String[]{"这个按钮呢","请看屏幕，为什么看不到按钮？","右上角的图标有什么用",
                "请看手机屏幕，视频菜单里有什么","给这个镜头配句台词","刚才那一帧里有什么？"})
            check(!ScreenQuestion.refusedTool(request));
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
