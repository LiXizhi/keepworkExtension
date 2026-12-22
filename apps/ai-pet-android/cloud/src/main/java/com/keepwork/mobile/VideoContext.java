package com.keepwork.mobile;

/** Main-thread only. Retain one normalized observation, never a frame or free-form text. */
final class VideoContext {
    static final long LIFETIME = 90_000L;
    private Object projection;
    private long session, content, at;
    private String fact = "";

    void clear() {
        projection = null;
        fact = "";
    }

    void remember(Object owner, long generation, long epoch, long now, String question, String observation) {
        clear();
        if (owner == null) return;
        fact = VideoCommentary.fact(question, observation);
        if (fact.isEmpty()) return;
        projection = owner;
        session = generation;
        content = epoch;
        at = now;
    }

    String previous(Object owner, long generation, long epoch, long now) {
        if (owner != projection || generation != session || epoch != content
                || now < at || now - at >= LIFETIME) clear();
        return fact;
    }
}
