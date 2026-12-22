package com.keepwork.mobile;

public final class VoiceSessionLimitsTest {
    private static void check(boolean ok, String why) {
        if (!ok) throw new AssertionError(why);
    }

    public static void main(String[] args) {
        VoiceSessionLimits chat = new VoiceSessionLimits(180);
        check(chat.idleSilenceWarnSecs == 0 && chat.idleSilencePauseSecs == 0 && chat.maxSessionMins == 0,
                "desktop consent must not re-enable any of the three core timers");
        chat.captureState(false, false, 0);
        long hour = 3_600_000L;
        for (long now = 0; now <= 3 * hour; now += 5000) {
            check(!chat.inactiveExpired(now), "live call ended at " + now);
            if (now > 0 && now % 600_000 == 0) {
                check(chat.allowRenewal(now, true, true), "idle renewal blocked at " + now);
                check(!chat.allowRenewal(now + 1, true, true), "duplicate segment was admitted");
            }
        }
        chat.captureState(false, true, 3 * hour);
        check(!chat.inactiveExpired(3 * hour + 179999), "mute ended early");
        chat.captureState(false, false, 3 * hour + 179999);
        check(!chat.inactiveExpired(4 * hour), "mute deadline survived unmute");
        chat.captureState(true, false, 4 * hour);
        chat.captureState(true, true, 4 * hour + 90000);
        chat.captureState(false, true, 4 * hour + 170000);
        check(chat.inactiveExpired(4 * hour + 180000), "resume while still muted extended the idle call");

        VoiceSessionLimits initialMute = new VoiceSessionLimits(180);
        initialMute.captureState(false, true, 0);
        check(initialMute.inactiveExpired(180000), "initial mute leaked the connection");

        check(!initialMute.allowRenewal(1000, true, true), "renewed a muted call");
        VoiceSessionLimits quiet = new VoiceSessionLimits(180);
        for (long start = 0; start < hour; start += 570000) {
            quiet.interaction(start);
            long end = start + 570000;
            check(!quiet.quietSegmentDue(end - 1, start, end - 20), "rotated early");
            check(!quiet.quietSegmentDue(end, end - 100, end - 20), "cut off a new utterance");
            check(!quiet.quietSegmentDue(end, start, end - 5000), "rotated a stalled connection");
            check(quiet.quietSegmentDue(end, start, end - 20), "missed quiet renewal");
            check(quiet.allowRenewal(end, true, true), "blocked scheduled renewal");
            check(!quiet.quietSegmentDue(end + 1, start, end), "scheduled twice");
        }
        quiet.interaction(2 * hour);
        check(!quiet.quietSegmentDue(2 * hour + 500000, 0, 2 * hour + 500000), "ignored a reply");
        quiet.captureState(false, true, 2 * hour + 560000);
        check(!quiet.quietSegmentDue(2 * hour + 570000, 0, 2 * hour + 570000), "scheduled while muted");
        VoiceSessionLimits work = new VoiceSessionLimits(180);
        work.captureState(true, true, 200000);
        check(!work.allowRenewal(200001, true, true), "renewed a paused call");
        check(!work.inactiveExpired(379999) && work.inactiveExpired(380000), "pause timeout changed");
        work.captureState(false, false, 380000);
        check(!work.inactiveExpired(500000), "pause deadline survived resume");
        check(!work.allowRenewal(500000, false, true), "renewed a starting call");
        check(!work.allowRenewal(500000, true, false), "renewed a stopped microphone");
        check(work.allowRenewal(500000, true, true), "failed attempts consumed renewal");
        check(!work.allowRenewal(799999, true, true), "renewal storm");
        check(work.allowRenewal(800000, true, true), "never rearmed renewal");
        for (Object code : new Object[]{45000003, 45000003L, "45000003"}) {
            check(VoiceSessionLimits.silenceExpiry("error", code), "missed silence code");
            check(!VoiceSessionLimits.silenceExpiry("response.output_text.done", code), "renewed on content");
        }
        for (Object code : new Object[]{null, "", "45000003x", 45000003.5, 55000001, 401, 429, "timeout"})
            check(!VoiceSessionLimits.silenceExpiry("error", code), "renewed an unrelated error");
        System.out.println("PASS continuous companion calls, explicit mute/pause expiry and bounded silence renewal");
    }
}
