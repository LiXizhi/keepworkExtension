package com.keepwork.mobile;

/** Exercise the actual app's admission policy, including mismatched voice/route state. */
public final class ScreenRouteTest {
    public static void main(String[] args) throws Exception {
        for (String request : new String[]{"小龙女，帮我看看我的手机屏幕", "你能看到我的屏幕吗？",
                "请看屏幕上的数字", "打开看屏功能", "看一下我手机上的画面", "能不能看下我的屏幕"}) {
            if (!ScreenInvitation.requested(request)) throw new AssertionError(request);
        }
        for (String other : new String[]{"今天看电影吗", "不要看我的屏幕", "我的屏幕亮度太低了",
                "帮我看电脑屏幕", "别看手机屏幕", "停止共享屏幕", "请看屏幕上的验证码"}) {
            if (ScreenInvitation.requested(other)) throw new AssertionError(other);
        }
        if (!ScreenInvitation.matchesCall("", "", "", false)
                || !ScreenInvitation.matchesCall("a", "a", "a", true)
                || ScreenInvitation.matchesCall("a", "b", "b", true)
                || ScreenInvitation.matchesCall("a", "a", "b", true)
                || ScreenInvitation.matchesCall("a", "a", "a", false)
                || ScreenInvitation.matchesCall("a", "", "", false)
                || ScreenInvitation.matchesCall("", "a", "a", true)
                || ScreenInvitation.matchesCall(null, "", "", false))
            throw new AssertionError("screen grant crossed calls");
        System.out.println("PASS invitation and projection ownership before and during voice chat.");
        java.net.InetAddress[] dial = PersonalVoice.voiceAddresses(PersonalVoice.DEFAULT_HOST);
        if (dial.length != 2 || !PersonalVoice.DEFAULT_HOST.equals(dial[0].getHostAddress())
                || !"127.0.0.1".equals(dial[1].getHostAddress())) throw new AssertionError("Bad paired address");
        for (String host : new String[]{"127.0.0.1", "10.0.2.2"}) {
            if (PersonalVoice.voiceAddresses(host).length != 1) throw new AssertionError(host);
        }
        try {
            PersonalVoice.voiceAddresses("example.org");
            throw new AssertionError("Unexpected voice address");
        } catch (java.io.IOException expected) { /* Rejected before DNS. */ }
        System.out.println("PASS paired Mac address, USB loopback, isolated test hosts and disallowed host.");
        DoubaoRealtimeClient.Ticket trusted = new DoubaoRealtimeClient.Ticket(
                "", "wss://speechrtc.keepwork.com/voice/v1/realtime?test", "", "");
        DoubaoRealtimeClient.Ticket other = new DoubaoRealtimeClient.Ticket(
                "", "wss://example.org/voice/v1/realtime", "", "");
        if (!CompanionTextClient.supported()) throw new AssertionError("No trusted image origin");
        int n = 0;
        java.util.List<DragonVoice.Profile> profiles = new java.util.ArrayList<>();
        profiles.add(null);
        profiles.add(new DragonVoice.Profile(DragonVoice.MENGYA, false));
        if (BuildConfig.PERSONAL_VOICE) {
            profiles.add(new DragonVoice.Profile(PersonalVoice.SPEAKER, true));
            profiles.add(DragonVoiceTest.fish());
        }
        for (DragonVoice.Profile voice : profiles) {
            boolean personal = voice != null && voice.personal();
            for (boolean paired : new boolean[]{true, false}) {
                for (DoubaoRealtimeClient.Ticket ticket : new DoubaoRealtimeClient.Ticket[]{null, trusted, other}) {
                    boolean ok = VoiceSessionService.screenRouteAllowed(voice, paired, ticket);
                    boolean expected = paired == personal && ticket == (personal ? null : trusted);
                    if (ok != expected) throw new AssertionError("Unexpected voice route case " + n);
                    ++n;
                }
            }
        }
        System.out.println("PASS " + n + " combinations of speaker, active personal route and gateway ticket.");
    }
}
