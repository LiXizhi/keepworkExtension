package com.keepwork.mobile;

/**
 * For the avatar listener only. The host owns pointer capture, the delayed callback,
 * raw deltas and performClick. A stale timeout must carry its original down token.
 */
final class V5PetGesture {
    static final int HOLD_MS = 560;
    enum Event { NONE, TAP, MORE, MOVE, DROP, CANCEL }
    private enum Phase { IDLE, DOWN, DRAGGING }

    private final float slopSquared;
    private Phase phase = Phase.IDLE;
    private float downX, downY;
    private long token;

    V5PetGesture(int touchSlopPx) {
        slopSquared = (float) touchSlopPx * touchSlopPx;
    }

    long down(float x, float y) {
        downX = x;
        downY = y;
        phase = Float.isFinite(x) && Float.isFinite(y) ? Phase.DOWN : Phase.IDLE;
        return ++token;
    }

    Event hold(long downToken) {
        if (downToken != token || phase != Phase.DOWN) return Event.NONE;
        phase = Phase.IDLE;
        return Event.MORE;
    }

    Event move(float x, float y) {
        if (phase == Phase.IDLE) return Event.NONE;
        if (!Float.isFinite(x) || !Float.isFinite(y)) return cancel();
        float dx = x - downX, dy = y - downY;
        if (phase == Phase.DOWN && dx * dx + dy * dy <= slopSquared) return Event.NONE;
        phase = Phase.DRAGGING;
        return Event.MOVE;
    }

    Event up(float x, float y) {
        Event last = move(x, y);
        if (last == Event.CANCEL || phase == Phase.IDLE) return last;
        Event result = phase == Phase.DRAGGING ? Event.DROP : Event.TAP;
        phase = Phase.IDLE;
        return result;
    }

    Event cancel() {
        Event result = phase == Phase.IDLE ? Event.NONE : Event.CANCEL;
        phase = Phase.IDLE;
        return result;
    }
}
