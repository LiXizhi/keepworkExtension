package com.keepwork.mobile;

import java.util.Arrays;
import static com.keepwork.mobile.V5PetGesture.Event.*;
import static com.keepwork.mobile.V5Toolbar.Action.*;
import static com.keepwork.mobile.V5Toolbar.Mode.*;

public final class V5InteractionTest {
    private static void check(boolean ok, String reason) {
        if (!ok) throw new AssertionError(reason);
    }

    private static void expect(V5Toolbar t, V5Toolbar.Mode mode, V5Toolbar.Action... actions) {
        check(t.mode == mode && t.actions.equals(Arrays.asList(actions)), t.mode + " " + t.actions);
    }

    private static void snapshots() {
        V5Toolbar open = V5Toolbar.idle(true, false);
        expect(open, EXPANDED, KEYBOARD, V5Toolbar.Action.MORE, START);
        expect(V5Toolbar.idle(false, false), MINI, START);
        expect(V5Toolbar.idle(false, true), MINI, RESUME);
        expect(open.editor(), EXPANDED, CLOSE, DRAFT, SEND);
        check(open.enabled(START, false, false, false), "ready");
        check(!open.enabled(START, true, false, false), "switching");
        check(!open.enabled(KEYBOARD, true, false, false), "draft blocked during selection");
        check(open.enabled(KEYBOARD, false, false, false), "draft available after selection");
        check(!open.enabled(START, false, true, false), "connecting");
        check(!open.enabled(START, false, false, true), "waiting");
        check(!open.enabled(HANG_UP, false, false, false), "stale button");
        V5Toolbar connecting = V5Toolbar.call("starting", true, false, false);
        expect(connecting, CALL, CONNECTING, HANG_UP);
        check(!connecting.enabled(CONNECTING, false, true, false), "disabled");
        check(connecting.enabled(HANG_UP, true, true, true), "always able to end");
        expect(V5Toolbar.call("starting", true, false, true), CALL, UNMUTE, HANG_UP);
        expect(V5Toolbar.call("buffering", true, false, false), CALL, MUTE, HANG_UP);
        expect(V5Toolbar.call("listening", false, false, false), CALL, MUTE, HANG_UP);
        expect(V5Toolbar.call("listening", false, false, true), CALL, UNMUTE, HANG_UP);
        expect(V5Toolbar.call("speaking", false, false, true), CALL, INTERRUPT, UNMUTE, HANG_UP);
        expect(V5Toolbar.call("thinking", false, false, false), CALL, INTERRUPT, MUTE, HANG_UP);
        V5Toolbar paused = V5Toolbar.call("speaking", false, true, true);
        expect(paused, CALL, RESUME, HANG_UP);
        expect(paused.editor(), CALL, CLOSE, DRAFT, END_AND_SEND, HANG_UP);
        check(!paused.editor().enabled(END_AND_SEND, false, false, true), "no repeat send");
        expect(paused, CALL, RESUME, HANG_UP);
    }

    private static void gestures() {
        V5PetGesture g = new V5PetGesture(10);
        check(V5PetGesture.HOLD_MS == 560, "delay");
        long first = g.down(3, 4);
        check(g.move(9, 12) == NONE && g.up(9, 12) == TAP, "slop inclusive");
        check(g.up(9, 12) == NONE && g.hold(first) == NONE, "one click");
        long second = g.down(0, 0);
        check(g.hold(first) == NONE && g.hold(second) == V5PetGesture.Event.MORE, "stale timer");
        check(g.move(50, 50) == NONE && g.up(50, 50) == NONE, "hold consumes gesture");
        long drag = g.down(2, 3);
        check(g.move(13, 3) == MOVE && g.hold(drag) == NONE, "drag cancels timer");
        check(g.move(2, 3) == MOVE && g.up(2, 3) == DROP, "return still drag");
        g.down(0, 0);
        check(g.move(0, 11) == MOVE && g.cancel() == CANCEL, "cancel drag");
        check(g.up(0, 11) == NONE, "cancel cannot drop");
        g.down(1, 1);
        check(g.up(50, 50) == DROP, "coalesced last move");
        g.down(0, 0);
        check(g.up(Float.NaN, 0) == CANCEL, "invalid coords");
        g.down(Float.POSITIVE_INFINITY, 0);
        check(g.up(0, 0) == NONE, "invalid down");
    }

    private static void scaledGestures() {
        V5PetGesture g = new V5PetGesture(10);
        for (int size = 120; size <= 400; size += 10) {
            V5OverlayLayout.Input in = new V5OverlayLayout.Input(
                    new V5OverlayLayout.Box(12, 36, 900, 800), 1,
                    new V5OverlayLayout.Anchor(0, .5f, true), V5Toolbar.idle(true, false));
            in.sizeDp = size;
            V5OverlayLayout.Result layout = V5OverlayLayout.place(in);
            V5OverlayLayout.Box pet = layout.pet;
            int x = pet.x + size - 1, y = pet.y + size - 1;
            long down = g.down(x, y);
            check(g.up(x + 6, y + 8) == TAP && g.hold(down) == NONE, "tap at scaled corner");
            check(g.hold(g.down(x, y)) == V5PetGesture.Event.MORE && g.up(x, y) == NONE, "hold does not tap");
            down = g.down(x, y);
            check(g.move(x + 40, y) == MOVE && g.hold(down) == NONE, "drag suppresses hold");
            check(g.up(x + 40, y) == DROP, "scaled drop");
            V5OverlayLayout.Anchor dropped = layout.drop(pet.x + 40, pet.y, false);
            V5OverlayLayout.Input moved = new V5OverlayLayout.Input(in.safe, in.density, dropped, in.toolbar);
            moved.sizeDp = size;
            V5OverlayLayout.Result after = V5OverlayLayout.place(moved);
            check(after.pet.width == size && after.pet.x == pet.x + 40 && after.pet.y == pet.y,
                    "drag keeps scale and follows pointer");
            check(V5OverlayLayout.place(in).pet.x == pet.x, "original anchor remains reusable");
        }
    }

    public static void main(String[] args) {
        snapshots();
        gestures();
        scaledGestures();
        System.out.println("V5 toolbar states, action gates and mutually exclusive pet gestures passed");
    }
}
