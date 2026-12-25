package com.keepwork.mobile;

/** Main-thread ticket for just the utterance whose onset triggered the neutral observation. */
final class VideoLead {
    static final long LIFETIME = 4200;
    final long started;
    private final Object owner;
    private final long generation, content, revision;
    private boolean consumed;

    VideoLead(Object owner, long generation, long content, long revision, long started) {
        this.owner=owner;
        this.generation=generation;
        this.content=content;
        this.revision=revision;
        this.started=started;
    }

    boolean matches(Object screen, long epoch, long visibility, long phrase, long now) {
        return !consumed && owner != null && owner == screen && generation == epoch
                && content == visibility && phrase == revision && now >= started && now-started < LIFETIME;
    }

    boolean take(Object screen, long epoch, long visibility, long finalRevision, long now) {
        // Accept only the first final. A changed session or a later phrase cannot inherit this frame.
        boolean same = matches(screen,epoch,visibility,finalRevision-1,now);
        consumed=true;
        return same;
    }

    /** Mic-thread local. Require sustained energy and a quiet gap to rearm. */
    static final class Onset {
        private int voiced, silent, span;
        private boolean fired, gap;
        private volatile long sequence;

        /** A final transcript can be entirely absent. A second sustained onset
         * after the shortest commit pause must independently retire the ticket. */
        long sequence() { return sequence; }

        boolean offer(float level, int ms, boolean listening) {
            if (!listening || ms<=0 || ms>80) {
                if (fired) ++sequence;
                voiced=silent=span=0;
                fired=gap=false;
                return false;
            }
            if (level < .14f) {
                silent=Math.min(320,silent+ms);
                if (silent>=320 && fired) gap=true;
                if (silent>=160) voiced=span=0;
                return false;
            }
            span+=silent+ms;
            silent=0;
            if (span>720) { span=ms; voiced=0; }
            voiced+=ms;
            if (gap && voiced>=80) {
                ++sequence;
                fired=gap=false;
            }
            if (fired || voiced<280) return false;
            fired=true;
            return true;
        }
    }
}
