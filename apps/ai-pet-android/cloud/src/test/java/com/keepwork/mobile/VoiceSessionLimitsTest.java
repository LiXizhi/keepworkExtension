package com.keepwork.mobile;

public final class VoiceSessionLimitsTest {
    private static void check(boolean ok, String why) {
        if (!ok) throw new AssertionError(why);
    }

    public static void main(String[] args) {
        VoiceSessionLimits chat = new VoiceSessionLimits(true, 120, 180, 30);
        check(chat.idleSilenceWarnSecs == 0 && chat.idleSilencePauseSecs == 0 && chat.maxSessionMins == 0,
                "ordinary chat must disable all three core timers");
        chat.captureState(false, false, 0);
        long hour = 3_600_000L;
        for (long now = 0; now <= 3 * hour; now += 5000) {
            check(!chat.sessionExpired(now) && !chat.inactiveExpired(now), "live call ended at " + now);
        }
        chat.captureState(false, true, 3 * hour);
        check(!chat.inactiveExpired(3 * hour + 179999), "mute ended early");
        chat.captureState(false, false, 3 * hour + 179999);
        check(!chat.inactiveExpired(4 * hour), "mute deadline survived unmute");
        chat.captureState(true, false, 4 * hour);
        chat.captureState(true, true, 4 * hour + 90000);
        chat.captureState(false, true, 4 * hour + 170000);
        check(chat.inactiveExpired(4 * hour + 180000), "resume while still muted extended the idle call");

        VoiceSessionLimits initialMute = new VoiceSessionLimits(true, 120, 180, 30);
        initialMute.captureState(false, true, 0);
        check(initialMute.inactiveExpired(180000), "initial mute leaked the connection");

        VoiceSessionLimits work = new VoiceSessionLimits(false, 120, 180, 30);
        check(work.idleSilenceWarnSecs == 120 && work.idleSilencePauseSecs == 180 && work.maxSessionMins == 30,
                "computer conversation lost core limits");
        check(!work.sessionExpired(1799999) && work.sessionExpired(1800000), "computer call cap drifted");
        work.captureState(false, true, 1000);
        check(!work.inactiveExpired(181000), "computer mute is already timed by the core");
        work.captureState(true, true, 200000);
        check(!work.inactiveExpired(379999) && work.inactiveExpired(380000), "pause timeout changed");
        work.captureState(false, false, 380000);
        check(!work.inactiveExpired(500000), "pause deadline survived resume");
        System.out.println("PASS continuous chat, mute/pause timeout and computer call limits");
    }
}
