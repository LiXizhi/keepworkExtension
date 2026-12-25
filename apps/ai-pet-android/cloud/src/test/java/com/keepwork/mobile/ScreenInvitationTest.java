package com.keepwork.mobile;

import java.util.ArrayList;
import java.util.List;

/** Test the recognizer before consent, independently of a running projection. */
public final class ScreenInvitationTest {
    public static void main(String[] args) {
        String[] requests = {
                "大肥鱼，看看我手机屏幕",
                "请开始看手机屏幕", "开始看看我手机屏幕",
                "小龍女，請打開看屏功能。", "請幫我看看手機螢幕", "請開啟看屏功能",
                "小龙女，请打开看平功能", "请帮我开启一下看评功能吧",
                "豆包，帮我看屏吧", "你能看一下我手机的屏幕吗？", "帮我看一眼这个屏幕",
                "可不可以看看我这边的手机屏幕", "帮我把看屏打开", "请把屏幕共享打开一下",
                "直接开始看屏幕", "我想开启看屏", "可以共享一下我的手机屏幕吗",
                "开启一下看屏功能", "请帮我瞧瞧手机屏幕", "请看手机平幕上的内容",
                "帮我看看手机屏幕，识别一下图里的数字", "你能不能看一下我现在的手机屏幕？"
        };
        String[] others = {
                "不可以看我的屏幕", "不让你看屏幕", "看手机屏幕，先不看了",
                "我没有叫你看屏幕", "我沒讓你看屏幕", "我没说让你看屏幕",
                "別打開看屏功能", "請打開看屏功能，算了", "請打開看屏功能看看密碼",
                "請打開看屏功能，我輸入驗證碼", "請你看看電腦螢幕", "看平", "打开看平",
                "請開啟看平功能介紹", "不用打開看評功能", "打开看评论功能",
                "你看屏幕的时间太长了", "看屏幕伤眼睛吗", "我在看手机屏幕", "我想看一下手机屏幕",
                "帮我把手机屏幕打开", "帮我把看屏关闭", "帮我看看屏蔽名单",
                "请看平木", "帮我看看电脑屏幕", "打开屏幕共享，算了", "看屏幕上的知识，别看了",
                "帮我看一眼手机屏幕上的验证 码", "请你识别手机屏幕上的密码"
        };
        List<String> failures = new ArrayList<>();
        for (String line : requests) {
            ScreenInvitation invite = new ScreenInvitation();
            invite.userSpeech("call", line, false);
            if (invite.pending("call")) failures.add("draft " + line);
            invite.userSpeech("call", line, true);
            if (!invite.pending("call") || invite.pending("other")) failures.add("missed " + line);
        }
        for (String line : others) {
            if (ScreenInvitation.requested(line)) failures.add("unexpected " + line);
        }
        for (String line : new String[]{"不可以", "先不看了", "取消", "请别看", "不用了", "關閉", "請別看", "驗證碼"}) {
            ScreenInvitation invite = new ScreenInvitation();
            invite.userSpeech("call", "帮我看看手机屏幕", true);
            invite.userSpeech("call", line, false);
            if (invite.pending("call")) failures.add("still pending " + line);
        }
        if (!failures.isEmpty()) throw new AssertionError(failures);
        System.out.println("PASS spoken screen invitations, final-only ownership and early refusals");
    }
}
