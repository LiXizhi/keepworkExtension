package com.keepwork.mobile;

import java.util.Arrays;
import static com.keepwork.mobile.CompanionActions.*;

public final class CompanionActionsTest {
    private static void expect(V5Toolbar bar, boolean sharing, boolean ask, boolean capable, CompanionActions... want) {
        if (!row(bar, sharing, ask, capable).equals(Arrays.asList(want))) throw new AssertionError(bar.actions);
    }

    public static void main(String[] args) {
        V5Toolbar idle = V5Toolbar.idle(true, false);
        expect(idle, false, false, true);
        expect(idle, true, false, true, START, STOP_SCREEN);
        expect(V5Toolbar.idle(false, true), true, false, true, RESUME, STOP_SCREEN);
        for (String state : new String[]{"listening", "thinking", "speaking"}) {
            V5Toolbar live = V5Toolbar.call(state, false, false, false);
            expect(live, false, false, true, MUTE, SCREEN, END);
            expect(live, false, false, false, MUTE, END);
            expect(live, false, true, true, DECLINE, REVIEW);
            expect(live, true, true, true, MUTE, STOP_SCREEN, END);
            expect(live.editor(), true, false, true);
            expect(V5Toolbar.call(state, false, false, true), true, false, true, UNMUTE, STOP_SCREEN, END);
            expect(V5Toolbar.call(state, false, true, false), false, false, true, RESUME, END);
            expect(V5Toolbar.call(state, false, true, true), true, false, true, RESUME, STOP_SCREEN, END);
        }
        expect(V5Toolbar.call("starting", true, false, false), false, false, false, CONNECTING, END);
        expect(V5Toolbar.call("buffering", true, false, false), false, false, false, MUTE, END);
    }
}
