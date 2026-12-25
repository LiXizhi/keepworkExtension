package com.keepwork.mobile;

import java.nio.ByteBuffer;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.Arrays;

/** Main-thread only. Retain one normalized observation and optionally its pixel digest. */
final class VideoContext {
    static final long LIFETIME = 90_000L;
    private Object projection;
    private long session, content, at;
    private String fact = "";
    private boolean neutral;
    // No old prompts or answers. Four bits scoped to this fact.
    private int lineVariants;
    private Frame saved;

    // Main thread. Pass only a revocable comparison target to the encoder.
    // The actual observation and its grant are checked again on main.
    Frame begin(Object owner, long generation, long epoch, long now, String question) {
        Frame frame = new Frame();
        if (saved != null && answers(question, previous(owner,generation,epoch,now)))
            frame.candidate = saved;
        return frame;
    }

    // One-shot handoff from the encoder. Only the digest leaves the worker,
    // and a cancellation on main wins even while the digest is being computed.
    static final class Frame {
        private byte[] digest;
        private int width, height;
        private long started;
        private boolean retired;
        private Frame candidate;

        void capture(ByteBuffer rgba, int w, int h, long start) {
            if (rgba == null || w <= 0 || h <= 0 || start < 0 || (long) w * h > rgba.remaining()/4) return;
            ByteBuffer pixels = rgba.duplicate();
            pixels.limit(pixels.position() + w * h * 4);
            byte[] hash;
            try {
                MessageDigest sha = MessageDigest.getInstance("SHA-256");
                sha.update(pixels);
                hash = sha.digest();
            } catch (NoSuchAlgorithmException unsupported) {
                return;
            }
            synchronized (this) {
                if (retired || digest != null) {
                    Arrays.fill(hash,(byte)0);
                    return;
                }
                width = w;
                height = h;
                started = start;
                digest = hash;
            }
        }

        synchronized boolean ready() { return digest != null; }
        // A one-use hint, never permission to return an answer. Only a new
        // frame can reference an older one, so locks are taken newest first.
        synchronized boolean skipEncoding() {
            Frame prior = candidate;
            candidate = null;
            return digest != null && prior != null && prior.samePixels(width,height,digest);
        }
        private synchronized boolean samePixels(int w, int h, byte[] bytes) {
            return digest != null && width == w && height == h && MessageDigest.isEqual(digest,bytes);
        }
        synchronized void clear() {
            retired = true;
            candidate = null;
            if (digest != null) Arrays.fill(digest,(byte)0);
            digest = null;
        }

        // Called on main after both captures have completed.
        private boolean matches(Frame other) {
            return other != null && other != this && ready() && other.ready()
                    && width == other.width && height == other.height
                    && MessageDigest.isEqual(digest,other.digest);
        }
    }

    private void discardDigest() {
        if (saved != null) saved.clear();
        saved = null;
    }

    void clear() {
        discardDigest();
        projection = null;
        fact = "";
        neutral = false;
        lineVariants = 0;
    }

    void remember(Object owner, long generation, long epoch, long now, String question, String observation) {
        clear();
        if (owner == null) return;
        fact = VideoCommentary.fact(question, observation);
        if (fact.isEmpty()) return;
        // Descriptive prose and split-screen answers may be recalled as
        // before, but only validated, neutral slots permit pixel reuse.
        neutral = VideoCommentary.accepts(question) || (VideoCommentary.canUsePreview(question)
                && !VideoCommentary.sceneAnswer(observation).isEmpty());
        projection = owner;
        session = generation;
        content = epoch;
        at = now;
    }

    // Only a newly validated neutral observation may take ownership. Its
    // deadline starts at capture, not when the model eventually responds.
    void rememberFrame(Object owner, long generation, long epoch, long now, Frame sample) {
        if (sample == null) return;
        if (previous(owner,generation,epoch,now).isEmpty() || !neutral || saved != null
                || !sample.ready() || sample.started > at || now - sample.started >= LIFETIME) {
            sample.clear();
            return;
        }
        saved = sample;
        at = sample.started;
    }

    // Reusing pixels must not prevent a more specific question from
    // obtaining new evidence, e.g. a hat says nothing about either hand.
    static boolean answers(String question, String fact) {
        if (fact == null || fact.isEmpty() || !VideoCommentary.canUsePreview(question)) return false;
        // A location-only reply about a prop is not a fresh overview, a
        // story or evidence of action, even when the pixels still match.
        if ((fact.contains("|无|无|") || fact.endsWith("|无|无")) && !VideoCommentary.focused(question)) return false;
        if (!VideoCommentary.enoughForFollowUp(question,fact)) return false;
        return VideoCommentary.accepts(question)
                ? !VideoCommentary.reply(question,fact,fact).isEmpty()
                : !VideoCommentary.sceneAnswer(fact).isEmpty();
    }

    String identical(Object owner, long generation, long epoch, long now, Frame sample) {
        if (previous(owner,generation,epoch,now).isEmpty() || saved == null) return "";
        if (saved.matches(sample) && sample.started >= at && sample.started <= now) return fact;
        // A different picture can still be compared with the last fact, but
        // must not authorize a later shortcut if this turn gets interrupted.
        discardDigest();
        return "";
    }

    // Ordinary descriptions have no pixel proof. Their processing time
    // must count against the same lifetime as a neutral observation.
    void limitTo(long requestStart) {
        if (requestStart < 0 || requestStart > at) clear();
        else if (projection != null) at = requestStart;
    }

    long remaining(long now) {
        if (projection == null || now < at || now - at >= LIFETIME) return 0;
        return LIFETIME - (now - at);
    }

    // Plan from the fact just checked by previous(). No candidate, including
    // a preview or an unclaimed tool result, advances a line on its own.
    int nextStyles(String question, String observation) {
        if (fact.isEmpty() || !fact.equals(VideoCommentary.fact(question,observation))) return 0;
        int style = VideoCommentary.lineStyle(question);
        return style != 0 && VideoCommentary.enoughForFollowUp(question,fact)
                ? VideoCommentary.advance(lineVariants,question,fact) : lineVariants;
    }

    void publishedCurrent(int styles) {
        if (!fact.isEmpty()) lineVariants = styles;
    }

    String recall(Object owner, long generation, long epoch, long now, String question) {
        // Reading the old observation cannot extend its lifetime or replace
        // the pixel proof used by a separate question about the current frame.
        String prior = previous(owner, generation, epoch, now);
        return prior.isEmpty() || !VideoCommentary.recallOnly(question)
                ? "" : VideoCommentary.recall(question, prior,
                        VideoCommentary.advance(lineVariants,question,prior));
    }

    void publishedRecall(String question) {
        if (!fact.isEmpty() && VideoCommentary.recallOnly(question))
            lineVariants = VideoCommentary.advance(lineVariants,question,fact);
    }

    String previous(Object owner, long generation, long epoch, long now) {
        if (owner != projection || generation != session || epoch != content || remaining(now) == 0) clear();
        return fact;
    }
}
