package com.keepwork.mobile;

import java.nio.ByteBuffer;

public final class VideoContextTest {
    private static void check(boolean ok) {
        if (!ok) throw new AssertionError("video observation escaped its owner or lifetime");
    }

    private static VideoContext.Frame sample(int width, int height, long now, byte[] pixels) {
        VideoContext.Frame frame = new VideoContext.Frame();
        ByteBuffer source = ByteBuffer.allocateDirect(pixels.length + 3);
        source.position(3);
        source.put(pixels);
        source.position(3);
        frame.capture(source, width, height, now);
        check(source.position() == 3 && source.remaining() == pixels.length);
        return frame;
    }

    private static void followUpEvidence() {
        Object owner = new Object();
        VideoContext memory = new VideoContext();
        byte[] rgba = new byte[4 * 7 * 9];
        String story = "这段视频讲了什么故事", previous = "刚才那一帧里有什么";
        for (String weak : new String[]{"人物|无|室外|无","两人|无|室内","两个角色|无|动画画面",
                "角色|无|游戏画面","多个玩偶|无|房间"}) {
            memory.remember(owner,3,7,110,story,weak);
            memory.rememberFrame(owner,3,7,111,sample(7,9,100,rgba));
            String fact = memory.previous(owner,3,7,112);
            check(!fact.isEmpty());
            for (String q : new String[]{story,"这段视频的笑点在哪儿","吐槽一下这段视频","给这个镜头配句台词"}) {
                check(!VideoContext.answers(q,weak) && !VideoContext.answers(q,fact));
                VideoContext.Frame frame = memory.begin(owner,3,7,120,q);
                frame.capture(ByteBuffer.wrap(rgba),7,9,122);
                check(!frame.skipEncoding());
                frame.clear();
            }
            check(!memory.recall(owner,3,7,123,previous).isEmpty());
            check(memory.recall(owner,3,7,124,"刚才视频里的人在做什么").isEmpty());
            check(memory.remaining(124) == VideoContext.LIFETIME - 24);
            check(!VideoContext.answers(previous,fact) && VideoContext.answers("视频里有什么",fact));
            check(memory.recall(owner,3,7,90100,previous).isEmpty());
        }
        for (String fact : new String[]{"角色|无|室外|蓝色背包","人物|无|厨房","两人|面对面|无",
                "人物|站着|室外","走廊|无|室内","猫|无|室外"}) {
            check(VideoContext.answers(story,fact));
            memory.remember(owner,3,7,220,story,fact);
            memory.rememberFrame(owner,3,7,221,sample(7,9,210,rgba));
            VideoContext.Frame frame = memory.begin(owner,3,7,230,story);
            frame.capture(ByteBuffer.wrap(rgba),7,9,235);
            check(frame.skipEncoding() && !frame.skipEncoding());
            frame.clear();
        }
    }

    private static void earlyMatch() {
        VideoContext m = new VideoContext();
        Object screen = new Object();
        byte[] pixels = new byte[4 * 7 * 9];
        pixels[1] = 64;
        String q = "吐槽一下这个视频", fact = "猫|睡觉|客厅";
        m.remember(screen,3,7,120,q,fact);
        m.rememberFrame(screen,3,7,120,sample(7,9,100,pixels));
        String[] questions = {q, "视频里有什么", "视频里他们手上拿着什么", "刚才那一帧里有什么"};
        for (int i=0; i<questions.length; i++) {
            VideoContext.Frame frame = m.begin(screen,3,7,121,questions[i]);
            frame.capture(ByteBuffer.wrap(pixels),7,9,125);
            check(frame.skipEncoding() == (i<2));
            check(!frame.skipEncoding());
            frame.clear();
        }
        // Identical RGBA bytes with different dimensions or one changed pixel require encoding.
        VideoContext.Frame shape = m.begin(screen,3,7,130,q);
        shape.capture(ByteBuffer.wrap(pixels),9,7,140);
        check(!shape.skipEncoding());
        VideoContext.Frame changed = m.begin(screen,3,7,150,q);
        pixels[pixels.length-1]=1;
        changed.capture(ByteBuffer.wrap(pixels),7,9,160);
        check(!changed.skipEncoding());
        pixels[pixels.length-1]=0;
        VideoContext.Frame revoked = m.begin(screen,3,7,170,q);
        VideoContext.Frame pending = m.begin(screen,3,7,170,q);
        pending.capture(ByteBuffer.wrap(pixels),7,9,180);
        check(pending.skipEncoding());
        m.clear();
        revoked.capture(ByteBuffer.wrap(pixels),7,9,190);
        check(!revoked.skipEncoding());
        check(m.identical(screen,3,7,200,pending).isEmpty());
    }

    private static void identical() {
        Object owner = new Object();
        VideoContext memory = new VideoContext();
        String q = "吐槽一下这个视频", fact = "猫|睡觉|客厅";
        byte[] rgba = new byte[4 * 7 * 9];
        rgba[0] = 111;
        VideoContext.Frame first = sample(7,9,100,rgba);
        memory.remember(owner,3,7,4100,q,fact);
        memory.rememberFrame(owner,3,7,4101,first);
        check(memory.remaining(4102) == VideoContext.LIFETIME - 4002);
        String recall = "刚才那一帧里有什么？";
        check(ScreenQuestion.complete(recall) && !ScreenQuestion.refusedTool(recall));
        ScreenQuestion intent = new ScreenQuestion();
        check(!intent.observe("刚才那一帧",false) && !intent.observe(recall,false));
        check(intent.observe(recall,true) && intent.canReadAloud(recall,true));
        check(memory.recall(owner,3,7,4200,recall).contains("猫"));
        check(!memory.recall(owner,3,7,4300,"给刚才那一帧再配句搞笑台词").isEmpty());
        check(memory.recall(owner,3,7,4350,"这段视频和刚才比有什么变化").isEmpty());
        check(memory.recall(owner,3,7,4400,"不要看刚才那一帧里有什么").isEmpty());
        check(memory.remaining(4500) == VideoContext.LIFETIME - 4400);
        check(first.ready());
        check(fact.equals(memory.identical(owner,3,7,5001,sample(7,9,5000,rgba))));
        check(!VideoCommentary.reply("给这个视频取个名字",fact,fact).isEmpty());
        check(fact.equals(memory.identical(owner,3,7,90099,sample(7,9,90098,rgba))));
        check(memory.identical(owner,3,7,90100,sample(7,9,90099,rgba)).isEmpty());
        check(!first.ready() && memory.remaining(90100) == 0);
        check(memory.recall(owner,3,7,90101,recall).isEmpty());
        for (int i=0; i<4; i++) {
            memory.remember(owner,3,7,200,q,fact);
            check(memory.recall(i==0 ? new Object() : owner, i==1 ? 2 : 3,
                    i==2 ? 9 : 7,i==3 ? 199 : 201,recall).isEmpty());
            check(memory.recall(owner,3,7,202,recall).isEmpty());
        }

        for (int i=0; i<10; i++) {
            VideoContext.Frame old = sample(7,9,100,rgba);
            memory.remember(owner,3,7,200,q,fact);
            memory.rememberFrame(owner,3,7,201,old);
            byte[] next = rgba.clone();
            // Even a one-bit difference in a margin or alpha must miss.
            if (i == 4) next[0] ^= 1;
            if (i == 5) next[next.length-1] ^= 1;
            if (i == 6) next[next.length/2] ^= 1;
            VideoContext.Frame frame = sample(i==7 ? 9 : 7, i==7 ? 7 : 9, i==8 ? 400 : 300, next);
            if (i == 9) frame.clear();
            check(memory.identical(i==0 ? new Object() : owner, i==1 ? 4 : 3,
                    i==2 ? 8 : 7, i==3 ? 99 : 301,frame).isEmpty());
            check(!old.ready());
            check(memory.identical(owner,3,7,302,sample(7,9,301,rgba)).isEmpty());
        }
        VideoContext.Frame abandoned = sample(7,9,100,new byte[rgba.length-1]);
        check(!abandoned.ready());
        abandoned.clear();
        abandoned.capture(ByteBuffer.wrap(rgba),7,9,200);
        check(!abandoned.ready());
        for (String invalid : new String[]{"","看不清","字幕|名字|无","猫|睡觉|客厅。额外内容"}) {
            VideoContext.Frame sample = sample(7,9,100,rgba);
            memory.remember(owner,3,7,200,q,invalid);
            memory.rememberFrame(owner,3,7,201,sample);
            check(!sample.ready());
        }
        // Only a complete, closed observation from a neutral overview may
        // answer another question about the exact same visible frame.
        VideoContext.Frame overview = sample(7,9,100,rgba);
        memory.remember(owner,3,7,200,"视频里有什么",fact);
        memory.rememberFrame(owner,3,7,201,overview);
        check(overview.ready());
        check(VideoContext.answers("视频里有什么",fact));
        check(VideoContext.answers("吐槽一下这段视频",fact));
        check(VideoContext.answers("视频有什么变化",fact));
        check(!VideoContext.answers("视频里的人在做什么",fact));
        check(!VideoContext.answers("视频的字幕写了什么",fact));
        check(!VideoContext.answers("刚才那一帧里有什么",fact));
        check(!VideoContext.answers("视频里有什么","猫在睡觉"));
        check(!VideoContext.answers("给这段视频起个标题",""));
        String hats = "两个角色|坐着|公园|头上红色帽子";
        check(VideoContext.answers("这段视频里他们头上有什么",hats));
        check(!VideoContext.answers("视频里他们手里拿着什么",hats));
        check(fact.equals(memory.identical(owner,3,7,202,sample(7,9,201,rgba))));
        check(memory.remaining(202) == VideoContext.LIFETIME - 102);
        for (String free : new String[]{"猫在睡觉", "上方有人物，下方有动物", "猫|睡觉|客厅|文字"}) {
            VideoContext.Frame other = sample(7,9,100,rgba);
            memory.remember(owner,3,7,200,"视频里有什么",free);
            memory.rememberFrame(owner,3,7,201,other);
            check(!other.ready());
        }
        VideoContext.Frame ordinary = sample(7,9,100,rgba);
        memory.remember(owner,3,7,200,"请看视频里人物的衣服是什么颜色？","黑色");
        memory.rememberFrame(owner,3,7,201,ordinary);
        check(!ordinary.ready() && !memory.previous(owner,3,7,202).isEmpty());
        memory.remember(owner,3,7,6000,"视频里有什么","猫在睡觉");
        memory.limitTo(0);
        check(memory.recall(owner,3,7,89999,recall).contains("猫"));
        check(memory.recall(owner,3,7,90000,recall).isEmpty());
        VideoContext.Frame revoked = sample(7,9,300,rgba);
        memory.remember(owner,3,7,400,q,fact);
        memory.rememberFrame(owner,3,7,401,revoked);
        memory.clear();
        check(!revoked.ready());
    }

    private static void alternateLines() {
        VideoContext memory = new VideoContext();
        Object owner = new Object();
        String q = "给刚才的视频换句台词", recall = "刚才视频里有什么";
        String shot = "角色|抱着|客厅|蓝色鲸鱼玩偶";
        memory.remember(owner,1,7,100,"给这个镜头配句台词",shot);
        String first = memory.recall(owner,1,7,101,q);
        check(first.contains("蓝色鲸鱼玩偶"));
        // Looking up the candidate is side effect free. Advance only on publication.
        check(first.equals(memory.recall(owner,1,7,103,q)));
        memory.publishedRecall(q);
        String second = memory.recall(owner,1,7,104,q);
        check(!second.equals(first) && second.contains("蓝色鲸鱼玩偶"));
        check(memory.recall(owner,1,7,105,recall).contains("抱着"));
        memory.publishedRecall(recall);
        check(memory.recall(owner,1,7,106,q).equals(second));
        check(memory.remaining(106)==VideoContext.LIFETIME-6);
        check(memory.recall(owner,1,7,100+VideoContext.LIFETIME,q).isEmpty());
        memory.remember(owner,1,8,100000,"给这个镜头配句台词",shot);
        check(memory.recall(owner,1,8,100001,q).equals(first));
        check(memory.recall(owner,1,9,100002,q).isEmpty());
    }

    private static void sharedLines() {
        Object owner = new Object();
        String q = "给这个镜头配句台词", old = "给刚才的视频换句台词", scene = "视频里有什么";
        for (String shot : new String[]{"角色|抱着|客厅|蓝色鲸鱼玩偶", "两个角色|面向镜头|室外|前景雪球",
                "玩偶|挂着|树枝", "玩偶|被托着|室外", "玩偶|被拿着|室外", "角色|合掌|厨房|前景米饭","蓝绿色玩偶|贴着|树干",
                "人物|靠着|墙壁", "猫|趴着|树枝","两人|拿着|室内|黑色平板电脑","角色|吃着|室内|面条"}) {
            VideoContext m = new VideoContext();
            String a = VideoCommentary.reply(q,shot,"");
            String b = VideoCommentary.reply(q,shot,shot);
            check(!a.equals(b));
            String first = m.previous(owner,3,7,100);
            int fresh = m.nextStyles(q,shot);
            check(VideoCommentary.reply(q,shot,first,fresh).equals(a));
            m.remember(owner,3,7,100,q,shot);
            m.publishedCurrent(fresh);
            int next = m.nextStyles(q,shot);
            check(next == m.nextStyles(q,shot) && VideoCommentary.reply(q,shot,shot,next).equals(b));
            check(m.recall(owner,3,7,105,old).endsWith(b));
            m.publishedCurrent(next);
            String c = VideoCommentary.reply(q,shot,shot,m.nextStyles(q,shot));
            check(m.recall(owner,3,7,106,old).endsWith(c));
            check(a.indexOf('“') > 0 && b.startsWith(a.substring(0,a.indexOf('“')))
                    && c.startsWith(a.substring(0,a.indexOf('“'))));
            check(!a.equals(c) && !b.equals(c));
            check(!c.contains("偷拍") && !c.contains("掉下来"));
            // A newly captured identical fact consumes no line for a factual request.
            int unchanged = m.nextStyles(scene,shot);
            m.remember(owner,3,7,110,scene,shot);
            m.publishedCurrent(unchanged);
            check(m.recall(owner,3,7,115,old).endsWith(c));
            m.publishedRecall(old);
            m.publishedCurrent(m.nextStyles("给这段视频起个标题",shot));
            m.publishedCurrent(m.nextStyles("吐槽一下这个镜头",shot));
            check(VideoCommentary.reply(q,shot,shot,m.nextStyles(q,shot)).equals(a));
            m.publishedCurrent(m.nextStyles(q,shot));
            check(m.recall(owner,3,7,110 + VideoContext.LIFETIME - 1,old).endsWith(b));
            check(m.recall(owner,3,7,110 + VideoContext.LIFETIME,old).isEmpty());
            check(m.nextStyles(q,shot) == 0);
            m.remember(owner,4,7,100000,q,shot);
            check(m.recall(owner,4,7,100001,old).endsWith(b));
            check(m.nextStyles(q,"猫|躺着|室内") == 0);
            m.clear();
            m.publishedCurrent(next);
            check(m.nextStyles(q,shot) == 0);
        }
    }

    private static void mixedDubQueries() {
        VideoContext m = new VideoContext();
        Object owner = new Object();
        String q = "给这个镜头配句台词", ask = "给刚才的视频换句台词";
        for (String shot : new String[]{"玩偶|挂着|树枝","猫|睡觉|客厅"}) {
            m.remember(owner,1,3,10,q,shot);
            String a = VideoCommentary.reply(q,shot,"");
            String b = m.recall(owner,1,3,12,ask);
            check(!b.endsWith(a));
            m.publishedRecall(ask);
            int third = m.nextStyles(q,shot);
            String c = VideoCommentary.reply(q,shot,shot,third);
            check(!b.endsWith(c) && m.recall(owner,1,3,15,ask).endsWith(c));
            check(shot.startsWith("猫") == c.equals(a));
            m.publishedCurrent(third);
            String next = m.recall(owner,1,3,16,ask);
            check(shot.startsWith("猫") ? next.equals(b) : next.endsWith(a));
            check(m.recall(owner,1,4,17,ask).isEmpty());
        }
    }

    private static void supportMemory() {
        String q="给这个镜头配句台词", old="给刚才的视频换句台词";
        VideoContext m = new VideoContext();
        Object owner = new Object();
        m.remember(owner,3,7,100,q,"玩偶|挂在树枝上|室外|无");
        check(m.previous(owner,3,7,101).equals("玩偶|挂着|树枝"));
        check(m.recall(owner,3,7,102,old).contains("挂在树枝上"));
        m.remember(owner,3,7,103,q,"玩偶|被抱着|室外|无");
        check(m.previous(owner,3,7,104).isEmpty() && m.recall(owner,3,7,105,old).isEmpty());
        for (int i=0;i<3;i++) {
            m.remember(owner,3,7,110,q,"玩偶|靠着|栏杆|无");
            check(m.recall(i==0 ? new Object() : owner,3,i==1 ? 8 : 7,
                    i==2 ? 110+VideoContext.LIFETIME : 111,old).isEmpty());
            check(m.previous(owner,3,7,112).isEmpty());
        }
    }

    public static void main(String[] args) {
        supportMemory();
        mixedDubQueries();
        sharedLines();
        alternateLines();
        earlyMatch();
        followUpEvidence();
        identical();
        Object projection = new Object();
        String q = "吐槽一下这个视频", fact = "猫|睡觉|客厅";
        VideoContext memory = new VideoContext();
        check(memory.previous(projection,3,7,100).isEmpty());
        memory.remember(projection,3,7,100,q,fact);
        check(fact.equals(memory.previous(projection,3,7,101)));
        check(memory.previous(projection,3,7,100 + VideoContext.LIFETIME).isEmpty());
        for (int i=0; i<4; i++) {
            memory.remember(projection,3,7,100,q,fact);
            check(memory.previous(i==0 ? new Object() : projection, i==1 ? 4 : 3,
                    i==2 ? 8 : 7, i==3 ? 99 : 101).isEmpty());
            check(memory.previous(projection,3,7,102).isEmpty());
        }
        memory.remember(projection,3,7,100,q,fact);
        memory.remember(projection,3,7,150,q,"字幕|私密文本|无");
        check(memory.previous(projection,3,7,151).isEmpty());
        memory.remember(projection,3,7,155,q,fact);
        memory.clear();
        check(memory.previous(projection,3,7,160).isEmpty());
        check(VideoCommentary.reply("视频有什么变化","猫|跳跃|客厅",fact).contains("睡觉"));
        check(VideoCommentary.reply("视频有什么变化","猫|跳跃|客厅","").isEmpty());
    }
}
