package com.keepwork.mobile;

public final class VoicePlaybackFocusTest {
    private static void check(boolean ok) { if (!ok) throw new AssertionError("output focus"); }

    public static void main(String[] args) {
        check(VoicePlaybackFocus.eligible(31, true, true, false));
        check(VoicePlaybackFocus.eligible(35, true, false, true));
        check(!VoicePlaybackFocus.eligible(30, true, true, true));
        check(!VoicePlaybackFocus.eligible(34, false, true, true));
        check(!VoicePlaybackFocus.eligible(34, true, false, false));
        VoicePlaybackFocus focus = new VoicePlaybackFocus();
        Object first = new Object(), next = new Object(), device = new Object();
        check(!focus.owns(first,device,1));
        focus.granted(first,device,1);
        check(focus.owns(first,device,1));
        check(!focus.owns(first,new Object(),1));
        check(!focus.owns(first,device,2));
        focus.granted(next,device,2);
        check(!focus.end(first) && focus.owns(next,device,2));
        check(focus.end(next) && !focus.owns(next,device,2));
        check(!focus.end(next));
        focus.granted(next,device,3);
        focus.clear();
        check(!focus.owns(next,device,3));
        System.out.println("PASS output focus follows one stream, owner and accepted request");
    }
}
