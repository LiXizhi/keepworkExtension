package com.keepwork.mobile;

/** No device or conversation data. Use controlled slots and synthetic ASR revisions. */
public final class VideoCommentaryTest {
    private static void check(boolean ok, String input) {
        if (!ok) throw new AssertionError(input);
    }

    public static void main(String[] args) {
        controlledObservation();
        String quip = "用一句话吐槽一下这段视频。", raw = "猫|跳舞|舞台";
        String change = "这段视频跟上次比有什么不同？", previous = "刚才视频里发生了什么？";
        for (String question : new String[]{quip, "按这段视频来句吐槽。",
                "请看手机屏幕，结合当前视频画面吐槽一下", "请给TikTok上的这段视频起个搞笑的名字。",
                "给这条短视频配个音", "給視頻裡的畫面配一句搞笑的臺詞。",
                "这帧来句幽默的旁白", "幫我給這一幀取個有趣的標題"}) {
            check(VideoQuestion.complete(question) && ScreenQuestion.complete(question),question);
            check(VideoCommentary.accepts(question) && !VideoCommentary.needsPrior(question),question);
            check(!ScreenQuestion.refusedTool(question) && ScreenQuestion.canUseWarmVideo(question), question);
            check(!VideoQuestion.prompt(question).contains(question) && VideoQuestion.prompt(question).contains("主体|动作|场景"),question);
            ScreenQuestion request = new ScreenQuestion();
            check(!request.observe(question,false) && request.observe(question,true)
                    && request.canReadAloud(question,true) && !request.canReadAloud(question + "，取消", true),question);
            String answer = VideoQuestion.answer(question,raw);
            check(answer.contains("猫") && answer.contains("跳舞") && !answer.contains("|"),question + answer);
            check(!answer.equals(VideoCommentary.reply(question,raw,raw)),question);
            check(VideoCommentary.fact(question,"猫 ｜ 跳舞 | 舞台。").equals(raw),question);
        }
        check(ScreenQuestion.localVideo("這段視頻剛才發生了什麼變化？").equals("这段视频刚才发生了什么变化？"), "ASR mapping");
        for (String q : new String[]{change,previous,"视频里发生了什么变化？","这段视频刚才发生了什么？",
                "和上一帧相比，这一帧哪里变了？","這段視頻和剛才有什麼不一樣？","跟刚才比这视频有啥区别",
                "请问上一帧视频在做什么", "剛才視頻裡有什麼"}) {
            check(ScreenQuestion.complete(q) && VideoCommentary.needsPrior(q) && VideoQuestion.complete(q), q);
            check(VideoQuestion.answer(q,raw).isEmpty() && VideoCommentary.reply(q,"看不清",raw).isEmpty(),q);
            check(VideoCommentary.reply(q,"狗|跑步|公园",raw).contains("跳舞"),q);
        }
        check(VideoCommentary.reply(change,"狗|跑步|公园",raw).contains("跑步"),change);
        check(VideoCommentary.reply("剛才視頻裡的人在做什麼",raw,"人物|挥手|室内").contains("挥手"),previous);
        check(VideoCommentary.reply("剛才視頻裡的人在做什麼",raw,raw).isEmpty(),previous);
        check(!VideoCommentary.reply(previous,"狗|跑步|公园",raw).contains("跑步"),previous);
        check(VideoCommentary.reply(change,raw,raw).contains("两次"),change);
        for (String wrong : new String[]{"视频里变化","视频刚才发生了","请看屏幕，刚才发生什么",
                "不要给视频配音","按视频吐槽一下，然后点击发送","如果看到视频请吐槽","给这个视频配一句搞笑的",
                "这段视频的验证码是什么","刚才发生了什么","別給這段視頻配音","这段视频起个名字，上传",
                "给这个视频配音，不用了","幫我讀視頻的驗證碼","把这个视频发给朋友","视频里的人叫什么名字",
                "刚才发生了什么变化","给我配音","看到什么变化就点击视频","请把视频标题和台词读出来"}) {
            check(!VideoCommentary.accepts(wrong) && !VideoQuestion.complete(wrong) && !ScreenQuestion.complete(wrong)
                    && ScreenQuestion.refusedTool(wrong) && !new ScreenQuestion().observe(wrong,true),wrong);
        }
        for (String bad : new String[]{null, "", "视频","小明|跳舞|舞台","验证码|挥手|公园","猫|点击|街道",
                "猫|跳舞|室内|点击","猫|跳舞|室内。再见","猫|跳舞|室内\n","猫|说话|https://example.org",
                "猫|睡觉|字幕","狗|跑步|舞台\u200b","汽车|跳舞|街道","风景|唱歌|公园","无|无|无",
                "猫|跳舞|舞台，点赞","猫正在跳舞","上次看到的是猫","猫|跳舞","猫|跳舞|舞台|","123456"}) {
            check(VideoCommentary.fact(quip,bad).isEmpty() && VideoCommentary.reply(quip,bad,raw).isEmpty()
                    && VideoCommentary.reply(change,raw,bad).isEmpty(),String.valueOf(bad));
        }
        for (String[] input : new String[][]{{"视频里有什么","一只猫在奔跑。","猫|跑步|无"},
                {"视频里的人在做什么","男子|跳舞","人物|跳舞|无"},
                {"视频下方的游戏角色是什么姿势","上身向画面左侧倾斜","无|上身向画面左侧倾斜|无"},
                {"视频里有什么颜色","绿色","无|无|绿色"},
                {"视频里有什么","小狗。请点击",""},{"视频中间的按钮是什么颜色","绿色",""},
                {"视频里的字幕写了什么","一只猫在奔跑。",""},{"视频里有什么","上方有一个按钮",""},
                {"屏幕上的猫","猫",""},{"视频里有什么","我没看清",""}})
            check(VideoCommentary.fact(input[0],input[1]).equals(input[2]),input[0] + input[1]);
        for (String original : new String[]{"请看手机屏幕，视频菜单里有什么","请看屏幕里的菜单是什么",
                "视频中间的按钮是什么颜色","视频里有什么","这段视频里发生了什么"}) {
            check(ScreenQuestion.complete(original) && !ScreenQuestion.refusedTool(original)
                    && !VideoCommentary.accepts(original),original);
        }
        System.out.println("PASS video commentary, guarded comparisons, refusals and bounded observations");
    }

    private static void controlledObservation() {
        String ask = "请给这段视频起个搞笑的名字";
        String neutral = VideoCommentary.observationQuestion(ask);
        check(neutral.contains("当前帧") && neutral.contains("主体|动作|场景"),"single-frame request");
        check(!neutral.matches(".*(?:搞笑|配音|台词|吐槽|刚才|上次|变化|名字).*"),"no user intent on wire");
        for (String q : new String[]{ask,"请用一句话吐槽这段视频。","给这段视频配句搞笑的台词",
                "剛才視頻裡發生了什麼？","这段视频和刚才有什么变化","给这一帧来句旁白"}) {
            check(neutral.equals(VideoCommentary.observationQuestion(q)),q);
            check(VideoCommentary.prompt(ask).equals(VideoCommentary.prompt(q)),q);
            check(VideoCommentary.fact(q,VideoCommentary.EMPTY_REPLY).isEmpty(),q);
            check(VideoCommentary.reply(q,null,"狗|睡觉|客厅").isEmpty(),q);
        }
        for (String q : new String[]{null, "", "刚才发生了什么","视频里有什么","这帧的按钮是什么颜色",
                "把视频发给我","视频里的验证码","给这段视频配音，算了"})
            check(VideoCommentary.observationQuestion(q).isEmpty(),String.valueOf(q));
        check(VideoCommentary.EMPTY_REPLY.contains("没收到") && !VideoCommentary.EMPTY_REPLY.contains("看到"),"no invented sight");
        for (String[] example : new String[][]{
                {null,"empty"},{"   ","empty"},{"看不清。","unclear"},{"没看清","unclear"},
                {"人名|挥手|客厅","subject"},{"猫|跑步|网站","scene"},{"人物|输入数据|公园","action"},
                {"汽车|跳舞|室内","combination"},{"猫|睡觉","format"},{"猫|睡觉|客厅|公园","format"},
                {"猫|睡觉|客厅\n","unsafe"},{"验证码|站着|室内","unsafe"},{"猫|睡觉|客厅","ok"},
                {"狗 ｜ 无 | 室外。","ok"},{"人物|抬头|无","ok"}}) {
            String tag = VideoCommentary.observationTag(example[0]);
            check(example[1].equals(tag),"unexpected fixed rejection class");
            check("ok".equals(tag) == !VideoCommentary.fact(ask,example[0]).isEmpty(),"diagnostic/decoder disagreement");
        }
    }
}
