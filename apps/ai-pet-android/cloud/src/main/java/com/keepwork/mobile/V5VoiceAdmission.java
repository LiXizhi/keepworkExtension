package com.keepwork.mobile;

/** Main-thread handoff of one foreground admission. Never persist or replay a microphone request. */
final class V5VoiceAdmission {
    private static final long START_BUDGET_MS = 12_000L;
    private long generation, pending, tap;
    private String target;

    long begin(long tapAt, String owner, long now) {
        if (pending != 0 && fresh(now)) return 0;
        target = owner;
        tap = tapAt;
        return pending = ++generation;
    }

    boolean consume(long id, String owner, long now) {
        if (id == 0 || id != pending) return false;
        boolean valid = fresh(now) && (target.isEmpty() || target.equals(owner));
        cancel(id);
        return valid;
    }

    // Retire only an unconsumed handoff bound to the call being left.
    void cancelTarget(String owner) {
        if (target != null && !target.isEmpty() && target.equals(owner)) cancel(pending);
    }

    // An unbound workspace tap would also use the new context on arrival.
    void cancelContext(String owner) {
        if (target != null && (target.isEmpty() || target.equals(owner))) cancel(pending);
    }

    void cancel(long id) {
        if (pending != id) return;
        target = null;
        pending = 0;
    }

    private boolean fresh(long now) { return now >= tap && now - tap < START_BUDGET_MS; }
}
