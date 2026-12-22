package com.keepwork.mobile;

public final class VideoContextTest {
    private static void check(boolean ok) {
        if (!ok) throw new AssertionError("video observation escaped its owner or lifetime");
    }

    public static void main(String[] args) {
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
