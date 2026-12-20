package com.keepwork.mobile;

/** Exercise the actual app's admission policy, including mismatched voice/route state. */
public final class ScreenRouteTest {
    public static void main(String[] args) throws Exception {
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
        for (boolean personal : new boolean[]{true, false}) {
            if (personal && !BuildConfig.PERSONAL_VOICE) continue;
            String voice = personal ? PersonalVoice.SPEAKER : DragonVoice.MENGYA;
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
