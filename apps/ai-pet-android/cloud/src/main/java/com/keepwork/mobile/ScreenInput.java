package com.keepwork.mobile;

import java.util.Arrays;

/** Per microphone, 20 ms frames. During the quiet gap before an answer, verify
 * a potential interruption over 100 ms. Emit a frame every tick, keeping the
 * actual onset of sustained speech. Never retain mic data across stop/mute. */
final class ScreenInput {
    // A server "started" notification contains neither words nor proof that
    // a new speaker turn began. Both the UI and native core have to agree.
    static boolean keepAnswer(boolean finalQuestion, boolean waiting, boolean playing) {
        return finalQuestion && (waiting || playing);
    }

    static boolean newWords(String kind, String delta, String text, String transcript) {
        return ("conversation.item.input_audio_transcription.delta".equals(kind) && !delta.trim().isEmpty())
                || ("conversation.item.input_audio_transcription.completed".equals(kind)
                && (!text.trim().isEmpty() || !transcript.trim().isEmpty()));
    }

    // The provider may send its final caption before the first audio, or
    // finish without sending PCM. Neither event wins the speaker.
    static final class PendingAudio<T> {
        private T caption;
        private boolean realtimeOnly, done;

        // Keep the original guarded tool request even if failure wins the
        // race with its write callback. Never claim unwritten results.
        boolean awaitRealtime(boolean video, boolean competing, boolean authorized) {
            if (!video || !competing || !authorized || done || realtimeOnly) return false;
            realtimeOnly = true;
            return true;
        }
        boolean realtimeOnly() { return realtimeOnly; }
        boolean waitingForWrite(boolean sent) { return realtimeOnly && !sent; }
        void realtimeDone() {
            done = true;
            realtimeOnly = false;
        }

        void hold(T value) { caption = value; }
        T take() {
            T value = caption;
            caption = null;
            return value;
        }
        boolean playable(String delta, boolean activeStream) {
            if (!activeStream || delta == null || delta.length() < 3) return false;
            try {
                byte[] bytes = java.util.Base64.getDecoder().decode(delta);
                boolean valid = bytes.length >= 2;
                Arrays.fill(bytes, (byte) 0);
                return valid;
            } catch (IllegalArgumentException malformed) { return false; }
        }
    }

    // A normal final can be interrupted by actual new words. Only a local
    // recovery suppresses those events. During preparation the physical
    // onset must also be confirmed by a distinct final before release.
    static final class Onset {
        private long turn, interruptOwner;
        private int quiet, voice;
        private boolean armed;
        private long resumeTurn, resumeOwner;
        private int resumed;

        // The ordinary 80 ms mic gate must never race interrupt() for a
        // recovered on-screen reply. Don't carry a partial onset across turns.
        boolean resume(long current, long owner, float rms, int ms, boolean waiting) {
            if (resumeTurn != current || resumeOwner != owner) {
                resumeTurn = current;
                resumeOwner = owner;
                resumed = 0;
            }
            if (waiting || owner == 0 || rms < .14f || (ms != 20 && ms != 40)) {
                resumed = 0;
                return false;
            }
            if ((resumed += ms) < 80) return false;
            resumed = 0;
            return true;
        }

        boolean interrupt(long current, long owner, float rms, int ms, boolean waiting) {
            if (turn != current || interruptOwner != owner || !waiting || owner == 0
                    || (ms != 20 && ms != 40)) {
                turn = current;
                interruptOwner = owner;
                voice = quiet = 0;
                armed = false;
                if (!waiting || owner == 0 || (ms != 20 && ms != 40)) return false;
            }
            if (rms < .14f) {
                voice = 0;
                if (!VoiceBoundary.quiet(rms)) quiet = 0;
                else if ((quiet += ms) >= 100) armed = true;
                return false;
            }
            quiet = 0;
            if (!armed || (voice += ms) < 200) return false;
            armed = false;
            voice = 0;
            return true;
        }
    }

    private final byte[][] lookahead = new byte[5][640];
    private final byte[] out = new byte[640];
    private int cursor, bits;
    private boolean tracking;
    private int tail;

    byte[] apply(byte[] data, float rms, boolean waiting) {
        if (!tracking && !waiting) return data;
        tracking=true;
        int oldest = cursor;
        bits = ((bits<<1) | (rms>.055f ? 1 : 0)) & 31;
        if (Integer.bitCount(bits)>=3) tail=9;
        if (tail>0) {
            System.arraycopy(lookahead[oldest],0,out,0,out.length);
            --tail;
        } else Arrays.fill(out,(byte)0);
        System.arraycopy(data,0,lookahead[oldest],0,640);
        cursor=(cursor+1)%lookahead.length;
        if (!waiting && bits==0 && tail==0 && rms<=.055f) clear();
        return out;
    }

    void clear() {
        for (byte[] f:lookahead) Arrays.fill(f,(byte)0);
        Arrays.fill(out,(byte)0);
        cursor=bits=tail=0;
        tracking=false;
    }
}
