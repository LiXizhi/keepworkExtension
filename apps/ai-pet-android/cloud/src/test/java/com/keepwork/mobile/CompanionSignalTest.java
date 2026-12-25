package com.keepwork.mobile;

import static com.keepwork.mobile.CompanionSignal.*;

public final class CompanionSignalTest {
    private static void expect(CompanionSignal expected, CompanionSignal actual) {
        if (actual != expected) throw new AssertionError(expected + " != " + actual);
    }

    public static void main(String[] args) {
        expect(IDLE, idle(false, false, false));
        expect(ALERT, idle(false, false, true));
        expect(PAUSE, idle(true, false, true));
        expect(THINK, idle(true, true, true));
        expect(LISTEN, voice("listening", false, false, false, false));
        expect(THINK, voice("thinking", false, false, false, false));
        expect(SPEAK, voice("speaking", false, false, false, false));
        expect(ASK, voice("listening", false, false, false, true));
        expect(ASK, voice("speaking", false, false, false, true));
        expect(CONNECTING, voice("idle", true, false, false, false));
        expect(CONNECTING, voice("unknown", false, false, false, false));
        expect(CONNECTING, voice("starting", true, false, false, false));
        expect(CONNECTING, voice("listening", true, false, false, true));
        expect(BUFFERING, voice("buffering", true, false, false, true));
        expect(MUTED, voice("buffering", true, false, true, false));
        expect(MUTED, voice("speaking", false, false, true, true));
        expect(PAUSE, voice("listening", false, true, true, true));
        for (CompanionSignal signal : values()) {
            if (signal.label.isEmpty()) throw new AssertionError(signal.name());
        }
    }
}
