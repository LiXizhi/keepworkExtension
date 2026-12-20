package com.keepwork.mobile;

import java.util.Arrays;
import java.util.Collections;
import java.util.List;

/** Stateless projection of the host's current snapshot. Rendering never starts a call. */
final class V5Toolbar {
    enum Mode { EXPANDED, MINI, CALL }
    enum Action {
        KEYBOARD, MORE, START, RESUME, CONNECTING, MUTE, UNMUTE, INTERRUPT, HANG_UP,
        CLOSE, DRAFT, SEND, END_AND_SEND
    }

    final Mode mode;
    final List<Action> actions;

    private V5Toolbar(Mode mode, Action... actions) {
        this.mode = mode;
        this.actions = Collections.unmodifiableList(Arrays.asList(actions));
    }

    static V5Toolbar idle(boolean expanded, boolean resumeRequested) {
        Action mic = resumeRequested ? Action.RESUME : Action.START;
        return expanded ? new V5Toolbar(Mode.EXPANDED, Action.KEYBOARD, Action.MORE, mic)
                : new V5Toolbar(Mode.MINI, mic);
    }

    /** Called only when CompanionSession.calling(). Keep the existing local buffering gate. */
    static V5Toolbar call(String state, boolean connecting, boolean paused, boolean muted) {
        if (paused) return new V5Toolbar(Mode.CALL, Action.RESUME, Action.HANG_UP);
        Action mic = muted ? Action.UNMUTE : Action.MUTE;
        if (connecting && !"buffering".equals(state) && !(muted && "starting".equals(state))) {
            mic = Action.CONNECTING;
        }
        if (!connecting && ("speaking".equals(state) || "thinking".equals(state))) {
            return new V5Toolbar(Mode.CALL, Action.INTERRUPT, mic, Action.HANG_UP);
        }
        return new V5Toolbar(Mode.CALL, mic, Action.HANG_UP);
    }

    /** Text editing temporarily replaces the row, including during a paused call. */
    V5Toolbar editor() {
        return mode == Mode.CALL
                ? new V5Toolbar(mode, Action.CLOSE, Action.DRAFT, Action.END_AND_SEND, Action.HANG_UP)
                : new V5Toolbar(mode, Action.CLOSE, Action.DRAFT, Action.SEND);
    }

    boolean editing() { return actions.contains(Action.DRAFT); }

    boolean enabled(Action action, boolean switching, boolean connecting, boolean waitingForReply) {
        if (!actions.contains(action)) return false;
        switch (action) {
            case CONNECTING: return false;
            case KEYBOARD: return !switching;
            case START:
            case RESUME: return !switching && !connecting && !waitingForReply;
            case SEND:
            case END_AND_SEND: return !switching && !waitingForReply;
            default: return true;
        }
    }
}
