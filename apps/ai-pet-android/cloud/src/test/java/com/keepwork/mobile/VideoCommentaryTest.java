package com.keepwork.mobile;

/** No device or conversation data. Use controlled slots and synthetic ASR revisions. */
public final class VideoCommentaryTest {
    private static void check(boolean ok, String input) {
        if (!ok) throw new AssertionError(input);
    }

    private static void activeScenes() {
        String dub = "给这个镜头配句台词", humour = "这段视频的笑点在哪儿";
        String weak = "人物|无|室外|无";
        check(VideoCommentary.reply(humour,weak,"角色|跑步|公园").contains("笑点还没看清"),weak);
        check(VideoCommentary.reply("这段视频讲了什么故事",weak,"").contains("动作没看清"),weak);
        check(VideoCommentary.reply(dub,weak,"").contains("我配"),weak);
        for (String[] shot : new String[][] {
                {"两个动画角色|潜水|水下|护目镜","两个角色|潜水|水下|护目镜"},
                {"角色|在游动|海底|潜水镜","角色|游动|海底|潜水镜"},
                {"人物|浮潜|海中|呼吸管","人物|浮潜|海中|呼吸管"},
                {"角色|站着|码头|面罩","角色|站着|码头|面罩"},
                {"角色|无|水底|小丑鱼","角色|无|水底|小丑鱼"},
                {"两人|潜水|无|无","两人|潜水|无"}}) {
            String fact = VideoCommentary.fact(dub,shot[0]);
            check(shot[1].equals(fact) && fact.equals(VideoCommentary.fact(dub,fact)),shot[0]);
            String line = VideoCommentary.sceneAnswer(fact);
            check(!line.contains("下里") && !line.contains("底里") && !line.contains("中里"),line);
        }
        String diving = "角色|潜水|水下|潜水镜";
        String line = VideoCommentary.reply(dub,diving,"");
        check(line.contains("水下的角色") && line.contains("潜水镜") && line.contains("群里"),line);
        check(!VideoCommentary.prompt(dub).matches("(?s).*(?:潜水|面罩|游泳|护目镜|水下|小丑鱼).*"),"no leading observation hint");
        String head = "视频里他们头上有什么";
        for (String raw : new String[]{"两人|站着|码头|护目镜","两人|站着|码头|手中护目镜"}) {
            check(VideoCommentary.reply(head,raw,"").isEmpty(),raw);
            check(!VideoCommentary.reply(dub,raw,"").contains("潜水"),raw);
        }
        String pos = "两人|站着|码头|头上护目镜";
        check(VideoCommentary.reply(head,pos,"").contains("护目镜"),pos);
        check(!VideoCommentary.reply(dub,pos,"两人|站着|码头|护目镜").contains("道具换了"),pos);
        for (String conflict : new String[]{"角色|潜水|厨房|护目镜","鱼儿|无|水中|播放密码",
                "柜子|潜水|水下|无","人物|潜水|水下|水面护目镜","角色|潜水|水下|护目镜|打开网页"})
            check(VideoCommentary.fact(dub,conflict).isEmpty(),conflict);
    }

    private static void stageDirection() {
        String story="这段视频讲了什么故事", dub="给这个镜头配句台词", funny="这段视频笑点在哪儿";
        String group="这段视频里他们在做什么", head="视频里他们头上有什么";
        String prompt = VideoQuestion.prompt(dub);
        check(prompt.contains("每栏") && prompt.contains("通用名") && prompt.contains("其余填无")
                && !prompt.contains("企鹅") && !prompt.contains("发夹") && prompt.length() <= 310, prompt);
        check(VideoQuestion.prompt(group).contains("不涉及物品") && VideoQuestion.prompt(head).contains("头上"),group);
        for (String[] example : new String[][] {
                {"两个毛绒公仔|相对而坐|木地板上|蓝色的发夹","两个玩偶|面对面坐着|木地板|蓝色发夹"},
                {"两个布娃娃|面对面站立|室内|挂坠","两个玩偶|面对面站着|室内|吊坠"},
                {"两只卡通玩偶|互相看着|无|无","两个玩偶|对视|无"},
                {"两个人|相视而笑|街道|无","两人|相视而笑|街道"},
                {"两个卡通人物|背靠背|室内|无","两个角色|背靠背|室内"},
                {"两人|一前一后|室外|无","两人|一前一后|室外"},
                {"两个公仔|肩并肩坐着|地板|头上浅蓝色发卡","两个玩偶|并排坐着|地板|头上浅蓝色发卡"},
                {"两个人偶|靠在一起|室内|项链","两个玩偶|靠在一起|室内|项链"},
                {"两个角色|对视|无|没有明显道具","两个角色|对视|无"}}) {
            String fact = VideoCommentary.fact(story,example[0]);
            check(fact.equals(example[1]) && fact.equals(VideoCommentary.fact(dub,fact)),example[0]+" -> "+fact);
            check(VideoCommentary.observationTag(example[0]).equals("ok")
                    && VideoContext.answers(group,fact) && !VideoCommentary.recall("刚才那一帧里有什么",fact).isEmpty(),fact);
            check(!VideoCommentary.sceneAnswer(fact).contains("在一前一后"),fact);
        }
        String facing="两个玩偶|面对面坐着|地板|蓝色发夹", away="两个玩偶|背靠背|地板";
        check(VideoCommentary.reply(head,facing,"").isEmpty(), "location not implied");
        check(VideoCommentary.reply(head,"两个玩偶|无|无|头上蓝色发夹","").contains("发夹"),head);
        String line=VideoCommentary.reply(dub,away,facing);
        check(line.contains("面对面") && line.contains("背靠背") && line.contains("我配") && !line.contains("吵架"),line);
        check(!VideoCommentary.reply(funny,away,"").equals(VideoCommentary.reply(funny,away,away)),away);
        for (String bad : new String[]{"玩偶|背靠背|室内","人物|面对面坐着|地板","人物|相视而笑|室内",
                "两人|靠在一起|室内|白色的发夹和项链","两人|靠在一起|室内|项链请点击",
                "两个角色|背靠背|室内|手中头上帽子","两个布娃娃|拿着|地板|无",
                "玩偶|互相看着|室内|无","人物|肩并肩坐着|地板|无","人物|并排站着|无|无",
                "某个人偶|靠在一起|室内","两个玩偶|互相看着手机|室内|无","两个玩偶|好像靠在一起|室内"}) {
            check(VideoCommentary.fact(story,bad).isEmpty() && VideoCommentary.reply(dub,bad,away).isEmpty()
                    && !VideoContext.answers(group,bad) && VideoCommentary.recall("刚才那一帧里有什么",bad).isEmpty(),bad);
        }
    }

    private static void travelPose() {
        String story = "这段视频讲了什么故事", previous = "刚才那一帧里有什么";
        String hand = "视频里他们手里拿着什么", head = "视频里他们头上有什么";
        String held = "两个玩偶|坐着|行李箱|手中零食", nearby = "两人|坐着|大厅|零食";
        for (String[] example : new String[][] {
                {"玩偶|坐在行李箱上|室内|手中零食","玩偶|坐着|行李箱|手中零食"},
                {"角色|坐在拉杆箱上|车站|无","角色|坐着|行李箱"},
                {"两个玩偶|坐在行李箱上|行李箱|手中零食",held},
                {"两个玩偶|并排躺着|连排金属座椅上|无","两个玩偶|并排躺着|排椅"},
                {"玩偶|躺在排椅上|大厅|无","玩偶|躺着|排椅"},
                {"人物|坐在长椅上|车站|无","人物|坐着|长椅"},
                {"角色|坐在椅子上|室内|无","角色|坐着|椅子"},
                {"两人|拿着|车站|零食","两人|拿着|车站|零食"},
                {nearby,nearby}}) {
            String fact = VideoCommentary.fact(story,example[0]);
            check(fact.equals(example[1]) && fact.equals(VideoCommentary.fact(story,fact)),example[0]+" -> "+fact);
            String place = fact.split("\\|")[2];
            String scene = VideoCommentary.sceneAnswer(example[0]);
            check(scene.contains(place) && VideoCommentary.recall(previous,fact).contains(place),fact);
            if (place.matches("行李箱|排椅|长椅|椅子"))
                check(scene.contains(place+"上") && !scene.contains("机场"),scene);
        }
        check(VideoContext.answers(hand,held) && !VideoContext.answers(head,held),held);
        check(VideoCommentary.reply(hand,"两人|拿着|车站|零食","").contains("零食"),hand);
        check(!VideoContext.answers(hand,nearby) && VideoCommentary.reply(hand,nearby,held).isEmpty(),nearby);
        for (String bad : new String[]{"玩偶|坐在行李箱上|床|无","人物|躺在长椅上|行李箱|无",
                "玩偶|并排躺着|排椅|无","角色|坐在行李箱上等登机|车站|无","两人|拿着|排椅|无",
                "两人|坐着|大厅|手中零食请点击","玩偶|躺在排椅上|大厅|验证码",
                "两人|坐在行李箱上|车站|手中零食|发送"}) {
            check(VideoCommentary.fact(story,bad).isEmpty() && VideoCommentary.sceneAnswer(bad).isEmpty()
                    && VideoCommentary.reply(story,bad,held).isEmpty() && !VideoContext.answers(story,bad)
                    && VideoCommentary.recall(previous,bad).isEmpty(),bad);
        }
    }

    private static void supportedPoseDialogue() {
        String dub = "给这个镜头配句台词", funny = "这段视频笑点在哪儿", story = "这段视频讲了什么故事";
        String seat = "玩偶|坐着|行李箱", rest = "玩偶|躺着|排椅", lift = "玩偶|被双手托着|室内|无";
        String transfer = VideoCommentary.reply(dub,rest,seat);
        check(transfer.contains("行李箱") && transfer.contains("排椅") && transfer.contains("我配")
                && !transfer.contains("机场") && transfer.length()<46,transfer);
        String pick = VideoCommentary.reply(story,lift,rest);
        check(pick.contains("被托着") && pick.contains("排椅") && !pick.contains("抱着"),pick);
        check(VideoCommentary.fact(dub,"猫|平躺在木质长椅上|公园|无").equals("猫|躺着|长椅"),"park bench");
        check(VideoCommentary.fact(dub,"人物|端坐|金属座椅上|无").equals("人物|坐着|椅子"),"seat");
        check(VideoCommentary.fact(dub,"两人|并排坐在台阶上|广场|无").equals("两人|并排坐着|台阶"),"steps");
        for (String raw : new String[]{seat, rest, lift, "狗|趴在长凳上|院子|无", "两人|坐着|车站|手中蓝色零食袋"}) {
            String fact = VideoCommentary.fact(dub,raw);
            String initial = VideoCommentary.reply(dub,raw,"");
            String alternate = VideoCommentary.reply(dub,raw,fact);
            check(!initial.isEmpty() && !initial.equals(alternate) && !initial.contains("机场")
                    && !initial.contains("登机") && !initial.equals(VideoCommentary.reply(funny,raw,"")),raw);
        }
        for (String raw : new String[]{"玩偶|被举起|排椅|无","两人|坐在旁边|行李箱|无","猫|坐在椅子上|床|无",
                "玩偶|坐在长椅上|航班号|无","玩偶|坐在行李箱上|取票|无","玩偶|起身再坐下|大厅|无",
                "排椅|被抱着|大厅|无","两人|并排坐着|排椅|头上行李箱","人物|拿着|候车厅|排椅",
                "狗|趴着|木质长椅上的猫|无","猫|拿着|大厅|零食袋取消","人物|站着|排椅上并转账|无"})
            check(VideoCommentary.fact(dub,raw).isEmpty() && VideoCommentary.recall("再吐槽一下刚才的视频",raw).isEmpty(),raw);
        check(!VideoCommentary.prompt(dub).matches("(?s).*(?:行李箱|排椅|零食|登机|机场).*"),"no clip-specific hint");
        String single = "视频里的玩偶在做什么", hand = "视频里这个玩偶手里拿着什么";
        String old = "刚才的视频里这只玩偶在干嘛", prop = "玩偶|坐着|箱子|手中零食";
        check(ScreenQuestion.complete(single) && VideoContext.answers(single,prop)
                && VideoCommentary.reply(single,prop,"").contains("坐在箱子上"),single);
        check(VideoCommentary.recallOnly(old) && !VideoCommentary.canUsePreview(old)
                && VideoCommentary.recall(old,prop).contains("坐在箱子上"),old);
        check(VideoCommentary.reply(hand,prop,"").contains("零食") && !VideoContext.answers(hand,seat)
                && !VideoContext.answers(hand,"玩偶|坐着|箱子|零食"),hand);
        check(!VideoContext.answers(single,"两个玩偶|坐着|长椅")
                && !VideoContext.answers(single,"人物|坐着|长椅"),"not a lone toy");
        check(VideoContext.answers("视频里这只猫在干嘛","猫|趴着|长椅")
                && !VideoContext.answers("视频里这只猫在干嘛","猫玩偶|趴着|长椅"),"animal identity");
        for (String bad : new String[]{"这只猫在干嘛","这个玩偶手里拿着什么","视频里的玩偶在做什么别看了",
                "给这个玩偶拿零食","视频里这个玩偶手上有什么并发给我","不要看视频里的猫在干嘛"})
            check(!VideoCommentary.accepts(bad) && !VideoCommentary.canUsePreview(bad),bad);
    }

    private static void verticalPair() {
        String pair = "视频里这两个玩偶在做什么", old = "刚才视频里这两个玩偶在做什么";
        String relation = "视频里这两个玩偶的位置关系是什么", arrangement = "视频里这两个玩偶怎么排列的";
        String who = "视频里这两个玩偶谁在上面", head = "视频里这两个玩偶头上有什么";
        String solo = "视频里这只玩偶在干嘛", cat = "视频里这只猫在干嘛";
        String stacked = "两个玩偶|一上一下|无", contact = "两个玩偶|站在另一个头上|无";
        check(VideoCommentary.recallOnly(old) && !VideoCommentary.canUsePreview(old),old);
        for (String[] pose : new String[][] {
                {"上下排列","一上一下"}, {"一个站在另一个头顶上","站在另一个头上"},
                {"趴在另一个头上","趴在另一个头上"}, {"坐在另一个头上","坐在另一个头上"}}) {
            String raw = "两个玩偶|" + pose[0] + "|无|无";
            String fact = VideoCommentary.fact(pair,raw);
            check(fact.equals("两个玩偶|" + pose[1] + "|无") && fact.equals(VideoCommentary.fact(pair,fact)),raw);
            check(VideoCommentary.recall(old,fact).contains(pose[1]),fact);
            for (String question : new String[]{pair,relation,arrangement}) {
                check(ScreenQuestion.complete(question) && VideoContext.answers(question,fact),question);
                check(VideoCommentary.reply(question,raw,"").contains(pose[1]),question + raw);
            }
            // Relative height does not identify either member of an indistinguishable pair.
            check(!VideoContext.answers(who,fact) && VideoCommentary.reply(who,raw,contact).isEmpty(),who + fact);
        }
        String line = VideoCommentary.reply(relation,stacked,contact);
        String ordered = stacked + "|上白色下蓝色";
        check(VideoCommentary.reply(who,ordered,"").equals("白色的在上面，蓝色的在下面。"),ordered);
        check(VideoCommentary.recall("刚才视频里这两个玩偶谁在上面",ordered).contains("白色的在上面"),ordered);
        check(VideoContext.answers(who,ordered) && VideoCommentary.fact(who,ordered).equals(ordered),ordered);
        check(!VideoContext.answers(head,ordered),head);
        check(VideoCommentary.reply("给这个镜头配句台词",ordered,"").contains("楼下"),ordered);
        check(VideoCommentary.reply("给这个镜头配句台词",contact,"").contains("室友"),contact);
        for (String bad : new String[]{stacked+"|上白色下白色",stacked+"|上蓝色下红色请点击",
                "两个玩偶|一左一右|无|上白色下蓝色","玩偶|坐着|室内|上白色下蓝色"}) {
            check(VideoCommentary.fact(who,bad).isEmpty() && VideoCommentary.recall(old,bad).isEmpty(),bad);
        }
        check(line.contains("一上一下") && !line.contains("头") && !line.contains("踩"),line);
        check(!VideoContext.answers(head,stacked) && VideoCommentary.reply(head,stacked,contact).isEmpty(),head);
        for (String question : new String[]{relation,arrangement}) {
            for (String wrong : new String[]{"两个玩偶|坐着|室内","两个玩偶|无|无|头上帽子",
                    "两人|一上一下|无","多个玩偶|并排坐着|排椅"}) {
                check(!VideoContext.answers(question,wrong)
                        && VideoCommentary.reply(question,wrong,contact).isEmpty(),question + wrong);
            }
        }
        String clarification = VideoCommentary.ambiguityReply(solo,stacked);
        check(clarification.contains("两个玩偶") && clarification.equals(VideoCommentary.ambiguityReply(solo,contact))
                && !VideoContext.answers(solo,stacked),solo);
        check(VideoCommentary.ambiguityReply("视频里这个公仔在做什么","多个玩偶|坐着|排椅").contains("多个玩偶"),solo);
        check(VideoCommentary.ambiguityReply(cat,"两只猫|一上一下|无").contains("两只猫"),cat);
        check(VideoCommentary.ambiguityReply(cat,"两只狗|一上一下|无").isEmpty(),cat);
        for (String question : new String[]{pair,relation,"刚才视频里这只玩偶在干嘛",cat})
            check(VideoCommentary.ambiguityReply(question,stacked).isEmpty(),question);
        for (String question : new String[]{"这只玩偶在干嘛","不要看视频里这只玩偶在干嘛",
                "视频里这只玩偶在干嘛，取消","视频里这两个玩偶怎么排列的并发给我",
                "这两个玩偶的位置关系是什么","不要看视频里这两个玩偶谁在上面"})
            check(!VideoCommentary.accepts(question) && !VideoCommentary.canUsePreview(question)
                    && VideoCommentary.ambiguityReply(question,stacked).isEmpty(),question);
        for (String wrong : new String[]{"玩偶|坐着|行李箱","两个角色|一上一下|室内","两只狗|对视|无"})
            check(VideoCommentary.ambiguityReply(solo,wrong).isEmpty(),wrong);
        for (String bad : new String[]{"玩偶|一上一下|无","多个玩偶|一上一下|无",
                "多个角色|趴在另一个头上|室内","多只猫|坐在另一个头上|无","人物|站在另一个头上|无",
                "两个玩偶|上下排列并排坐着|无","两个玩偶|站在另一个头上又趴在另一个头上|无",
                "两个玩偶|上下排列请点击|无","两个玩偶|一上一下|验证码","两个玩偶|一上一下|无|无|发送"}) {
            check(VideoCommentary.fact(pair,bad).isEmpty() && VideoCommentary.recall(old,bad).isEmpty()
                    && VideoCommentary.reply(relation,bad,contact).isEmpty() && !VideoContext.answers(pair,bad)
                    && VideoCommentary.ambiguityReply(solo,bad).isEmpty(),bad);
        }
    }

    private static void objectActions() {
        String story = "这段视频讲了什么故事", scene = "视频里有什么", previous = "刚才那一帧里有什么";
        String hand = "视频里他们手里拿着什么", oldHand = "刚才视频里他们手里有什么";
        String prompt = VideoQuestion.prompt(story);
        check(prompt.length() <= 245 && prompt.contains("主体|动作|场景|细节") && prompt.contains("每栏")
                && prompt.matches("(?s).*场景[^。\n]*无.*")
                && !prompt.matches("(?s).*(?:苹果|薯片|饼干|盒子|纸袋|饮料瓶|电子秤).*"),prompt);
        String held = "两个角色|拿着|室内|苹果";
        String eating = "两个角色|吃着|室内|苹果";
        String joke = VideoCommentary.reply("给这个镜头配句台词",eating,held);
        check(joke.contains("拿着苹果") && joke.contains("吃着苹果") && joke.contains("加戏"),joke);
        String different = VideoCommentary.reply("给这个镜头配句台词",eating,held.replace("苹果","面包"));
        check(!different.contains("加戏"),different);
        check(VideoCommentary.reply(story,eating,held).contains("吃着苹果"),eating);
        check(VideoCommentary.reply(story,"两个角色|咬着苹果|室内|苹果",held).contains("咬着苹果"),eating);
        check(VideoCommentary.reply(story,"两个角色|咬着苹果|室内|葡萄",held).isEmpty(),eating);
        check(VideoCommentary.fact(story,"角色|拿起苹果|室内|无").equals("角色|拿起|室内|苹果"),"embedded object");
        for (String action : new String[]{"拿起","取出","放下","吃着","咬着","拿着"}) {
            String expected = "两个角色|" + action + "|室内|苹果";
            for (String raw : new String[]{expected,"两个角色|" + action + "苹果|室内|无",
                    "两个角色|" + action + "苹果|室内|苹果"}) {
                String fact = VideoCommentary.fact(story,raw);
                check(expected.equals(fact) && VideoCommentary.observationTag(raw).equals("ok"),raw);
                String spoken = VideoCommentary.sceneAnswer(raw);
                check(spoken.contains(action) && spoken.contains("苹果") && spoken.indexOf("苹果") == spoken.lastIndexOf("苹果"),spoken);
                check(VideoCommentary.recall(previous,fact).contains(action) && VideoContext.answers(story,fact),fact);
                boolean holding = action.equals("拿着");
                check(VideoContext.answers(hand,fact) == holding
                        && VideoCommentary.reply(hand,raw,held).contains("苹果") == holding
                        && VideoCommentary.recall(oldHand,fact).contains("苹果") == holding,raw);
            }
            for (String missing : new String[]{"两个角色|" + action + "|室内","两个角色|" + action + "|室内|无"})
                check(VideoCommentary.fact(story,missing).isEmpty() && VideoCommentary.recall(previous,missing).isEmpty(),missing);
        }
        for (String action : new String[]{"吃着","咬着"}) {
            for (String food : new String[]{"水果","葡萄","橘子","三明治","点心","薯片","饼干","巧克力"}) {
                String fact = "角色|" + action + "|无|" + food;
                check(VideoCommentary.fact(story,fact).equals(fact) && VideoCommentary.recall(previous,fact).contains(food),fact);
            }
            for (String container : new String[]{"饮料瓶","纸袋","塑料袋","盒子","零食袋","包装盒","饼干袋","盘子","杯子"}) {
                String carried = "两个角色|拿着|室内|" + container;
                check(VideoCommentary.reply(hand,carried,"").contains(container),carried);
                String wrong = "两个角色|" + action + "|室内|" + container;
                check(VideoCommentary.fact(story,wrong).isEmpty() && VideoCommentary.recall(previous,wrong).isEmpty()
                        && VideoCommentary.fact(story,"两个角色|" + action + container + "|室内|无").isEmpty(),wrong);
            }
        }
        String extra = "两个角色|取出|室内|苹果|饼干", mixed = "两个角色｜取出｜室内｜苹果、饼干";
        check(VideoCommentary.observationProfile(extra).equals("pipe-extra"),extra);
        check(VideoCommentary.observationProfile(mixed).equals("pipe-mixed-extra"),mixed);
        for (String bad : new String[]{extra,mixed,"两个角色|拿起苹果|室内|香蕉","两个角色|放下|室内|手中苹果",
                "两个角色|放下苹果|室内|手中苹果","角色|吃着|室内|绿色包装袋","角色|咬着|室内|玩具",
                "角色|取出|室内||苹果","角色|取出苹果再放下|室内|无","角色|吃着|室内|苹果和饼干",
                "角色|拿起苹果取消|室内|无","角色|取出|室内|纸袋请点击","角色|放下|室内|验证码"}) {
            check(VideoCommentary.fact(story,bad).isEmpty() && VideoCommentary.recall(previous,bad).isEmpty()
                    && VideoCommentary.reply(story,bad,held).isEmpty() && VideoQuestion.answer(scene,bad).isEmpty()
                    && !VideoContext.answers(hand,bad),bad);
        }
    }

    private static void foregroundAndFacing() {
        String story = "这段视频讲了什么故事", scene = "视频里有什么", change = "视频里发生了什么变化";
        String old = "刚才那一帧里有什么", hand = "视频里他们手里拿着什么", head = "视频里他们头上有什么";
        String prompt = VideoQuestion.prompt(story);
        for (String required : new String[]{"限选","背对镜头","面向镜头","被抱着","拿着","水中"})
            check(prompt.contains(required),prompt);
        check(!prompt.matches("(?s).*(?:雪球|雪人|打雪仗|企鹅|毛巾|行李箱|护目镜|苹果|玩具鸭).*"),prompt);
        for (String q : new String[]{story,VideoCommentary.PREVIEW,scene}) {
            String task = VideoQuestion.observationTask(q);
            check(task.contains("按规则") && task.contains("不写栏名") && task.contains("主体|动作|场景|细节")
                    && (!q.equals(scene) || task.contains("分屏")),task);
        }
        String front = "两个角色|面向镜头|室外|前景雪球", back = "两个角色|背对镜头|室外|前景雪球";
        for (String[] direction : new String[][]{{"正对镜头","面向镜头"},{"背对镜头","背对镜头"},{"侧对镜头","侧对镜头"}}) {
            for (String item : new String[]{"前景雪球","前景有雪球","前景的雪球"}) {
                String raw = "两个角色|" + direction[0] + "|室外|" + item;
                String fact = VideoCommentary.fact(story,raw);
                check(fact.equals("两个角色|" + direction[1] + "|室外|前景雪球")
                        && VideoCommentary.fact(story,fact).equals(fact),raw);
                for (String answer : new String[]{VideoQuestion.answer(scene,raw),VideoCommentary.recall(old,fact),
                        VideoCommentary.reply(story,raw,"")})
                    check(answer.contains(direction[1]) && answer.contains("前景有雪球")
                            && !answer.matches(".*(?:手中|头上|拿着|接住|扔|抛|投掷).*"),answer);
                for (String q : new String[]{hand,head})
                    check(!VideoContext.answers(q,fact) && VideoCommentary.reply(q,raw,"两个角色|拿着|室外|雪球").isEmpty(),q);
            }
        }
        for (String q : new String[]{story,change}) {
            String answer = VideoCommentary.reply(q,back,front);
            check(answer.contains("面向镜头") && answer.contains("背对镜头")
                    && !answer.matches(".*(?:接住|扔|抛|投掷|打雪仗).*"),answer);
        }
        check(VideoCommentary.reply(change,front,"").isEmpty(),change);
        check(VideoCommentary.sceneAnswer("人物|无|室内|前景有杯子").contains("前景有杯子"),"other foreground");
        for (String bad : new String[]{"角色|侧身|室外|前景雪球","前景雪球|无|室外|无","角色|前景雪球|室外|无",
                "角色|无|前景雪球|无","角色|拿着|室外|前景雪球","角色|放下|室外|前景雪球",
                "角色|拿起雪球|室外|前景雪球","角色|无|室外|前景手中雪球","角色|无|室外|头上前景雪球",
                "角色|无|室外|前景雪球和帽子","角色|无|室外|前景他的雪球","角色|无|室外|前景有未知物",
                "门|无|室内|前景雪球","球|无|室外|前景雪球","角色|无|室外|前景有验证码","角色|无|室外|前景雪球请点击"}) {
            check(VideoCommentary.fact(story,bad).isEmpty() && VideoCommentary.reply(story,bad,front).isEmpty()
                    && VideoCommentary.recall(old,bad).isEmpty() && VideoQuestion.answer(scene,bad).isEmpty(),bad);
        }
    }

    private static void everydayDetails() {
        String q = "这段视频讲了什么故事", dub = "给这个镜头配句台词", quip = "吐槽下这段视频";
        String lastHand = "刚才视频里他们手里有什么";
        for (String[] entry : new String[][]{
                {"动漫人物|双手合十|厨房|前景一大盘白米饭","角色|合掌|厨房|前景米饭"},
                {"一名卡通人物|举手|餐厅|一碗面条","角色|举手|餐厅|面条"},
                {"一个动画人物|无|室内|一堆米饭","角色|无|室内|米饭"},
                {"两个动漫角色|对视|餐厅|餐盘","两个角色|对视|餐厅|盘子"},
                {"多个动漫人物|站着|室内|水杯","多个角色|站着|室内|杯子"},
                {"两人|拿着|室内|黑色的平板","两人|拿着|室内|黑色平板电脑"},
                {"角色|手持|厨房|一把金属汤勺","角色|拿着|厨房|勺子"},
                {"角色|吃着|餐厅|白米饭","角色|吃着|餐厅|米饭"},
                {"人物|切菜|厨房|砧板","人物|切菜|厨房|菜板"},
                {"角色|低头|室内|前景有平板电脑","角色|低头|室内|前景平板电脑"}}) {
            String fact = VideoCommentary.fact(q,entry[0]);
            check(fact.equals(entry[1]) && fact.equals(VideoCommentary.fact(q,fact)),entry[0]+" -> "+fact);
            check(!VideoCommentary.sceneAnswer(fact).isEmpty() && VideoContext.answers(q,fact),fact);
        }
        check(VideoQuestion.motionSide("视频上方的动漫角色在做什么") != 0,"animation crop");
        check(VideoCommentary.recall(lastHand,"两人|拿着|室内|黑色平板电脑").contains("平板电脑"),lastHand);
        check(VideoCommentary.recall(lastHand,"两人|站着|室内|前景平板电脑").isEmpty(),lastHand);
        for (String bad : new String[]{"动漫人物和人|合掌|厨房|碗","小明动漫角色|举手|室内|无",
                "角色|好像合掌|室内|米饭","角色|合掌|室内|手中平板","人物|吃着|室内|餐盘",
                "人物|咬着|室内|饭碗","角色|吃着|厨房|一把勺子","角色|吃着|厨房|前景米饭",
                "人物|举手|厨房|一盘米饭和面条","人物|举手|厨房|没有米饭","角色|举手|厨房|一大盘未知物",
                "人物|举手|厨房|请点击平板","人物|站着|厨房|一碗米饭请发送","角色|低头|厨房|一盘手机",
                "角色|低头|厨房|平板上的密码","角色|拿着|厨房|一大碗面条和米饭","角色|合掌|厨房|米饭的照片"}) {
            check(VideoCommentary.fact(q,bad).isEmpty() && VideoCommentary.reply(dub,bad,"角色|站着|厨房").isEmpty()
                    && !VideoContext.answers(q,bad),bad);
        }
        String palms = "角色|合掌|厨房|前景米饭", raised = "角色|举手|厨房|帽子";
        String first = VideoCommentary.reply(dub,palms,""), next = VideoCommentary.reply(dub,palms,palms);
        check(!first.equals(next) && first.contains("米饭") && first.contains("合掌")
                && !first.matches(".*(?:祈祷|鼓掌|拍手|击掌|吃着).*"),first);
        String two = VideoCommentary.reply(dub,palms,raised);
        check(two.contains("举手") && two.contains("合掌") && two.contains("商量"),two);
        check(!VideoCommentary.reply(dub,palms,raised.replace("厨房","室外")).contains("商量"),two);
        String handoff = VideoCommentary.reply(dub,"两人|递出|室内|包装盒","");
        check(handoff.contains("包邮") && !handoff.contains("尝"),handoff);
        String box = "两人|拿着|室内|包装盒";
        check(!VideoCommentary.reply(dub,box,box).contains("尝"),box);
        String dish = "角色|无|室内|碗";
        check(!VideoCommentary.reply(dub,dish,"").contains("尝"),dish);
        String plain = VideoCommentary.reply(dub,raised,"");
        check(plain.contains("举手") && plain.contains("答案"),plain);
        String tablet = VideoCommentary.reply(quip,"角色|拿着|室内|平板电脑","");
        check(tablet.contains("平板电脑") && !tablet.matches(".*(?:打游戏|追剧|上网|发消息).*"),tablet);
        String prompt = VideoQuestion.prompt(q);
        check(prompt.length() <= 245 && prompt.contains("厨房") && prompt.contains("合掌")
                && prompt.contains("食物") && !prompt.matches("(?s).*(?:米饭|平板|女仆|勺子).*"),prompt);
    }

    private static void visibleContact() {
        String story = "这段视频讲了什么故事", overview = "视频里有什么", dub = "给这个镜头配句台词";
        String prior = "刚才那一帧里有什么", solo = "视频里的玩偶在做什么", hand = "视频里这个玩偶手里拿着什么";
        for (String[] example : new String[][]{
                {"玩偶|被抱着|臂弯|无","玩偶|被抱在怀里|无","被抱在怀里"},
                {"玩偶|被双臂抱着|臂弯|无","玩偶|被抱在怀里|无","被抱在怀里"},
                {"玩偶|被人抱着|怀里|无","玩偶|被抱在怀里|无","被抱在怀里"},
                {"玩偶|被托着|手掌|无","玩偶|被托着|无","被托着"},
                {"玩偶|被手拿着|室外|无","玩偶|被拿着|室外","被拿着"},
                {"人物|被人抱着|室外|无","人物|被人抱着|室外","被人抱着"},
                {"玩偶|被手托着|公园|无","玩偶|被托着|公园","被托着"},
                {"玩偶|贴在树干上|室外|无","玩偶|贴着|树干","贴着树干"},
                {"蓝绿色玩偶|贴着|树干|黑色发箍","蓝绿色玩偶|贴着|树干|黑色发箍","贴着树干"},
                {"玩偶|挂在树枝上|公园|无","玩偶|挂着|树枝","挂在树枝上"},
                {"玩偶|挂着|挂钩|无","玩偶|挂着|挂钩","挂在挂钩上"},
                {"角色|靠在墙上|室内|无","角色|靠着|墙壁","靠着墙壁"},
                {"玩偶|挂着|树枝上|无","玩偶|挂着|树枝","挂在树枝上"},
                {"玩偶|挂在树枝上|树枝上面|无","玩偶|挂着|树枝","挂在树枝上"},
                {"人物|倚着|墙|无","人物|靠着|墙壁","靠着墙壁"},
                {"人物|倚着|栏杆|无","人物|靠着|栏杆","靠着栏杆"},
                {"两只猫|趴在树枝上|院子|无","两只猫|趴着|树枝","趴在树枝上"},
                {"猫|站着|树枝|无","猫|站着|树枝","站在树枝上"},
                {"玩偶|背对镜头|地砖|无","玩偶|背对镜头|地砖","地砖上的玩偶背对镜头"},
                {"玩偶|无|室外|树枝","玩偶|无|室外|树枝","还有树枝"}}) {
            String raw = example[0], fact = example[1], label = example[2];
            check(fact.equals(VideoCommentary.fact(story,raw)),raw);
            check(fact.equals(VideoCommentary.fact(overview,fact)) && VideoContext.answers(story,fact),fact);
            check(VideoCommentary.sceneAnswer(raw).contains(label) && VideoCommentary.recall(prior,fact).contains(label),label);
            check(VideoCommentary.reply(story,raw,"").contains(label),raw);
            if (fact.startsWith("玩偶|") && !fact.startsWith("玩偶|无|"))
                check(VideoCommentary.reply(solo,raw,"").contains(label) && VideoCommentary.reply(hand,raw,"").isEmpty(),raw);
        }
        String branch = "玩偶|挂着|树枝", palm = "玩偶|被托着|室外";
        String first = VideoCommentary.reply(dub,branch,""), next = VideoCommentary.reply(dub,branch,branch);
        check(!first.equals(next) && first.contains("挂在树枝上") && next.contains("挂在树枝上"),next);
        for (String q : new String[]{story,dub,"这段视频笑点在哪儿","视频里发生了什么变化"}) {
            String comparison = VideoCommentary.reply(q,branch,palm);
            check(comparison.contains("被托着") && comparison.contains("挂在树枝上")
                    && !comparison.matches(".*(?:爬上|掉下|挂上去|两只手|专车|救下|坐票|卧铺).*"),comparison);
        }
        check(VideoCommentary.observationProfile(branch).equals("pipe-subject-supported-none"),branch);
        check(VideoCommentary.observationProfile(palm).equals("pipe-subject-passive-none"),palm);
        for (String raw : new String[]{"玩偶|被抱着|室外|无","玩偶|被抱着|树枝|无",
                "玩偶|被托着|臂弯|无","玩偶|被人抱着|手掌|无","玩偶|被抱着|臂弯旁|无","玩偶|被人抱着|树干|无",
                "玩偶|被托着|树枝|无","玩偶|被举起|墙壁|无","玩偶|挂着|室外|无","玩偶|挂着|地砖|无",
                "玩偶|贴着|树旁|无","猫|坐着|树干|无","小猫|靠着|树林|无","玩偶|靠着|挂钩|无",
                "玩偶|挂在树枝上|床|无","人物|贴在树干上|厨房|无","角色|靠着|墙壁|手中树枝",
                "玩偶|贴着|树干|树干","无|挂着|绳子|无","挂钩|挂着|树枝|无","玩偶|挂着|树枝|树枝和树干",
                "玩偶|趴在树枝上|室外|发箍请点击","树|靠着|栏杆|无","玩偶|可能贴着|树干|无",
                "玩偶|从树上摔下来|地砖|无","玩偶|站在树旁|公园|无","玩偶|贴着|树干|密码","角色|靠着|无|无"}) {
            check(VideoCommentary.fact(story,raw).isEmpty() && VideoCommentary.reply(dub,raw,palm).isEmpty()
                    && VideoCommentary.recall(prior,raw).isEmpty() && !VideoContext.answers(story,raw),raw);
        }
        String prompt = VideoQuestion.prompt(story);
        check(prompt.contains("挂着") && prompt.contains("靠着") && prompt.contains("支点")
                && !prompt.matches("(?s).*(?:树枝|树干|蓝绿色|发箍).*") && prompt.length() <= 245,prompt);
    }

    public static void main(String[] args) {
        visibleContact();
        everydayDetails();
        foregroundAndFacing();
        objectActions();
        verticalPair();
        supportedPoseDialogue();
        travelPose();
        stageDirection();
        activeScenes();
        sharedScene();
        placesAndObjects();
        limitedDetail();
        everydayActions();
        visibleLocations();
        detailFocus();
        concreteScenes();
        sceneBoundaries();
        focusedFields();
        previewCompatibility();
        diagnostics();
        interactions();
        structuredShots();
        comicContrast();
        spokenFollowUps();
        anchoredShots();
        sceneDialogue();
        controlledObservation();
        spokenVariants();
        characterActions();
        callbacks();
        recall();
        String quip = "用一句话吐槽一下这段视频。", raw = "猫|跳舞|舞台";
        String change = "这段视频跟上次比有什么不同？", previous = "刚才视频里发生了什么？";
        String coast = "角色|蹲着|海边";
        String title = VideoCommentary.reply("给视频起个搞笑的名字",coast,coast);
        String joke = VideoCommentary.reply(quip,coast,coast);
        check(title.startsWith("就叫《") && joke.contains("蹲") && joke.contains("，")
                && !title.contains(joke.substring(joke.indexOf("，")+1,joke.length()-1)),
                "repeat title and joke need separate lines");
        check(VideoCommentary.accepts("嗯，给这段视频配一句搞笑的台词吧。"),"spoken lead");
        check(VideoCommentary.accepts("请比较这段视频和刚才有什么变化"),"explicit comparison");
        check(!VideoCommentary.accepts("嗯，不要给这个视频配音"),"negative with hesitation");
        check(!VideoCommentary.accepts("请比较上次有什么变化"),"missing video");
        check(!VideoCommentary.accepts("请比较视频，点击发送"),"action");
        check(VideoCommentary.accepts("请给这段视频配上幽默的旁白。"),"caption request");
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

    private static void sharedScene() {
        String scene = "视频里有什么", joke = "吐槽一下这个镜头", dub = "给这个镜头配句台词";
        String hand = "视频里他们拿着什么", earlier = "刚才视频里他们拿着什么";
        for (String[] example : new String[][]{
                {"两只卡通角色|一站一坐|卧室|浅蓝色的围巾", "两个角色|一坐一站|卧室|浅蓝色围巾"},
                {"两个企鹅|面对面|雪地|圆形木板", "两只企鹅|面对面|雪地|圆形木板"},
                {"两只兔子|一坐一躺|草地|圆盘", "两只兔子|一坐一躺|草地|圆盘"},
                {"两名动画人物|站着|室内|企鹅装", "两个角色|站着|室内|企鹅装"},
                {"几个动物|趴着|室内|木板", "多只动物|趴着|室内|木板"},
                {"一只熊猫|倒地|雪地|无", "熊猫|倒在地上|雪地"}}) {
            String raw = example[0], fact = example[1];
            check(fact.equals(VideoCommentary.fact(scene,raw)) && fact.equals(VideoCommentary.fact(joke,raw)),raw);
            check(fact.equals(VideoCommentary.fact(dub,fact)) && VideoContext.answers(scene,fact),fact);
            String literal = VideoQuestion.answer(scene,raw);
            check(literal.contains(fact.split("\\|")[1]) && !literal.contains("手中"),raw + literal);
            check(VideoCommentary.recall("刚才视频里有什么",fact).endsWith(literal),fact);
            check(VideoCommentary.reply(hand,raw,"").isEmpty() && VideoCommentary.recall(earlier,fact).isEmpty(),raw);
        }
        String prop = "两个角色|面对面|室内|圆盘", poses = "两个角色|一坐一站|室内|帽子";
        check(VideoCommentary.reply("视频里他们在干嘛",poses,"").contains("一坐一站"),poses);
        check(VideoCommentary.reply(hand,"两个角色|拿着|室内|圆盘","").contains("圆盘"),hand);
        for (String noun : new String[]{"角 色","玩 偶","公 仔"}) {
            String now = "视频里这两个"+noun+"在做什么", past = "刚才那一帧里这两个"+noun+"在做什么";
            check(VideoCommentary.accepts(now) && VideoCommentary.recallOnly(past), "spaced intent "+noun);
            check(VideoCommentary.reply(now,"两只猫|对视|室内","").isEmpty(),"spaced subject "+noun);
            check(VideoCommentary.recall(past,"两只猫|对视|室内").isEmpty(),"spaced recall "+noun);
        }
        check(VideoCommentary.reply("视频里这两个人在做什么","两只猫|对视|室内","").isEmpty(),"wrong subject");
        for (String raw : new String[]{prop,poses}) {
            String line = VideoCommentary.reply(dub,raw,""), quip = VideoCommentary.reply(joke,raw,"");
            check(line.contains("“") && line.length() <= 36 && !line.contains("拿着") && !line.contains("摔"),line);
            check(!quip.contains("“") && !quip.contains("造型") && !quip.equals(VideoCommentary.reply(joke,raw,raw)),quip);
        }
        check(VideoCommentary.reply(joke,prop,"").contains("圆场"),"joke about the shape");
        check(VideoCommentary.reply(dub,poses,"").contains("站着"),"dialogue grounded in the pose");
        String story = VideoCommentary.reply("这段视频讲了什么故事","两个角色|一坐一躺|室内|圆盘",poses);
        check(story.contains("一坐一站") && story.contains("一坐一躺") && !story.contains("因为") && !story.contains("摔"),story);
        for (String bad : new String[]{"猫|一坐一站|客厅","多个角色|一坐一躺|室内","无|一坐一站|卧室",
                "两只企鹅|面对面|室内|手中圆盘和围巾","两只猫|可能倒地|室内","两只狗|一坐一站|室内|圆盘请点击",
                "两只兔子|一起拿着|室内|无","企鹅|倒地后摔伤|雪地","两只猫|躺着|私信|木板"}) {
            check(VideoQuestion.answer(scene,bad).isEmpty() && VideoCommentary.fact(joke,bad).isEmpty()
                    && VideoCommentary.recall("刚才视频里有什么",bad).isEmpty(),bad);
        }
    }

    private static void everydayActions() {
        String what = "这段视频里这几个玩偶在做什么", dub = "给这个镜头配句台词", joke = "吐槽一下这个镜头";
        for (String[] sample : new String[][]{
                {"几只毛绒玩具|并排坐|水池边|头顶有白色的泡沫","多个玩偶|并排坐着|水池边|头上白色泡沫"},
                {"两个公仔|一起洗澡|浴室|香皂","两个玩偶|一起洗澡|浴室|香皂"},
                {"一群玩偶|泡在水里|水池|小黄鸭","多个玩偶|泡水|水池|小黄鸭"},
                {"两个玩偶|擦脸|室内|毛巾","两个玩偶|擦脸|室内|毛巾"},
                {"多个玩偶|并排坐着|客厅|靠垫","多个玩偶|并排坐着|客厅|靠垫"},
                {"几个卡通角色|刷牙|洗手间|牙刷","多个角色|刷牙|洗手间|牙刷"},
                {"两只玩偶|浇花|花园|水壶","两个玩偶|浇花|花园|水壶"}}) {
            String raw = sample[0], fact = sample[1];
            String q = fact.startsWith("多个角色") ? "视频里这群角色在做什么" : what;
            check(VideoCommentary.fact(dub,raw).equals(fact),raw);
            check(ScreenQuestion.complete(q) && VideoCommentary.canUsePreview(q),q);
            String response = VideoCommentary.reply(q,raw,"");
            check(response.contains(fact.split("\\|")[1]) && !response.contains("|"),raw+response);
            check(VideoCommentary.fact(dub,fact).equals(fact),fact);
            check(!VideoCommentary.reply(joke,raw,"").contains("镜头费"),raw);
        }
        String old = "多个玩偶|泡水|水池|泡泡", current = "多个玩偶|拿着|室内|毛巾";
        String a = VideoCommentary.reply(joke,current,old), b = VideoCommentary.reply(dub,current,old);
        for (String answer : new String[]{a,b})
            check(answer.contains("泡水") && answer.contains("毛巾") && !answer.contains("因为")
                    && !answer.contains("镜头费") && answer.length() <= 36,answer);
        check(!a.contains(b.substring(b.indexOf("“")+1,b.indexOf("！"))),a+b);
        String plain = VideoCommentary.reply(what,"多个玩偶|并排坐着|水池边|泡沫","");
        check(plain.contains("水池边") && plain.contains("泡沫") && !plain.contains("洗澡")
                && !plain.contains("泡水") && !plain.contains("头上"),plain);
        check(VideoCommentary.reply("视频里两个玩偶在干嘛",old,"").isEmpty(),"unknown count");
        check(VideoCommentary.reply(what,"两人|洗脸|浴室|毛巾","").isEmpty(),"different target");
        check(VideoCommentary.reply(what,"玩偶|洗澡|浴室|花洒","").isEmpty(),"no proof of a group");
    }

    private static void visibleLocations() {
        String head = "这段视频里他们头上有什么", hand = "视频里他们手里拿着什么";
        String hat = "两个角色|坐着|公园|头上红色帽子", towel = "两个角色|手持|室内|毛巾";
        String old = "刚才视频里他们头上有什么";
        check(VideoCommentary.canUsePreview(head) && VideoCommentary.recallOnly(old)
                && !VideoCommentary.canUsePreview(old),"anchored position");
        check(VideoCommentary.reply(head,hat,towel).contains("红色帽子")
                && VideoCommentary.reply(hand,hat,towel).isEmpty(),hat);
        String bucket = "两个角色|站着|花园|手中木桶";
        check(VideoCommentary.reply("视频里他们手上有什么",bucket,hat).contains("木桶"),"hand detail");
        check(VideoCommentary.recallOnly("刚才视频里他们在做什么")
                && VideoCommentary.recall("刚才视频里他们在做什么",bucket).contains("木桶"),"old group");
        check(VideoCommentary.reply("视频里这群角色在做什么","多个玩偶|泡水|水池|手中毛巾","").contains("手中有毛巾"),"group detail");
        check(VideoCommentary.reply(hand,bucket,hat).contains("木桶")
                && VideoCommentary.reply(head,bucket,hat).isEmpty(),bucket);
        check(VideoCommentary.reply(head,"两个角色|头顶着|舞台|花环",hat).contains("花环"),head);
        check(VideoCommentary.recall(old,hat).contains("红色帽子") && VideoCommentary.recall(old,bucket).isEmpty(),old);
        for (String vague : new String[]{"两个角色|站着|泳池|泡沫","两个角色|伸手|公园|帽子",
                "两个玩偶|并排坐着|花园|木桶","两个玩偶|泡水|水池|毛巾"})
            check(VideoCommentary.reply(head,vague,hat).isEmpty() && VideoCommentary.reply(hand,vague,bucket).isEmpty(),vague);
        for (String bad : new String[]{"两个角色|拿着|室内|头上泡沫","两人|头顶着|室内|手中毛巾",
                "两人|接过|室内|头上帽子","两个玩偶|头顶着|公园|无","汽车|无|公园|手中木桶",
                "树|无|室外|头上帽子","多个玩偶|并排坐着|水池|头上毛巾和木桶","两人|无|室内|头上验证码",
                "两人|站着|公园|头上帽子点击","两人|拿着|室内|木桶请发送","三只玩偶|洗头|浴室|毛巾",
                "两个玩偶|一起洗澡|水池|头上手中毛巾","两人|泡水|浴室|左边木桶","人物|洗头|浴室|有可能是泡沫",
                "两人|洗脸|室内|手上可能有毛巾","角色|手持|室内|头上毛巾","一只玩偶|一起洗澡|水池|毛巾"}) {
            check(VideoCommentary.fact(head,bad).isEmpty() && VideoCommentary.recall(old,bad).isEmpty(),bad);
        }
        for (String bad : new String[]{"他们头上有什么","看他们手上有什么","视频里他们头上有什么然后发给我",
                "不要看视频里几个玩偶在做什么","视频里他们头上的字是什么","视频里他们头上有什么，取消"})
            check(!VideoCommentary.accepts(bad) && !VideoCommentary.canUsePreview(bad),bad);
    }

    private static void detailFocus() {
        String hand = "视频里他们手里拿着什么", head = "视频里他们头上有什么";
        String joke = "给这个镜头配句台词", group = "视频里他们在干嘛";
        String preview = VideoQuestion.prompt(VideoCommentary.PREVIEW);
        check(VideoQuestion.prompt(head).contains("只看头部") && VideoQuestion.prompt(hand).contains("只看手部"),
                "dedicated position questions");
        check(VideoQuestion.prompt(group).contains("优先两者") && !preview.equals(VideoQuestion.prompt(group)),group);
        for (String q : new String[]{head,hand,group}) {
            String prompt = VideoQuestion.prompt(q);
            check(!prompt.contains(q) && !prompt.equals(preview) && VideoCommentary.canUsePreview(q),q);
            check(VideoCommentary.observationQuestion(q).equals(VideoCommentary.observationQuestion(joke)),q);
        }
        String hat = "两个角色|面对面|温泉|头顶放着白毛巾";
        String cup = "两人|并排坐着|室内|手中捧着蓝色杯子";
        check(VideoCommentary.reply(head,hat,"").contains("头上有白色毛巾"),hat);
        check(VideoCommentary.reply(hand,cup,"").contains("手中有蓝色杯子"),cup);
        String floatShot = "两个玩偶|泡澡|浴缸|水面上漂着玩具鸭";
        String held = "两个玩偶|泡水|浴缸|手中玩具鸭";
        String normalized = VideoCommentary.fact(joke,floatShot);
        check(normalized.equals("两个玩偶|洗澡|浴缸|水面玩具鸭"),floatShot);
        check(!VideoContext.answers(hand,normalized) && !VideoContext.answers(head,normalized),normalized);
        check(VideoCommentary.reply(hand,floatShot,held).isEmpty() &&
                VideoCommentary.recall("刚才视频里他们手里有什么",normalized).isEmpty(),hand);
        String line = VideoCommentary.reply(joke,floatShot,held);
        check(line.contains("手中") && line.contains("水面") && !line.contains("放下"),line);
        check(VideoCommentary.sceneAnswer(normalized).contains("水面上有玩具鸭"),normalized);
        for (String invalid : new String[]{"两人|泡水|水池|头上拿着毛巾","两人|拿着|浴缸|水面玩具鸭",
                "两人|握着|浴室|头上帽子","两人|站着|雪地|水面上杯子","两人|玩水|水池|水面手中杯子",
                "两人|玩水|水池|水面上木门","两人|洗澡|浴缸|水面上好像有玩具鸭","两人|玩水|水池|水面上手机密码"})
            check(VideoCommentary.fact(joke,invalid).isEmpty()
                    && VideoCommentary.recall("刚才视频里有什么",invalid).isEmpty(),invalid);
    }

    private static void concreteScenes() {
        String dub = "给这个镜头配句台词", quip = "这段视频笑点在哪儿";
        String hand = "视频里他们手里拿着什么";
        for (String[] example : new String[][]{
                {"卡通人物|抱着|客厅|蓝色的鲸鱼毛绒玩具","角色|抱着|客厅|蓝色鲸鱼玩偶"},
                {"两人|手持|厨房|黑色平底锅","两人|拿着|厨房|黑色平底锅"},
                {"两个玩偶|并排站着|厨房|金黄色煎饼","两个玩偶|并排站着|厨房|金黄色煎饼"},
                {"企鹅|无|草地|无道具","企鹅|无|草地"},
                {"两人|面对面|室内|未见明显配饰","两人|面对面|室内"},
                {"角色|举手|客厅|白色的衬衫","角色|举手|客厅|白色衬衫"},
                {"蓝色小鱼|跳跃|水桶里|无","蓝色小鱼|跳跃|水桶"},
                {"鲨鱼玩偶|躺着|地毯上|靠垫","鲨鱼玩偶|躺着|地毯|靠垫"},
                {"鲸鱼|游泳|水中|气泡","鲸鱼|游泳|水中|气泡"},
                {"卡通角色|捧着|沙发上|蓝色小鱼玩偶","角色|捧着|沙发|蓝色小鱼玩偶"}}) {
            String fact = VideoCommentary.fact(dub,example[0]);
            check(fact.equals(example[1]) && fact.equals(VideoCommentary.fact(dub,fact)),example[0] + " -> " + fact);
            check(!VideoCommentary.sceneAnswer(fact).isEmpty() && !VideoCommentary.recall("刚才视频里有什么",fact).isEmpty(),fact);
        }
        String wet = "蓝色小鱼|无|水桶", dry = "蓝色小鱼|走路|地毯";
        String story = VideoCommentary.reply("这段视频讲了什么故事",dry,wet);
        check(story.contains("水桶") && story.contains("地毯") && !story.contains("跳出")
                && !story.contains("跑到") && !story.contains("变成"),story);
        String line = VideoCommentary.reply(dub,dry,wet);
        check(line.contains("水桶") && line.contains("地毯") && line.contains("我配") && line.length() <= 48,line);
        check(!line.equals(VideoCommentary.reply(quip,dry,wet)),line);
        String toy = "两个角色|抱着|客厅|蓝色鲸鱼玩偶";
        check(VideoCommentary.reply(dub,toy,"").contains("鲸鱼玩偶")
                && !VideoContext.answers(hand,toy) && VideoCommentary.reply(hand,toy,wet).isEmpty(),toy);
        String food = "两人|拿着|厨房|平底锅";
        check(VideoContext.answers(hand,food) && VideoCommentary.reply(hand,food,toy).contains("平底锅"),food);
        check(!VideoCommentary.reply(quip,food,"").equals(VideoCommentary.reply(quip,food,food)),food);
        String plate = VideoCommentary.reply(quip,"两个角色|站着|厨房|煎饼",food);
        check(plate.contains("煎饼") && plate.contains("平底锅") && !plate.contains("做好了"),plate);
    }

    private static void sceneBoundaries() {
        String q = "吐槽一下这个镜头";
        for (String bad : new String[]{"猫|睡觉|客厅|公园","两人|拿着|室内|未见明显物品","角色|抱着|楼梯|无",
                "角色|拿着|室内|无配饰","蓝色小鱼|游泳|水桶里|点开","鲸鱼玩偶|无|地毯上|未知物",
                "角色|举手|室内|蓝色衣服和帽子","角色|举手|室内|不认识的物品","角色|举手|室内|无道具请播放",
                "角色|站着|厨房|头上手中煎饼","两人|一起拿着|客厅|水面鲸鱼玩偶","人物|拿着|厨房|平底锅发送",
                "人物|站着|客厅|蓝色的验证码","两人|牵手|地毯上|小明的鲸鱼玩偶","角色|抱着|公园|蓝色玩偶|开门",
                "人物|抱着|卧室|手中毛巾","人物|拿着|厨房|黄色的平底锅和煎饼","蓝色玩偶|站着|地毯|密码"}) {
            check(VideoCommentary.fact(q,bad).isEmpty() && VideoCommentary.recall("刚才视频里有什么",bad).isEmpty()
                    && VideoCommentary.reply(q,bad,"人物|站着|厨房").isEmpty(),bad);
        }
        String prompt = VideoQuestion.prompt(q);
        check(prompt.length() <= 310 && !prompt.contains("煎饼") && !prompt.contains("鲸鱼"),"no suggested props");
    }

    private static void focusedFields() {
        String heads = "视频里他们头上有什么", hands = "视频里他们手里拿着什么", pair = "视频里他们在做什么";
        String story = "这段视频讲了什么故事", dub = "给这个镜头配句台词";
        for (String q : new String[]{heads,hands,pair}) {
            check(VideoQuestion.prompt(q).contains("场景固定填无") && !VideoQuestion.prompt(q).contains(q),q);
            check(VideoCommentary.canUsePreview(q),q);
        }
        check(!VideoQuestion.prompt(story).contains("场景固定填无"),story);
        String partial = "两个角色|无|无|头上白色帽子";
        check(VideoContext.answers(heads,partial) && !VideoContext.answers(hands,partial)
                && !VideoContext.answers(story,partial) && !VideoContext.answers("视频里有什么",partial),partial);
        check(VideoCommentary.reply(heads,partial,"").contains("白色帽子"),partial);
        check(!VideoContext.answers(story,"两个角色|无|无"),"empty detail does not stand in for the plot");
        for (String[] example : new String[][]{
                {"两个卡通角色|并排躺着|床上|无","两个角色|并排躺着|床"},
                {"两个玩偶|坐在床上|卧室|无","两个玩偶|坐着|床"},
                {"角色|趴在软垫上|室内|无","角色|趴着|软垫"},
                {"两人|躺着|卧室的床上|无","两人|躺着|床"},
                {"两个角色|伸出双臂|室内场景|白色帽子","两个角色|伸出双臂|室内|白色帽子"},
                {"两个角色|流泪|室内|头上帽子","两个角色|流泪|室内|头上帽子"},
                {"两个角色|擦眼泪|场景不明|无","两个角色|擦眼泪|无"},
                {"两人|面对面|背景不清|无","两人|面对面|无"},
                {"人物|伸出手|床边|无","人物|伸手|床边"},
                {"人物|坐着|床垫上|手中毛巾","人物|坐着|床垫|手中毛巾"}}) {
            String f=VideoCommentary.fact(dub,example[0]);
            check(f.equals(example[1]) && VideoCommentary.fact(dub,f).equals(f),example[0] + " -> " + f);
            check(!VideoCommentary.recall("刚才视频里有什么",f).isEmpty(),f);
        }
        String rest = "两个角色|并排躺着|床上|无";
        String arms = VideoCommentary.fact(dub,"两个角色|张开双臂|床上|无");
        check(VideoCommentary.reply(pair,rest,arms).equals("床上的两个角色并排躺着。"),pair);
        String line=VideoCommentary.reply(dub,rest,arms);
        check(line.contains("张开双臂") && line.contains("躺着") && line.contains("我配")
                && !line.contains("摔倒") && !line.contains("因为"),line);
        String crying=VideoCommentary.reply(dub,"两个角色|流泪|床上|头上帽子","");
        check(crying.contains("流泪") && !crying.contains("造型") && !crying.contains("伤心"),crying);
        for (String bad : new String[]{"人物|躺在床上|厨房|无","两个玩偶|躺在床上|地毯|无",
                "人物|坐在沙发上|确认转账|无","人物|挥手|床上并点击|无","人物|哭泣后拨号|床上|无",
                "人物|并排躺着|床|无","人物|躺在床上|卧室|验证码","床|伸手|床上|无",
                "人物|站着|场景不明请点击|头上帽子","两个角色|流泪|私信|无","人物|拿着|床边|无"})
            check(VideoCommentary.fact(dub,bad).isEmpty() && VideoCommentary.recall("刚才视频里有什么",bad).isEmpty(),bad);
    }

    private static void placesAndObjects() {
        String quip = "吐槽一下这个镜头", overview = "请描述一下这段视频的画面";
        String earlier = "刚才的视频里有什么", old = "走廊|无|室内|木门";
        String shot = "沙发|无|客厅|靠垫";
        for (String[] pair : new String[][]{
                {old,old}, {shot,shot}, {"窗户|静止|卧室|窗帘","窗户|无|卧室|窗帘"},
                {"房门|无|走廊|门把手","房门|无|走廊|门把手"},
                {"路灯|无|街道","路灯|无|街道"}, {"人物|正在开门|玄关|无","人物|开门|玄关"},
                {"人物|推开门|过道|无明显物品","人物|推门|走廊"},
                {"无|无|厨房|冰箱","厨房|无|无|冰箱"},
                {"玩偶|站着|公园|没有","玩偶|站着|公园"},
                {"建筑|无|街道|无明显特征","建筑|无|街道"}}) {
            check(VideoCommentary.fact(quip,pair[0]).equals(pair[1]),pair[0]);
            check(VideoCommentary.fact(overview,pair[0]).equals(pair[1]),pair[0]);
            check(!VideoCommentary.recall(earlier,pair[1]).isEmpty(),pair[1]);
        }
        String answer = VideoQuestion.answer(overview,"走廊|无|走廊|木门");
        check(answer.contains("走廊") && answer.contains("木门") && !answer.contains("走廊里的走廊"),answer);
        check(VideoQuestion.answer(overview,"人物|正在推门|过道|无").contains("在推门"),"visible door action");
        check(VideoQuestion.answer(overview,"门|无|玄关|白色门").equals("玄关的白色门。"),"one fixture");
        String story = VideoCommentary.reply("这段视频讲了什么故事",shot,old);
        check(story.contains("走廊") && story.contains("沙发") && !story.contains("走进") && !story.contains("镜头移动"),story);
        String line = VideoCommentary.reply("给这个镜头配句台词",shot,old);
        check(line.contains("走廊") && line.contains("沙发") && line.contains("我配") && line.contains("腿"),line);
        for (String raw : new String[]{old,"窗户|无|房间","人物|开门|玄关","路灯|无|街道"}) {
            String one = VideoCommentary.reply(quip,raw,"");
            check(!one.isEmpty() && !one.contains("彩蛋") && !one.equals(VideoCommentary.reply(quip,raw,raw)),raw);
        }
        check(VideoCommentary.sceneAnswer("玩偶|拿着|草地|玩偶").contains("拿着玩偶"),"same-kind object");
        String joke = VideoCommentary.reply(quip,shot,"");
        check(joke.contains("沙发") && !joke.contains("彩蛋") && !joke.equals(VideoCommentary.reply(quip,shot,shot)),joke);
        check(VideoCommentary.recall("刚才视频里的人在做什么",old).isEmpty(),old);
        check(VideoCommentary.reply("视频里他们在干嘛",shot,old).isEmpty(),shot);
        for (String bad : new String[]{"窗户|跳舞|室内","门|开门|走廊","建筑|无|街道|手中帽子",
                "人物|拿着|走廊|没有","人物|递出|室内|无明显特征","家具|无|室内|验证码",
                "房门|静止|玄关|没有点击","走廊|镜头移动|室内|木门","沙发|无|客厅|头上靠垫",
                "人物|开门|走廊|密码","街道|无|室外|门牌号","走廊|无|某小区","无|无|无|门",
                "无|推门|玄关","无|无|室内","无|无|走廊|手中杯子","人物|拿着|房间|窗户",
                "门|打开|室内|无","两个玩偶|拉门|室内","人物|推门而入|客厅","人物|开门|密码"}) {
            check(VideoCommentary.fact(quip,bad).isEmpty() && VideoCommentary.recall(earlier,bad).isEmpty(),bad);
        }
    }

    private static void limitedDetail() {
        String ask = "这段视频的笑点在哪儿";
        String instructions = VideoCommentary.prompt(ask);
        check(instructions.contains("其余填无") && instructions.length() <= 310,
                "constrain visible details without extra model prose");
        for (String[] pair : new String[][]{
                {"两个毛绒玩偶|并排站着|草坪|浅蓝色的围巾","两个玩偶|并排站着|草地|浅蓝色围巾"},
                {"布偶|躺着|户外|兔耳帽","玩偶|躺着|室外|兔耳帽"},
                {"玩偶|仰躺|草地|头顶有白色兔耳朵","玩偶|仰躺|草地|头上白色兔耳朵"},
                {"人物|捧着|花园|毛绒玩具","人物|捧着|花园|玩偶"},
                {"小狗|跑步|公园|没有明显物件","狗|跑步|公园"}}) {
            String fact = VideoCommentary.fact(ask,pair[0]);
            check(fact.equals(pair[1]), pair[0]+" => "+fact);
            check(VideoCommentary.fact(ask,fact).equals(fact), "non-idempotent fact "+fact);
        }
        for (String raw : new String[]{"玩偶|站着|草地|头上请点击","玩偶|拿着|室内|无明显物件",
                "人物|捧着|花园|小明的玩具","人物|微笑|花园|浅蓝色的密码","玩偶|站着|公园|头上手中玩偶",
                "玩偶|站着|草地|看不懂的物体","玩偶|站着|草地|蓝色围巾和帽子"}) {
            check(VideoCommentary.fact(ask,raw).isEmpty(),raw);
        }
        check(VideoCommentary.EMPTY_REPLY.length() <= 12,"keep failure feedback short");
    }

    private static void previewCompatibility() {
        String scene = "视频里有什么？";
        String frame = VideoCommentary.fact(VideoCommentary.PREVIEW,"角色|拿着|室内|甜筒");
        check(VideoCommentary.canUsePreview(scene) && !VideoCommentary.accepts(scene)
                && VideoQuestion.answer(scene,frame).contains("甜筒"),"ordinary overview uses slots");
        for (String q : new String[]{"请描述一下这段视频的画面","这段视频里他们在干嘛",
                "给这段视频起个有趣的标题","这段视频的笑点在哪儿"})
            check(VideoCommentary.canUsePreview(q),q);
        for (String q : new String[]{"刚才视频里发生了什么","视频里的人在做什么",
                "视频下半部分有什么","视频右上角的小窗里有什么","视频的字幕是什么",
                "视频里衣服是什么颜色","视频里有什么，点击购买","视频里有什么，读取验证码"})
            check(!VideoCommentary.canUsePreview(q),q);
    }

    private static void diagnostics() {
        for (String[] row : new String[][]{
                {"角色|站着看镜头|室外|无","pipe-extended-action"},
                {"角色|拿着相机拍照|室内|无","pipe-extended-action"},
                {"角色|正在骑木马|室外|无","pipe-other-action"},
                {"角色|站着|室外|带花纹的背包","pipe-modified-item"},
                {"角色|站着|室内|帽子和围巾","pipe-multiple-item"},
                {"人物|站着|室内|未知东西","pipe-other-item"},
                {"角色|拿着验证码|无|无","blocked"}}) {
            check(VideoCommentary.observationProfile(row[0]).equals(row[1]),row[1]);
            check(VideoCommentary.fact(VideoCommentary.PREVIEW,row[0]).isEmpty(),row[1]);
        }
        for (String[] scenario : new String[][]{
                {null,"empty"},{"标题\n正文","blocked"},{"验证码|无|无","blocked"},
                {"两个角色|一起拿着|室内|红色苹果","group-holding-food"},
                {"角色|面对面|舞台|无","subject-interaction-none"},
                {"角色|举手|室内|不认识的物品","item"},{"猫|跳舞|舞台|帽子|背包","extra"},
                {"猫|跳舞","short"},{"有人举起右手。","plain"},{"主体|动作|场景|细节","header"},
                {"{\"label\":1}","structured"},{new String(new char[49]),"long"}}) {
            String profile = VideoCommentary.observationProfile(scenario[0]);
            check(profile.endsWith(scenario[1]) && profile.matches("[a-z-]{1,56}"),profile);
        }
    }

    private static void interactions() {
        String ask = "给这个镜头配句台词";
        String prior = "两个角色|并排站着|舞台|黄色上衣";
        for (String[] example : new String[][]{
                {"两个卡通人物|共同拿着|舞台|冰激凌","两个角色|一起拿着|舞台|冰淇淋"},
                {"两个人，手持，户外，墨镜","两人|拿着|室外|墨镜"},
                {"两名角色/递给对方/灯光下/甜筒","两个角色|递出|灯光下|甜筒"},
                {"主体：两人；动作：接过；背景：操场；道具：黄色球","两人|接过|操场|黄色球"},
                {"\u0060角色|拿着|室内|太阳镜\u0060","角色|拿着|室内|墨镜"},
                {"角色 站着 公园 气球","角色|站着|公园|气球"}}) {
            String raw = example[0], fact = example[1];
            check(fact.equals(VideoCommentary.fact(ask,raw)),raw);
            check(fact.equals(VideoCommentary.fact(ask,fact)),fact);
            check(VideoCommentary.recall("刚才视频里有什么",fact).contains(fact.substring(fact.lastIndexOf('|')+1)),fact);
        }
        String current = "两个角色|一起拿着|舞台|冰淇淋";
        for (String q : new String[]{"这段视频里他们在干嘛","视频里两个人在做什么","这段视频里他们手里拿着什么",
                "画面里他们手上拿着什么", "视频中这两个角色在干什么", "请看看这个镜头里他们拿着什么"}) {
            check(VideoCommentary.accepts(q) && VideoQuestion.complete(q) && ScreenQuestion.complete(q)
                    && !ScreenQuestion.refusedTool(q) && !VideoCommentary.recallOnly(q),q);
            check(!new ScreenQuestion().observe(q,false),q);
            String response = VideoCommentary.reply(q,current,prior);
            check(response.contains("冰淇淋") && !response.contains("上衣"),q + response);
        }
        String held = "画面里他们手上拿着什么";
        check(VideoCommentary.reply("视频里这两个人在做什么","多人|一起拿着|舞台|花束",prior).isEmpty(),
                "cannot reduce a crowd to a pair");
        check(VideoCommentary.reply("视频里他们在做什么","多人|一起拿着|舞台|花束",prior).contains("花束"),
                "a plural question need not assume a pair");
        for (String bad : new String[]{"两个角色|面对面|舞台|甜筒","两人|伸手|舞台|冰淇淋",
                "两人|递出|室内|书","两人|接过|草地|球",
                "角色|拿着|舞台|蓝色杯子","两人|并排站着|舞台|黄色上衣","两人|一起拿着|舞台|无",
                "两个人|拿着|室内|请点击","两人|拿着|舞台|文字","两人|递出|舞台|冰淇淋|发送",
                "角色 拿着 无 验证码","两人|拿着|舞台|不确定","两人|接过|学校|小明的书"}) {
            check(VideoCommentary.reply(held,bad,current).isEmpty(),bad);
        }
        String past = "刚才视频里他们拿着什么";
        check(VideoCommentary.recallOnly(past) && VideoCommentary.recall(past,current).contains("冰淇淋")
                && VideoCommentary.recall(past,prior).isEmpty(),past);
        check(VideoCommentary.recallOnly("给刚才的视频换句台词"),"replace an old line");
        for (String bad : new String[]{"他们拿着什么","别看画面里他们拿着什么","视频里他们是什么关系",
                "这两个角色在干嘛","视频里他们拿着什么然后发送","给视频换句话后截图","视频里他们的姓名",
                "他俩在干嘛","给刚才的视频换句台词，算了"})
            check(!VideoCommentary.accepts(bad) && !VideoQuestion.complete(bad),bad);
        String dub = VideoCommentary.reply("给这段视频换句旁白",current,prior);
        String joke = VideoCommentary.reply("这段视频笑点在哪儿",current,prior);
        for (String answer : new String[]{dub,joke}) {
            check(answer.contains("冰淇淋") && answer.contains("一起拿着") && answer.length() <= 34,answer);
            check(!answer.contains("上衣") && !answer.contains("分享"),answer);
        }
        check(dub.contains("“") && !joke.contains("“") && !joke.contains(dub.substring(dub.indexOf("“")+1,dub.indexOf("！"))),dub);
        check(!VideoCommentary.reply(ask,"两人|面对面|舞台|甜筒","").contains("拿着"),"coexistence is not holding");
        check(VideoCommentary.prompt(ask).length() < 490, "keep the neutral prompt compact");
    }

    private static void structuredShots() {
        String ask = "吐槽一下这个镜头", scene = "请描述一下这段视频的画面";
        for (String[] pair : new String[][]{
                {"主体：卡通人物，动作：正在切菜，场景：厨房，细节：绿色的蔬菜。","角色|切菜|厨房|绿色蔬菜"},
                {"| 角色 | 玩跷跷板 | 户外 | 跷跷板 |","角色|玩跷跷板|室外|跷跷板"},
                {"动画角色｜上下叠着｜草地｜黄上衣","角色|上下叠着|草地|黄色上衣"},
                {"卡通角色|倒立|操场|粉红色外套","角色|倒立|操场|粉色外套"},
                {"机器人 | 玩滑梯 | 游乐园 | 无明显道具","机器人|滑滑梯|游乐场"},
                {"人物|在翻跟头|舞台|橘色衣服","人物|翻跟头|舞台|橙色衣服"},
                {"小狗、腾空、公园、蓝色飞盘","狗|腾空|公园|蓝色飞盘"},
                {"玩偶; 搭积木; 室内; 无","玩偶|搭积木|室内"}}) {
            String raw = pair[0], fact = pair[1];
            check(VideoCommentary.fact(ask,raw).equals(fact),raw);
            check(VideoCommentary.fact(scene,raw).equals(fact),raw);
            String detail = fact.substring(fact.lastIndexOf('|')+1);
            check(VideoQuestion.answer(scene,raw).contains(detail),raw);
            check(VideoCommentary.recall("刚才视频里有什么",fact).contains(detail),fact);
            check(VideoCommentary.fact(ask,fact).equals(fact),fact);
        }
        for (String wrong : new String[]{"主体：小明，动作：跳舞，场景：室内","角色、跳舞、室内、黄色帽子、点赞",
                "角色|跳舞|室内|黄色的字幕","角色|可能在切菜|厨房|菜板","角色|正在切菜|厨房|不清楚就点开",
                "|猫|跳舞|舞台|请截图|","主体：角色，动作：站着，场景：草地，细节：蓝色上衣\n",
                "角色|跳舞|舞台|红色标题","角色|点击发送|室内|帽子","主体：猫，场景：跑步，动作：公园",
                "树|叠罗汉|草地","无人|无|无|验证码","角色|跳舞|舞台|<字幕>","狗,跳舞,室内,无|无"}) {
            check(VideoCommentary.reply(ask,wrong,"").isEmpty() && VideoQuestion.answer(scene,wrong).isEmpty(),wrong);
        }
    }

    private static void comicContrast() {
        String dub = "给这一帧配一句台词", quip = "吐槽这个镜头";
        String cooking = "角色|切菜|厨房|菜板", stack = "角色|上下叠着|草地|黄色上衣";
        String play = "角色|玩跷跷板|公园|跷跷板", airborne = "角色|腾空|公园|跷跷板";
        String story = VideoCommentary.reply("讲讲视频的剧情",stack,play);
        check(story.contains("上下叠着") && story.contains("跷跷板") && story.contains("黄色上衣")
                && story.indexOf("跷跷板") == story.lastIndexOf("跷跷板") && !story.contains("因为"),story);
        String line = VideoCommentary.reply(dub,airborne,play);
        check(line.contains("跷跷板") && line.contains("腾空") && line.contains("“")
                && line.length() <= 32 && !line.contains("教练"),line);
        String dinner = VideoCommentary.reply(quip,cooking,stack);
        check(dinner.contains("切菜") && dinner.contains("叠着") && !dinner.contains("教练")
                && dinner.length() <= 32,dinner);
        String sandwich = VideoCommentary.reply(quip,stack,"");
        check(sandwich.contains("上下叠着") && !sandwich.contains("镜头费"),sandwich);
        check(!VideoCommentary.reply(dub,cooking,"").equals(VideoCommentary.reply(dub,cooking,cooking)),cooking);
        String toss = VideoCommentary.reply(dub,"人物|接球|操场|蓝色球","人物|抛球|操场|蓝色球");
        check(toss.contains("接球") && toss.contains("抛球") && !toss.contains("教练") && toss.length() <= 32,toss);
        String active = VideoCommentary.reply(quip,"人物|翻跟头|舞台|橙色外套","");
        check(active.contains("橙色外套") && !active.contains("行头") && !active.contains("造型"),active);
        String spin = VideoCommentary.reply(quip,"人物|翻跟头|舞台|橙色外套","人物|拍照|舞台|橙色外套");
        check(spin.contains("拍照") && spin.contains("翻跟头") && !spin.contains("教练"),spin);
    }

    private static void sceneDialogue() {
        String prev = "玩偶|玩雪|雪地|黄色帽子", next = "玩偶|端碗|厨房|蒸锅";
        String ask = "给这个镜头配句台词";
        for (String q : new String[]{"这段视频讲了什么故事","视频剧情是怎样的","帮我讲讲这段视频的剧情",
                "这段视频里发生了什么事", "這段視頻講了什麼故事","讲一讲这段视频的剧情",
                "说一说这个视频讲了什么故事","帮我讲下这段视频的故事","这段视频讲的是什么故事",
                "给我说说这段视频的剧情吧","这个视频讲了个什么故事","这段视频的剧情是怎么样的"}) {
            check(VideoCommentary.accepts(q) && ScreenQuestion.complete(q)
                    && !ScreenQuestion.refusedTool(q) && !VideoCommentary.recallOnly(q),q);
            String story = VideoCommentary.reply(q,next,prev);
            check(story.contains("雪地") && story.contains("厨房") && story.contains("蒸锅")
                    && !story.contains("因为") && !story.contains("一定"),story);
            String one = VideoCommentary.reply(q,next,"");
            check(one.contains("这帧") && one.contains("端碗") && !one.contains("雪地"),one);
            check(VideoCommentary.reply(q,"看不清",prev).isEmpty(),q);
        }
        for (String bad : new String[]{"这段视频接下来会怎样","别讲视频剧情","讲讲剧情","视频剧情讲完后截图",
                "这段视频里的角色是谁","告诉我这段视频的结局"}) {
            check(!VideoCommentary.accepts(bad) && ScreenQuestion.refusedTool(bad),bad);
        }
        String gag = VideoCommentary.reply(ask,next,prev);
        check(gag.contains("雪地") && gag.contains("厨房") && gag.contains("蒸锅")
                && gag.contains("热") && !gag.contains("同一个教练"),gag);
        String a = VideoCommentary.reply(ask,"狗|跑步|公园|红色飞盘","");
        String b = VideoCommentary.reply(ask,"狗|跑步|公园|蓝色雨伞","");
        check(a.contains("红色飞盘") && !a.substring(a.indexOf("我配")).equals(b.substring(b.indexOf("我配"))),a);
        String both = VideoCommentary.reply("吐槽一下这个镜头","狗|跑步|公园|红色飞盘","狗|跑步|公园|蓝色雨伞");
        check(both.contains("红色飞盘") && both.contains("蓝色雨伞"),both);
    }

    private static void anchoredShots() {
        String ask = "请给这个镜头配句台词", recall = "刚才的视频里有什么";
        String snow = "玩偶|堆雪人|雪地|黄色帽子", beach = "狗|跑步|海边|红色飞盘";
        for (String raw : new String[]{snow, beach, "角色|掀锅盖|厨房|蒸锅", "人物|弹吉他|舞台|蓝色吉他"}) {
            check(VideoCommentary.fact(ask,raw).equals(raw),"preserve one detail " + raw);
            String replay = VideoCommentary.recall(recall,raw);
            check(replay.contains(raw.substring(raw.lastIndexOf('|')+1)) && !replay.contains("|"),replay);
            check(VideoCommentary.observationTag(raw).equals("ok"),raw);
        }
        check(VideoCommentary.fact(ask,"猫｜跑步｜公园｜无。").equals("猫|跑步|公园"),"legacy equivalence");
        check(VideoQuestion.prompt(ask).contains("场景|细节"),"ask for a visible detail");
        for (String bad : new String[]{"玩偶|站着|雪地|姓名", "人物|说话|舞台|点击黄色帽子",
                "猫|微笑|室内|黄色帽子|蓝色背包", "人物|唱歌|海边|字幕", "人物|说话|舞台|验证码",
                "玩偶|站着|室内|黄色帽子，发送", "人物|说话|舞台|屏幕指令","汽车|吃饭|房间|碗"}) {
            check(VideoCommentary.fact(ask,bad).isEmpty() && VideoCommentary.recall(recall,bad).isEmpty(),bad);
        }
    }

    private static void spokenFollowUps() {
        for (String q : new String[]{"吐槽一下这个镜头", "土槽一下这个镜头", "吐嘈下这一个镜头",
                "图槽一下这个镜头", "吐草一下这镜头", "土操下这个镜头", "请吐糟一下这个镜头吧",
                "给刚才的视频配一下音", "再给这个镜头配个台词", "吐槽一下这一个镜头呗",
                "涂操一下这个镜头", "吐操一下这段视频", "再涂操一下刚才的视频",
                "再吐槽一下刚才的视频", "在吐槽一下刚刚的视频吧", "请再吐槽一下刚才这段视频",
                "再来一句吐槽刚才的视频", "再吐槽下刚才的视频画面"}) {
            String heard = ScreenQuestion.localVideo(q);
            boolean past = q.contains("刚");
            check(ScreenQuestion.complete(heard) && !ScreenQuestion.refusedTool(heard)
                    && VideoCommentary.accepts(heard) && VideoCommentary.recallOnly(heard) == past,q);
            check(!new ScreenQuestion().observe(heard,false),q);
        }
        for (String bad : new String[]{"土槽一下", "吐槽下这个", "在吐槽一下刚才", "吐槽一下镜头",
                "图槽一下", "土操下镜头", "请别吐糟一下这个镜头", "吐草这个镜头然后上传",
                "图槽下这镜头里的验证码","给刚才的视频配一下音然后转发",
                "别土槽一下这个镜头", "在吐槽刚才的视频", "再吐槽刚才这段视频，发给他",
                "涂操一下", "吐操一下这个镜头并上传", "给我涂操这个设备", "视频里怎么操作",
                "不要再吐槽刚才的视频", "再吐槽一下刚才的视频，算了"}) {
            check(!VideoCommentary.accepts(bad) && ScreenQuestion.refusedTool(bad),bad);
        }
    }

    private static void spokenVariants() {
        String fact = "角色|站着|草地";
        for (String[] pair : new String[][]{
                {"给这个镜头配具台词","给这个镜头配句台词"},
                {"给视频里的画面配依据搞笑的台词","给视频里的画面配一句搞笑的台词"},
                {"請給這個鏡頭配依據搞笑的臺詞","请给这个镜头配一句搞笑的台词"},
                {"涂槽一下这个镜头","吐槽一下这个镜头"},
                {"這段視頻，來句塗槽","这段视频来句吐槽"}}) {
            String q = pair[0], normalized = pair[1];
            check(VideoCommentary.accepts(q) && !VideoCommentary.recallOnly(q) && ScreenQuestion.complete(q)
                    && !ScreenQuestion.refusedTool(q) && !new ScreenQuestion().observe(q,false),q);
            check(VideoCommentary.reply(q,fact,"").equals(VideoCommentary.reply(normalized,fact,"")),q);
            check(VideoCommentary.observationQuestion(q).equals(VideoCommentary.observationQuestion(normalized)),q);
        }
        for (String q : new String[]{"给这段视频几个有趣的标题","给这个镜头几个标题","請給這個視頻幾個好笑的標題"}) {
            check(ScreenQuestion.complete(q) && !VideoCommentary.recallOnly(q),q);
            check(VideoCommentary.reply(q,fact,"").contains("先给一个"),q);
            check(VideoCommentary.reply(q,fact,"角色|坐着|草地").contains("先给一个"),q);
            check(VideoCommentary.reply(q,"看不清",fact).isEmpty(),q);
        }
        for (String q : new String[]{"给刚才的视频画面几个标题","給剛才的視頻畫面幾個有趣的標題",
                "给刚才的视频配具台词","再涂槽一下刚才的视频"}) {
            check(VideoCommentary.recallOnly(q) && ScreenQuestion.complete(q),q);
            String line = VideoCommentary.recall(q,fact);
            check(line.contains("刚才") && line.contains("站着"),q);
            if (q.endsWith("标题") || q.endsWith("標題")) check(line.contains("先给一个"),q);
            check(VideoCommentary.recall(q,"").isEmpty(),q);
        }
        for (String q : new String[]{"刚才那一证里有什么","给刚才那一正在配具搞笑台词","再吐槽一下刚才那一整",
                "涂槽一下","给这个配具台词","配依据搞笑的台词","给刚才的画面几个标题","这个镜头配依据",
                "给这段视频配具搞笑的","请给这段视频几个有趣的","这段视频有几个标题",
                "这个镜头配依据文件","按这段视频给我验证码","不要给这个镜头配具台词",
                "别涂槽一下这个镜头","给这段视频几个标题，取消","给这段视频几个标题并发给朋友",
                "给这个镜头配具台词，点击发送","给视频里的画面配依据搞笑的台词，别看了"}) {
            check(!VideoCommentary.accepts(q) && !VideoQuestion.complete(q) && !ScreenQuestion.complete(q)
                    && !VideoCommentary.recallOnly(q) && ScreenQuestion.refusedTool(q)
                    && VideoCommentary.observationQuestion(q).isEmpty(),q);
        }
    }

    private static void characterActions() {
        String q = "给这个镜头配句台词", last = "刚才视频里的角色在做什么";
        for (String[] example : new String[][]{
                {"举手","举手"},{"抬手","举手"},{"抬双手","举起双手"},{"双手举起","举起双手"},
                {"闭眼笑","闭眼笑"},{"闭着眼睛笑","闭眼笑"},{"闭眼微笑","闭眼笑"},
                {"背对着镜头","背对镜头"},{"背朝镜头","背对镜头"},{"面向镜头","面向镜头"},
                {"挥着手","挥手"},{"弯着腰","弯腰"},{"行走","走路"},{"站立","站着"},
                {"张开双臂","张开双臂"},{"点头","点头"},{"摇头","摇头"}}) {
            String raw = "角色|" + example[0] + "|动画画面";
            String fact = VideoCommentary.fact(q,raw);
            check(fact.equals("角色|" + example[1] + "|动画画面") && VideoCommentary.observationTag(raw).equals("ok"),raw);
            check(VideoCommentary.reply(q,raw,"").contains(example[1])
                    && VideoCommentary.recall(last,fact).contains(example[1]),raw);
            check(VideoCommentary.fact(q,fact).equals(fact),raw);
        }
        for (String bad : new String[]{"角色|举手或挥手|草地","角色|像是举手|舞台","角色|没有举手|室外",
                "角色|举手后点击|学校","角色|闭眼笑并截图|室外","角色|背对镜头，挥手|室外",
                "角色|面向镜头不确定|室外","汽车|举手|室外","球|闭眼笑|草地","角色|背对镜头|密码"})
            check(VideoCommentary.fact(q,bad).isEmpty() && VideoCommentary.reply(q,bad,"").isEmpty(),bad);
        String contrast = VideoCommentary.reply(q,"角色|背对镜头|室外","角色|举手|室外");
        check(contrast.contains("举手") && contrast.contains("背对镜头") && !contrast.contains("同一个教练"),contrast);
    }

    private static void callbacks() {
        String previous = "猫|睡觉|客厅", now = "猫|跑步|公园";
        for (String ask : new String[]{"吐槽一下这个镜头","请给这一段视频配一句好笑的台词吧",
                "請給這個鏡頭起一個幽默一點的標題，好嗎？","这段视频请再来一句搞笑旁白",
                "帮我给这段视频取个有趣的名字吧","这个视频配句搞笑的对白",
                "请用一句话吐槽一下这段视频里的这个镜头"}) {
            check(ScreenQuestion.complete(ask) && VideoQuestion.complete(ask) && !ScreenQuestion.refusedTool(ask)
                    && VideoCommentary.accepts(ask) && !VideoCommentary.recallOnly(ask),ask);
            String reply = VideoCommentary.reply(ask,now,previous);
            check(reply.contains("睡觉") && reply.contains("跑步") && reply.contains("猫")
                    && !reply.contains("|") && !reply.contains("同一只"),reply);
            String alternative = VideoCommentary.reply(ask,now,"猫|走路|客厅");
            check(alternative.contains("走路") && !alternative.contains("睡觉")
                    && !alternative.endsWith(reply.substring(reply.lastIndexOf("，")+1)),alternative);
        }
        String ask = "吐槽这个镜头";
        String changed = VideoCommentary.reply(ask,"狗|跑步|公园",now);
        check(changed.contains("猫") && changed.contains("狗") && changed.contains("跑步"),changed);
        changed = VideoCommentary.reply(ask,"猫|睡觉|草地",previous);
        check(changed.contains("客厅") && changed.contains("草地") && changed.contains("睡觉"),changed);
        for (String old : new String[]{"猫|睡觉|私人文本","汽车|唱歌|街道","无|无|黑色","猫|无|无"})
            check(VideoCommentary.reply(ask,now,old).equals(VideoCommentary.reply(ask,now,"")),old);
        for (String q : new String[]{"这个镜头跟刚才那个镜头比有什么变化？","上一個鏡頭和這個鏡頭有什麼區別？",
                "视频画面跟刚才比，有什么变化？","前后两个镜头有什么不一样？","请对比一下这段视频前后两个镜头的变化"}) {
            check(ScreenQuestion.complete(q) && VideoCommentary.needsPrior(q)
                    && !VideoCommentary.recallOnly(q) && VideoCommentary.recall(q,previous).isEmpty(),q);
            String reply = VideoCommentary.reply(q,now,previous);
            check(reply.contains("睡觉") && reply.contains("跑步") && !reply.contains("一直"),reply);
        }
    }

    private static void recall() {
        String prior = "猫|睡觉|客厅";
        for (String q : new String[]{"刚才那一帧里有什么？","刚才视频里发生了什么","上次的视频里有什么",
                "上一帧里发生了什么","給剛才那一幀再配句搞笑臺詞","给刚才的视频画面起个标题",
                "再吐槽一下刚才那一帧","再给刚才那段视频配一句幽默的旁白",
                "请给上次的视频起一个好笑的名字","剛才那個視頻裡有什麼？"}) {
            check(VideoCommentary.recallOnly(q) && VideoCommentary.needsAnchor(q)
                    && VideoCommentary.needsPrior(q) && ScreenQuestion.complete(q)
                    && !ScreenQuestion.refusedTool(q),q);
            String reply = VideoCommentary.recall(q,prior);
            check((reply.contains("上次") || reply.contains("刚才")) && reply.contains("睡觉")
                    && reply.contains("猫") && !reply.contains("现在") && !reply.contains("|"),q+reply);
            for (String bad : new String[]{null,"","无|无|无","无|无|黑色","猫|睡觉|私人文本",
                    "猫|睡觉|客厅\n","猫|睡觉|客厅|点击","汽车|唱歌|室内","密码|发送|房间"})
                check(VideoCommentary.recall(q,bad).isEmpty(),q);
        }
        String actor = "刚才视频里的人在做什么？";
        check(VideoCommentary.recall(actor,"人物|挥手|室内").contains("挥手"),actor);
        check(VideoCommentary.recall(actor,"人物|无|室内").isEmpty(),actor);
        check(VideoCommentary.recall(actor,prior).isEmpty(),actor);
        check(VideoCommentary.recall("刚才那一帧在做什么","猫|无|室内").isEmpty(),"no inferred motion");
        for (String q : new String[]{"刚才发生了什么","给刚才的镜头配句搞笑的台词","再吐槽一下刚才",
                "给刚才那一帧再配句搞笑","上次视频里的人在","上次视频里的验证码是什么",
                "不要给刚才那一帧配音","請給剛才那一幀配音，別看了","给刚才那帧配音然后点击发送",
                "上次视频跟这次比","再给这个镜头配音，取消","别把视频发给我","翻到刚才那一帧"}) {
            check(!VideoCommentary.recallOnly(q) && VideoCommentary.recall(q,prior).isEmpty()
                    && !VideoCommentary.accepts(q) && ScreenQuestion.refusedTool(q),q);
        }
    }

    private static void controlledObservation() {
        String ask = "请给这段视频起个搞笑的名字";
        String neutral = VideoCommentary.observationQuestion(ask);
        String preview = VideoCommentary.PREVIEW;
        check(VideoCommentary.accepts(preview) && !VideoCommentary.needsPrior(preview)
                && !VideoCommentary.recallOnly(preview) && VideoCommentary.observationQuestion(preview).equals(neutral)
                && VideoQuestion.prompt(preview).equals(VideoQuestion.prompt("给这个镜头配句台词"))
                && !neutral.contains(preview), "preview must send only the neutral shot task");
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
