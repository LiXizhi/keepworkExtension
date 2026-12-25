package com.keepwork.mobile;

/** A fixed response chosen by the phone, never arbitrary tool or realtime text. */
final class VideoFallback {
    static final VideoFallback UNCLEAR = new VideoFallback(
            "screen-video-unclear", "这帧没看清，请暂停一下再问。", true);
    static final VideoFallback RECALL_MISS = new VideoFallback(
            "screen-recall-miss", "没有刚才那一帧的记录，请先问我现在的画面。", false);
    private static final VideoFallback EMPTY = new VideoFallback(
            "screen-video-empty", VideoCommentary.EMPTY_REPLY, true);
    private static final VideoFallback NO_PRIOR = new VideoFallback(
            "screen-video-no-prior", "这次看到了，还没有上次的画面可以比较。", false);

    final String stage, words;
    final boolean discardFrame;

    // A fixed fallback must still acknowledge a real tool call. Its
    // realtime answer is muted, so only the independent speaker can play.
    static boolean soleSpeaker(boolean localOnly, VideoFallback fallback) {
        return localOnly || fallback != null;
    }

    private VideoFallback(String stage, String words, boolean discardFrame) {
        this.stage = stage;
        this.words = words;
        this.discardFrame = discardFrame;
    }

    // Called only when the current commentary could not be answered.
    static VideoFallback commentary(String question, String observation, String previous) {
        if (observation.isEmpty()) return EMPTY;
        if (VideoCommentary.needsPrior(question) && previous.isEmpty()
                && !VideoCommentary.fact(question, observation).isEmpty()) return NO_PRIOR;
        String clarification = VideoCommentary.ambiguityReply(question, observation);
        return clarification.isEmpty() ? UNCLEAR
                : new VideoFallback("screen-video-ambiguous", clarification, true);
    }

    static boolean rejectNonliteral(String question, boolean localOnly, boolean tool, boolean empty) {
        return localOnly || empty || (tool && (VideoQuestion.motion(question)
                || VideoQuestion.sceneSide(question) != 0 || VideoQuestion.wholeScene(question)));
    }

    boolean allowCaption(String question, String answer) {
        return words.equals(answer) && VideoQuestion.complete(question) && !ScreenQuestion.refused(question)
                && words.length() <= 96 && ConversationTimeline.safe(words) && !ScreenFacts.sensitive(words);
    }

    // The core still receives real tool IDs, interrupts, and new user turns.
    static boolean blockOutput(boolean claimed, String kind, boolean user, boolean reason) {
        return claimed && (("stop_and_flush_playback".equals(kind) && !reason)
                || ("subtitle".equals(kind) && !user)
                || "audio_pcm24k_b64".equals(kind) || "playback_done".equals(kind));
    }
}
