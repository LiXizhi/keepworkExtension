package com.keepwork.mobile;

/**
 * One personal microphone run. Counts real PCM time, not network time.
 * This can ask the existing recognizer to finish a phrase, never infer its
 * words, trigger a tool or replay audio. The normal ASR path takes priority.
 */
final class VoiceBoundary {
    // Levels use VoiceSessionService.computeRms: 0..1 corresponds to -50..0 dBFS.
    // Quiet is below the personal relay's 180/32768 RMS threshold.
    private static final float SPEECH = .14f, QUIET = .088f;
    private static final int RESUME_MS = 80;
    private static final int TAIL_MS = 620, MAX_WINDOW_MS = 12000;
    private static final int RECOVERY_VOICE_MS = 400, SHORT_EXTRA_MS = 160;
    private static final float CONTINUATION = .115f;
    private static final int MAX_DIP_MS = 80;
    static boolean quiet(float level) { return level <= QUIET; }
    private int voicedMs, quietMs, phraseMs, burstMs, longestMs;
    private int dipMs, bridgedMs;
    private int preRollMs, leadingSilenceMs, recoveryMs, resumedMs;
    private long revision;
    private volatile long serial, writeSerial;
    private int onsetMs, gapMs;
    private float gain = 1;
    private String diagnostic;
    private int weakSpanMs, weakQuietMs;

    private void clearPhrase() {
        voicedMs = quietMs = phraseMs = burstMs = longestMs = 0;
        dipMs = bridgedMs = 0;
        weakSpanMs = weakQuietMs = 0;
        preRollMs = leadingSilenceMs = resumedMs = 0;
    }

    private void reset(long version) {
        clearPhrase();
        revision = version;
        ++writeSerial;
        ++serial;
    }

    // A queued commit must not cut off even the first frame of resumed
    // speech. Once written, only a real onset supersedes its transcription.
    long writeTicket() { return writeSerial; }

    long ticket() { return serial; }

    int recoveryMs() { return recoveryMs; }

    // Mic thread only. These are eligibility codes for this frame, never
    // a claim that the writer, relay or recognizer accepted the request.
    String takeDiagnostic() {
        String code = diagnostic;
        diagnostic = null;
        return code;
    }

    // Below SPEECH there is no real phrase clock. Keep the diagnostic
    // counters separate so a weak run cannot change pre-roll or tickets.
    private void observeWeak(float level, int ms) {
        if (level >= SPEECH) {
            weakSpanMs = weakQuietMs = 0;
        } else if (level > QUIET) {
            if (weakSpanMs <= MAX_WINDOW_MS) {
                weakSpanMs += weakQuietMs + ms;
                if (weakSpanMs > MAX_WINDOW_MS) diagnostic = "voice-tail-no-quiet";
            }
            weakQuietMs = 0;
        } else if (weakSpanMs > 0 && (weakQuietMs += ms) >= TAIL_MS) {
            if (weakSpanMs <= MAX_WINDOW_MS) diagnostic = "voice-tail-weak";
            weakSpanMs = weakQuietMs = 0;
        }
    }

    boolean frame(float level, int ms, long version, boolean listening) {
        return frame(level, ms, version, listening, false);
    }

    boolean frame(float level, int ms, long version, boolean listening, boolean completeVisualDraft) {
        return frame(level, ms, version, listening, completeVisualDraft, false);
    }

    // version fences finals and route changes. Partial transcripts may
    // change several times while the same physical phrase is arriving.
    boolean frame(float level, int ms, long version, boolean listening,
                  boolean completeVisualDraft, boolean personalScreen) {
        diagnostic = null;
        recoveryMs = 0;
        if (version != revision) reset(version);
        if (!listening || (ms != 20 && ms != 40)) {
            reset(version);
            clearGain();
            return false;
        }
        if (voicedMs == 0) observeWeak(level, ms);
        // A brief dip after 80 ms of uninterrupted speech can keep some
        // gain. Only a return to real speech validates it for recovery.
        // Never use it to start a turn, cancel a ticket or qualify a hint.
        if (!personalScreen) dipMs = bridgedMs = 0;
        else if (level >= SPEECH) {
            bridgedMs = Math.min(400, bridgedMs + dipMs);
            dipMs = 0;
        } else if (level >= CONTINUATION && (resumedMs >= RESUME_MS || dipMs > 0)
                && dipMs + ms <= MAX_DIP_MS) {
            dipMs += ms;
        } else dipMs = 0;
        // A revision does not gate the gain of a syllable already in progress.
        if (level >= SPEECH) {
            onsetMs = Math.min(200, onsetMs + ms);
            gapMs = 0;
        } else if ((gapMs += ms) >= 80 && dipMs == 0) {
            clearGain();
        }
        // Quiet consonants at the very start of a phrase can lie between the
        // noise floor and the sustained-voice threshold. Include that real
        // elapsed audio in recovery, without counting it as voiced time.
        if (voicedMs == 0 && level < SPEECH) {
            // The paired screen route may include a little more quiet PCM
            // for an unvoiced initial syllable. Never count this as speech.
            leadingSilenceMs = level > QUIET ? 0 : Math.min(personalScreen ? 240 : 120, leadingSilenceMs + ms);
            // Still discard an old noise burst after 120 ms of silence.
            preRollMs = leadingSilenceMs >= 120 ? 120 : Math.min(360, preRollMs + ms);
        }
        if (!quiet(level)) {
            ++writeSerial;
            // Any sound fences an unwritten commit. Once sent, only
            // sustained speech (not room noise above QUIET) owns a new turn.
            if (level < SPEECH) resumedMs = 0;
            else if (resumedMs < RESUME_MS) {
                resumedMs += ms;
                if (resumedMs >= RESUME_MS) ++serial;
            }
            if (quietMs >= 80) burstMs = 0;
            if (level >= SPEECH) {
                voicedMs = Math.min(1000, voicedMs + ms);
                burstMs = Math.min(1000, burstMs + ms);
                longestMs = Math.max(longestMs,burstMs);
            }
            if (voicedMs != 0 && phraseMs <= MAX_WINDOW_MS) {
                phraseMs = Math.min(MAX_WINDOW_MS + 1, phraseMs + quietMs + ms);
                if (phraseMs > MAX_WINDOW_MS) diagnostic = "voice-tail-no-quiet";
            }
            quietMs = 0;
            return false;
        }
        resumedMs = 0;
        if (voicedMs == 0) return false;
        quietMs += ms;
        if (quietMs < (completeVisualDraft ? 320 : TAIL_MS)) return false;
        boolean sustained = voicedMs >= 240 && phraseMs >= 360 && longestMs >= 120;
        if (!sustained) {
            // Silence following an isolated click must not invalidate a
            // previous request, even if local recognition is still running.
            if (quietMs >= TAIL_MS) {
                if (phraseMs <= MAX_WINDOW_MS) {
                    diagnostic = voicedMs < 240 ? "voice-tail-sparse"
                            : phraseMs < 360 ? "voice-tail-short" : "voice-tail-fragmented";
                }
                clearPhrase();
            }
            return false;
        }
        int window = preRollMs + phraseMs + quietMs;
        boolean enoughVoice = voicedMs + bridgedMs >= RECOVERY_VOICE_MS;
        // A weak syllable can return just after the normal pause. Keep
        // this short screen phrase intact before issuing a bare commit.
        // A complete draft or a recoverable question never waits extra.
        if (personalScreen && !completeVisualDraft && !enoughVoice
                && window <= MAX_WINDOW_MS && quietMs < TAIL_MS + SHORT_EXTRA_MS) return false;
        // Only the original PCM ending at this exact frame is eligible.
        // Never take the last 12 seconds of a longer utterance.
        if (enoughVoice && window <= MAX_WINDOW_MS) {
            // Only extend a complete eligible clip into contiguous room
            // tone already in memory. Never delay the endpoint or trim words.
            int extra = personalScreen ? Math.max(0, leadingSilenceMs - preRollMs) : 0;
            recoveryMs = window + Math.min(extra, MAX_WINDOW_MS - window);
        }
        // An overlong open phrase already reported once on crossing 12 s.
        if (phraseMs <= MAX_WINDOW_MS) {
            diagnostic = recoveryMs > 0 ? "voice-tail-local"
                    : window > MAX_WINDOW_MS ? "voice-tail-window" : "voice-tail-commit";
        }
        reset(version);
        return true;
    }

    private void clearGain() {
        onsetMs = gapMs = 0;
        gain = 1;
    }

    // Aim near -24 dBFS only for sustained voice. Don't lift silence, a
    // single impulse, playback or an already loud frame. Check peak before
    // interpolation so even a sudden loud syllable cannot clip.
    boolean liftSpeech(byte[] pcm, int length, float level) {
        if (onsetMs < 60 || (level < SPEECH && dipMs == 0) || length < 2) return false;
        int peak = 0;
        for (int i=0; i+1<length; i+=2)
            peak = Math.max(peak, Math.abs((pcm[i] & 255) | (pcm[i+1] << 8)));
        float target = (float)Math.pow(10, (26 - 50 * level) / 20);
        float ceiling = Math.min(dipMs > 0 ? Math.min(2f, gain) : 4f, 30000f / Math.max(1, peak));
        float next = Math.max(1f, Math.min(ceiling, Math.min(target, gain + length / 1280f)));
        float start = Math.min(gain, next);
        gain = next;
        if (next <= 1f) return false;
        for (int i=0; i+1<length; i+=2) {
            int sample = (pcm[i] & 255) | (pcm[i+1] << 8);
            int scaled = Math.round(sample * (start + (next-start)*(i+2)/length));
            pcm[i] = (byte)scaled;
            pcm[i+1] = (byte)(scaled >> 8);
        }
        return next > 2f;
    }

    // Shared between the main event loop and the microphone writer. A real
    // transcript always takes precedence, even before projection is attached.
    static final class Recognition {
        private volatile long busyUntil, finalUntil, hintAt;

        // An old page's draft cannot suppress endpointing on a new input
        // route. Outstanding writer callbacks are separately epoch-fenced.
        void reset() { busyUntil = finalUntil = hintAt = 0; }

        // A late start is not a draft. It may release a previous turn's
        // suppression, never consume this microphone run's only quiet tail.
        void started() { busyUntil = 0; }

        void update(long now, boolean complete) {
            // Do not let an abandoned draft disable the next turn forever.
            if (complete) finalUntil = now + 1400;
            busyUntil = now + (complete ? 1400 : 6000);
        }

        void sent(long now) { hintAt = now; }

        boolean missing(long now) { return now >= busyUntil; }

        // Only used behind an actual, sustained PCM endpoint. A draft is
        // evidence of speech, not proof that a final will ever arrive.
        boolean canCommit(long now) {
            long last = hintAt;
            return now >= finalUntil && (last == 0 || now - last >= 600);
        }

        boolean ordinary(long now, long lastSignal) {
            return lastSignal > hintAt && now - lastSignal <= 880;
        }
    }
}
