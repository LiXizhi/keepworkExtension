package com.keepwork.mobile;

public final class VoicePlaybackFocusTest {
    private static void check(boolean ok) { if (!ok) throw new AssertionError("output focus"); }

    private static final Object REPLY = new Object(), PLAYER = new Object();

    private static VoicePlaybackFocus realtime() {
        VoicePlaybackFocus f = new VoicePlaybackFocus();
        f.realtime(REPLY, 4, 8, 9);
        f.granted(REPLY, PLAYER, 1);
        f.packet(10);
        f.packet(100);
        return f;
    }

    private static VoicePlaybackFocus sampled() {
        VoicePlaybackFocus f = realtime();
        check(f.completed(REPLY, 8, 9));
        check(f.probeDelay(2100) == 7000);
        f.probe(9100, 200000);
        f.probe(9600, 212000);
        return f;
    }

    private static void longReply() {
        VoicePlaybackFocus f = sampled();
        check(f.draining(REPLY, PLAYER, 1, 4, 8));
        check(!f.draining(new Object(), PLAYER, 1, 4, 8));
        check(!f.draining(REPLY, new Object(), 1, 4, 8));
        check(!f.draining(REPLY, PLAYER, 2, 4, 8));
        check(!f.draining(REPLY, PLAYER, 1, 5, 8));
        check(!f.draining(REPLY, PLAYER, 1, 4, 9));
        for (int i=0; i<6; i++) check(f.recheck(10100+i*500, 224000+i*12000) == 500);
        check(f.recheck(13100, 296000) == 0); // hard bound from the last packet
        check(f.owns(REPLY, PLAYER, 1)); // progress never releases focus itself
        check(sampled().recheck(10100, 212000) == 0); // stalled
        check(sampled().recheck(10100, 212001) == 0); // barely moving
        check(sampled().recheck(10100, 2000) == 0); // reset
        check(sampled().recheck(10100, -1) == 0); // unavailable
        check(sampled().recheck(10100, 260000) == 0); // impossible jump
        check(sampled().recheck(11900, 267200) == 0); // stale sample
        f = sampled();
        f.failed(new Object()); // late failure from a different reply
        check(f.recheck(10100, 224000) == 500);
        check(f.end(REPLY));
        check(!f.draining(REPLY, PLAYER, 1, 4, 8));
        check(f.recheck(10600, 236000) == 0); // late timer after normal release
        f = sampled();
        check(f.recheck(10100, 224000) == 500);
        check(f.recheck(10600, 224000) == 0); // stalls during a recheck
        f = sampled();
        check(f.recheck(10180, 225920) == 500);
        for (int i=1; i<=4; i++) check(f.recheck(10180+i*500, 225920+i*12000) == 500);
        check(f.recheck(12680, 285920) == 420);
    }

    private static void noExtension() {
        VoicePlaybackFocus f = realtime();
        check(!f.completed(REPLY, 7, 9));
        check(!f.completed(REPLY, 8, 10));
        check(!f.completed(new Object(), 8, 9));
        check(!f.draining(REPLY, PLAYER, 1, 4, 8));
        check(f.recheck(10100, 224000) == 0);
        check(f.completed(REPLY, 8, 9));
        f.probe(9600, 212000);
        check(f.recheck(10100, 224000) == 0); // no continuous evidence
        f = realtime();
        check(f.completed(REPLY, 8, 9));
        f.probe(9100, 212000);
        f.probe(9600, 212000);
        check(f.recheck(10100, 224000) == 0); // stalled before deadline
        f = realtime();
        check(f.completed(REPLY, 8, 9));
        f.probe(9100, 200000);
        f.probe(9600, -1); // authorization, released track or head unavailable
        check(f.recheck(10100, 224000) == 0);
        f = new VoicePlaybackFocus();
        f.realtime(REPLY, 4, 8, -1);
        f.granted(REPLY, PLAYER, 1);
        f.packet(100);
        check(!f.completed(REPLY, 8, -1)); // no matching metadata
        f = sampled();
        f.packet(9850);
        check(!f.draining(REPLY, PLAYER, 1, 4, 8));
        f = sampled();
        f.failed(REPLY);
        check(!f.draining(REPLY, PLAYER, 1, 4, 8));
        f = sampled();
        f.granted(REPLY, PLAYER, 2);
        check(!f.draining(REPLY, PLAYER, 2, 4, 8));
        f = sampled();
        f.clear();
        f.granted(REPLY, PLAYER, 3);
        f.packet(100);
        check(!f.completed(REPLY, 8, 9)); // direct speech has no realtime start
    }

    public static void main(String[] args) {
        longReply();
        noExtension();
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
        System.out.println("PASS output focus ownership, realtime completion, continuous head progress and bounded rechecks");
    }
}
