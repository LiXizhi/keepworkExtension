package com.keepwork.mobile;

import android.content.Context;
import android.os.Handler;
import java.io.IOException;
import java.util.Arrays;
import java.util.Base64;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.TimeUnit;
import java.util.function.BiConsumer;
import org.json.JSONException;
import org.json.JSONObject;

/** One short answer on the paired relay. The owning call controls consent and playback. */
final class ScreenSpeechStream {
    interface Listener {
        boolean allowed();
        void onReady();
        default void onFirstPacket(long receivedAt) {}
        void onAudio(String delta);
        void onEnd(Result result);
    }

    enum Result {
        COMPLETE, FAILED, REFUSED;

        // The paired relay sends exactly two fields on an upstream TTS refusal.
        // Never surface a peer's text or infer a refusal from a socket error.
        static Result error(boolean sent, boolean started, int bytes, int fields, Object type, Object message) {
            return sent && !started && bytes == 0 && fields == 2 && "error".equals(type)
                    && "语音服务拒绝了合成请求，请核对个人音色权限和可用额度".equals(message)
                    ? REFUSED : FAILED;
        }

        boolean explainRefusal(boolean eligible, boolean chosen, boolean soleRoute) {
            return this == REFUSED && eligible && !chosen && soleRoute;
        }
    }

    // Single ordinary reply after sharing. The text request and TTS
    // handshake run in parallel. A failed handshake cannot invalidate
    // an outstanding text request. Never keep a second copy of the text.
    static final class PostShare {
        private final long owner;
        private boolean pending = true, prepareFailed, verified;

        PostShare(long owner) { this.owner = owner; }
        boolean current(long active, boolean afterShare) {
            return afterShare && owner != 0 && active == owner;
        }
        boolean waitForText() {
            if (pending) prepareFailed = true;
            return pending;
        }
        boolean prepareFailed() { return prepareFailed; }
        boolean received(String answer) {
            if (!pending) return false;
            pending = false;
            verified = answer != null && answer.length() <= 96 && ConversationTimeline.safe(answer)
                    && !ScreenFacts.sensitive(answer);
            return verified;
        }
        boolean takeCaption(boolean eligible, boolean chosen, boolean waiting) {
            boolean publish = verified && eligible && !chosen && waiting;
            verified = false;
            return publish;
        }
    }

    // DEBUG only. The socket reader only uses the immutable clock sink.
    // Keep this separate from Listener, which may change owners on the main thread.
    static final class FirstAudioTiming {
        private final BiConsumer<String, Long> stage;
        private int firstWait; // Main thread only.

        FirstAudioTiming(BiConsumer<String, Long> stage) { this.stage = stage; }
        void arm(int ms) { firstWait = ms; }
        void wire(long at) { stage.accept("tts-pcm-wire", at); }
        void main(long at) { stage.accept("tts-pcm-main", at); }
        void timeout(boolean receiving, long at) {
            if (receiving) return;
            if (firstWait == 4500) stage.accept("tts-timeout-4500", at);
            if (firstWait == 5500) stage.accept("tts-timeout-5500", at);
            if (firstWait == 2500) stage.accept("tts-timeout-2500", at);
        }
    }

    // The PCM duration limit is separate from delivery time. Only a valid,
    // non-empty packet for this listener can renew the inactivity deadline.
    static final class PacketWindow {
        private static final long MAX_MS = 18000, IDLE_MS = 6000;
        private long limit, deadline;
        long next(long now, int totalBytes) {
            if (deadline == 0) limit = now + MAX_MS;
            else if (now >= deadline) return 0;
            // A speaking stream can deliver audio more slowly than real
            // time. Allow it to recover only after a second of verified PCM.
            // Keep below the 10 s playback watchdog and never move the cap.
            long audioMs = totalBytes / (24 * 2);
            long deficit = now - (limit - MAX_MS) - audioMs;
            long slack = audioMs >= 1000 && deficit > 500 ? Math.min(deficit,2500) : 0;
            deadline = Math.min(limit, now + IDLE_MS + slack);
            return deadline - now;
        }
    }

    // One socket reader, one main-thread consumer. Never wait to fill a
    // batch. The first append posts the delivery; subsequent appends can
    // join it only until that callback takes ownership of the bytes.
    static final class PendingPcm {
        static final class Batch {
            final String delta;
            final int total;
            Batch(String delta, int total) { this.delta = delta; this.total = total; }
        }

        private byte[] pcm;
        private int count, used, total;
        private boolean closed;

        // 1 = post now, 0 = already posted, -1 = closed or stalled.
        synchronized int offer(byte[] data, int cumulative) throws InterruptedException {
            if (data.length == 0 || data.length > CHUNK_BYTES || (data.length & 1) != 0) return -1;
            long deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(1);
            while (!closed && (count == 4 || data.length > CHUNK_BYTES - used)) {
                long remaining = deadline - System.nanoTime();
                if (remaining <= 0) return -1;
                TimeUnit.NANOSECONDS.timedWait(this, remaining);
            }
            if (closed) return -1;
            if (pcm == null) pcm = new byte[CHUNK_BYTES];
            System.arraycopy(data, 0, pcm, used, data.length);
            used += data.length;
            total = cumulative;
            return ++count == 1 ? 1 : 0;
        }

        synchronized Batch take() {
            if (closed || count == 0) return null;
            byte[] bytes = Arrays.copyOf(pcm, used);
            try {
                return new Batch(Base64.getEncoder().encodeToString(bytes), total);
            } finally {
                Arrays.fill(bytes, (byte)0);
                clear();
            }
        }

        private void clear() {
            if (pcm != null) Arrays.fill(pcm, 0, used, (byte)0);
            count = used = 0;
            notifyAll();
        }

        synchronized void close() {
            closed = true;
            clear();
            pcm = null;
        }
    }

    private final PendingPcm queued = new PendingPcm();
    private final PacketWindow packets = new PacketWindow();
    private static final int MAX_BYTES = 12 * 24000 * 2;
    private static final int CHUNK_BYTES = 65536; // relay's maximum PCM payload per event
    private final Context app;
    private final Handler main;
    // Main thread only. A silent preconnection can acquire one real owner
    // before any text is accepted. Never transfer an active request.
    private Listener listener;
    private boolean claimed;
    private final String fishSpeaker;
    private final DoubaoRealtimeClient socket = new DoubaoRealtimeClient();
    private final FirstAudioTiming timing;
    private final Runnable timeout = this::timedOut;
    private volatile boolean closed, sent, terminal;
    private volatile long relayStartedAt;
    // Main thread only.
    private long videoDeadline;
    private boolean preparing, open, requested, receiving;
    private String pending;

    ScreenSpeechStream(Context app, Handler main, Listener listener, String fishSpeaker) {
        this.fishSpeaker = fishSpeaker;
        timing = BuildConfig.DEBUG && app instanceof VoiceSessionService
                ? new FirstAudioTiming(((VoiceSessionService) app)::traceSpeechStage) : null;
        this.app = app.getApplicationContext();
        this.main = main;
        this.listener = listener;
    }

    boolean claim(Listener previous, Listener next) {
        if (closed || terminal || claimed || requested || listener != previous || next == null || next == previous)
            return false;
        claimed = true;
        listener = next;
        if (open) listener.onReady();
        return true;
    }

    // The relay allows 14 s before its first message. Cover up to 4.2 s
    // before claim plus 8.5 s for a screen read. A preconnection alone
    // sends no answer and starts no synthesis at the provider. speak()
    // replaces this timer with the original first-audio deadline.
    void prepare() {
        if (closed || preparing) return;
        preparing = true;
        main.postDelayed(timeout, 13_000L);
        new Thread(() -> {
            try {
                if (closed) return;
                PersonalVoice.Route route = PersonalVoice.route(app, "/tts", fishSpeaker);
                if (!closed) socket.connectPersonal(route, events);
            } catch (IOException | RuntimeException unavailable) {
                terminal = true;
                main.post(() -> finish(Result.FAILED));
            }
        }, "kw-screen-tts-open").start();
    }

    void speak(String text, boolean onlyRoute, boolean verifiedVideo) {
        if (closed || requested) return;
        requested = true;
        if (text == null || text.length() > 96 || !ConversationTimeline.safe(text)) {
            main.post(() -> finish(Result.FAILED));
            return;
        }
        prepare();
        main.removeCallbacks(timeout);
        // Keep a verified video answer in the race when both providers
        // are slow. Realtime PCM can still win immediately. Never resend.
        int wait = firstAudioMs(onlyRoute, verifiedVideo);
        if (verifiedVideo && !onlyRoute)
            videoDeadline = android.os.SystemClock.uptimeMillis() + wait;
        if (timing != null) timing.arm(wait);
        main.postDelayed(timeout, wait);
        pending = text;
        sendWhenReady();
    }

    // Only local, verified scene replies can fall back to a final caption.
    // Eligibility for the actual turn and grant is checked by the owner.
    static boolean allowVideoCaption(String question, String answer) {
        return question != null && VideoCommentary.accepts(question) && !ScreenQuestion.refused(question)
                && answer != null && answer.length() <= 96 && ConversationTimeline.safe(answer)
                && !ScreenFacts.sensitive(answer);
    }

    static int firstAudioMs(boolean onlyRoute, boolean verifiedVideo) {
        if (onlyRoute && verifiedVideo) return 5500;
        return onlyRoute || verifiedVideo ? 4500 : 2500;
    }

    // The paired relay sends started only when it has already decoded PCM.
    // Reserve at most 800 ms from that marker for one in-flight packet.
    // Never extend silence, a late marker or the mid-stream watchdog.
    static long firstPacketGrace(long deadline, long started, long now) {
        if (started <= 0 || started > deadline || now < deadline) return 0;
        return Math.max(0L, 800L - (now - started));
    }

    private void timedOut() {
        if (!closed && !terminal && !receiving && videoDeadline != 0) {
            long now = android.os.SystemClock.uptimeMillis();
            long extra = firstPacketGrace(videoDeadline, relayStartedAt, now);
            videoDeadline = 0;
            if (extra > 0 && main.postAtTime(timeout, now + extra)) {
                if (timing != null) timing.stage.accept("tts-first-in-flight", android.os.SystemClock.elapsedRealtime());
                return;
            }
        }
        if (timing != null && !closed) {
            long now = android.os.SystemClock.elapsedRealtime();
            if (receiving) timing.stage.accept("tts-timeout-stream", now);
            else timing.timeout(false, now);
        }
        finish(Result.FAILED);
    }

    private void sendWhenReady() {
        if (!open || pending == null || closed || terminal) return;
        String text = pending;
        pending = null;
        new Thread(() -> {
            try {
                String frame = new JSONObject().put("type", "tts.speak").put("text", text).toString();
                // Recheck on the main thread from inside the socket's write lock.
                if (socket.sendText(frame, () -> {
                    sent = !terminal && dispatch(null, 0) && !closed && !terminal;
                    return sent;
                })) return;
            } catch (JSONException | RuntimeException unavailable) { /* Silent fallback. */ }
            main.post(() -> finish(Result.FAILED));
        }, "kw-screen-tts-send").start();
    }

    // Main thread only. A queued batch is a fresh authorization boundary.
    private boolean admit(int totalBytes) {
        if (closed || !listener.allowed()) return false;
        if (closed) return false; // listener may have detached during the check
        if (totalBytes == 0) return true; // permission to send the text
        long wait = packets.next(android.os.SystemClock.uptimeMillis(), totalBytes);
        if (wait == 0) {
            timedOut();
            return false;
        }
        main.removeCallbacks(timeout);
        return main.postDelayed(timeout, wait);
    }

    // Only the write gate and first PCM require a synchronous decision.
    // Release the reader after authorization, before subtitle rendering.
    // The reader may then queue more PCM, never call the listener itself.
    private boolean dispatch(String delta, int totalBytes) {
        if (closed) return false;
        long receivedAt = BuildConfig.DEBUG && delta != null ? android.os.SystemClock.elapsedRealtime() : 0;
        CompletableFuture<Boolean> gate = new CompletableFuture<>();
        if (!main.post(() -> {
            try {
                if (timing != null && !closed && delta != null)
                    timing.main(android.os.SystemClock.elapsedRealtime());
                if (gate.isDone() || !admit(totalBytes)) return;
                if (!gate.complete(true) || delta == null) return;
                receiving = true;
                if (receivedAt != 0) listener.onFirstPacket(receivedAt);
                if (!closed) listener.onAudio(delta);
            } catch (RuntimeException unavailable) {
                finish(Result.FAILED);
            } finally {
                gate.complete(false);
            }
        })) return false;
        try {
            return gate.get(1, TimeUnit.SECONDS);
        } catch (InterruptedException interrupted) {
            Thread.currentThread().interrupt();
        } catch (Exception unavailable) { /* Timeout or revoked owner. */ }
        gate.complete(false);
        return false;
    }

    private void deliverQueued() {
        if (closed) return;
        PendingPcm.Batch batch = queued.take();
        if (batch == null) return;
        try {
            if (admit(batch.total)) listener.onAudio(batch.delta);
            else finish(Result.FAILED);
        } catch (RuntimeException unavailable) {
            finish(Result.FAILED);
        }
    }

    // DoubaoRealtimeClient serializes these callbacks on its reader thread.
    private final DoubaoRealtimeClient.Listener events = new DoubaoRealtimeClient.Listener() {
        private boolean started, ended;
        private int bytes;

        public void onOpen() {
            main.post(() -> {
                if (closed || terminal) return;
                open = true;
                listener.onReady();
                sendWhenReady();
            });
        }

        public void onError(String ignored) { end(Result.FAILED); }
        public void onClosed(int code, String ignored) { end(Result.FAILED); }

        private void end(Result result) {
            if (ended || closed) return;
            terminal = true;
            ended = true;
            // No drain callback re-posts itself. A successful end from this
            // reader is therefore ordered after every accepted PCM batch.
            if (result != Result.COMPLETE) queued.close();
            main.post(() -> finish(result));
        }

        public void onTextMessage(String message) {
            if (ended || closed) return;
            long callbackAt = timing != null && started && bytes == 0
                    ? android.os.SystemClock.elapsedRealtime() : 0;
            if (!sent || message == null || message.length() > 96 * 1024) {
                end(Result.FAILED);
                return;
            }
            try {
                JSONObject event = new JSONObject(message);
                switch (event.optString("type")) {
                    case "error":
                        end(Result.error(sent, started, bytes, event.length(), event.opt("type"), event.opt("message")));
                        return;
                    case "response.output_audio.started":
                        if (started) { end(Result.FAILED); return; }
                        relayStartedAt = android.os.SystemClock.uptimeMillis();
                        started = true;
                        return;
                    case "response.output_audio.delta":
                        Object raw = event.opt("delta");
                        if (started && raw instanceof String && accept((String) raw, callbackAt)) return;
                        break;
                    case "response.output_audio.done":
                        end(started && bytes > 0 ? Result.COMPLETE : Result.FAILED);
                        return;
                    default: break;
                }
            } catch (JSONException | IllegalArgumentException malformed) { /* Reject this stream. */ }
            end(Result.FAILED);
        }

        private boolean accept(String delta, long callbackAt) {
            byte[] pcm = Base64.getDecoder().decode(delta);
            try {
                if (pcm.length == 0 || (pcm.length & 1) != 0 || pcm.length > CHUNK_BYTES
                        || bytes + pcm.length > MAX_BYTES
                        || !Base64.getEncoder().encodeToString(pcm).equals(delta)) return false;
                boolean first = bytes == 0;
                if (timing != null && first) timing.wire(callbackAt);
                bytes += pcm.length;
                if (first) return dispatch(delta, bytes);
                int accepted = queued.offer(pcm, bytes);
                return accepted == 0 || (accepted == 1 && main.post(ScreenSpeechStream.this::deliverQueued));
            } catch (InterruptedException interrupted) {
                Thread.currentThread().interrupt();
                return false;
            } finally {
                Arrays.fill(pcm, (byte) 0);
            }
        }
    };

    private void finish(Result result) {
        if (closed) return;
        close();
        listener.onEnd(result);
    }

    void close() {
        if (closed) return;
        closed = true;
        queued.close();
        pending = null;
        main.removeCallbacks(timeout);
        new Thread(socket::close, "kw-screen-tts-close").start();
    }
}
