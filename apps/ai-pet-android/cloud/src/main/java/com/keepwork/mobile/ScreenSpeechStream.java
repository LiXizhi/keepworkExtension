package com.keepwork.mobile;

import android.content.Context;
import android.os.Handler;
import java.io.IOException;
import java.util.Arrays;
import java.util.Base64;
import java.util.concurrent.FutureTask;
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
        void onEnd(boolean success);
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
            if (firstWait == 2500) stage.accept("tts-timeout-2500", at);
        }
    }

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
    // Main thread only.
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

    // The relay waits up to eight seconds for its first message. Opening this
    // socket alone sends no answer and starts no synthesis at the provider.
    void prepare() {
        if (closed || preparing) return;
        preparing = true;
        main.postDelayed(timeout, 7500);
        new Thread(() -> {
            try {
                if (closed) return;
                PersonalVoice.Route route = PersonalVoice.route(app, "/tts", fishSpeaker);
                if (!closed) socket.connectPersonal(route, events);
            } catch (IOException | RuntimeException unavailable) {
                terminal = true;
                main.post(() -> finish(false));
            }
        }, "kw-screen-tts-open").start();
    }

    void speak(String text, boolean onlyRoute, boolean verifiedVideo) {
        if (closed || requested) return;
        requested = true;
        if (text == null || text.length() > 96 || !ConversationTimeline.safe(text)) {
            main.post(() -> finish(false));
            return;
        }
        prepare();
        main.removeCallbacks(timeout);
        // Keep a verified video answer in the race when both providers
        // are slow. Realtime PCM can still win immediately. Never resend.
        int wait = firstAudioMs(onlyRoute, verifiedVideo);
        if (timing != null) timing.arm(wait);
        main.postDelayed(timeout, wait);
        pending = text;
        sendWhenReady();
    }

    static int firstAudioMs(boolean onlyRoute, boolean verifiedVideo) {
        return onlyRoute || verifiedVideo ? 4500 : 2500;
    }

    private void timedOut() {
        if (timing != null && !closed) timing.timeout(receiving, android.os.SystemClock.elapsedRealtime());
        finish(false);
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
                    sent = !terminal && dispatch(null) && !closed && !terminal;
                    return sent;
                })) return;
            } catch (JSONException | RuntimeException unavailable) { /* Silent fallback. */ }
            main.post(() -> finish(false));
        }, "kw-screen-tts-send").start();
    }

    // Only one delivery can be outstanding. A stalled UI backpressures the
    // WebSocket reader instead of accumulating PCM in the main message queue.
    private boolean dispatch(String delta) {
        if (closed) return false;
        long receivedAt = BuildConfig.DEBUG && delta != null ? android.os.SystemClock.elapsedRealtime() : 0;
        FutureTask<Boolean> task = new FutureTask<>(() -> {
            if (timing != null && !closed && delta != null && !receiving)
                timing.main(android.os.SystemClock.elapsedRealtime());
            if (closed || !listener.allowed()) return false;
            if (!closed && delta != null) {
                if (!receiving) {
                    receiving = true;
                    if (receivedAt != 0) listener.onFirstPacket(receivedAt);
                    main.removeCallbacks(timeout);
                    main.postDelayed(timeout, 12000);
                }
                listener.onAudio(delta);
            }
            return !closed;
        });
        if (!main.post(task)) return false;
        try {
            return task.get(1, TimeUnit.SECONDS);
        } catch (InterruptedException interrupted) {
            Thread.currentThread().interrupt();
        } catch (Exception unavailable) { /* Timeout or revoked owner. */ }
        task.cancel(false);
        return false;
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

        public void onError(String ignored) { end(false); }
        public void onClosed(int code, String ignored) { end(false); }

        private void end(boolean success) {
            if (ended || closed) return;
            terminal = true;
            ended = true;
            main.post(() -> finish(success));
        }

        public void onTextMessage(String message) {
            if (ended || closed) return;
            long callbackAt = timing != null && started && bytes == 0
                    ? android.os.SystemClock.elapsedRealtime() : 0;
            if (!sent || message == null || message.length() > 96 * 1024) {
                end(false);
                return;
            }
            try {
                JSONObject event = new JSONObject(message);
                switch (event.optString("type")) {
                    case "response.output_audio.started":
                        if (started) end(false);
                        started = true;
                        return;
                    case "response.output_audio.delta":
                        Object raw = event.opt("delta");
                        if (started && raw instanceof String && accept((String) raw, callbackAt)) return;
                        break;
                    case "response.output_audio.done":
                        end(started && bytes > 0);
                        return;
                    default: break;
                }
            } catch (JSONException | IllegalArgumentException malformed) { /* Reject this stream. */ }
            end(false);
        }

        private boolean accept(String delta, long callbackAt) {
            byte[] pcm = Base64.getDecoder().decode(delta);
            try {
                if (pcm.length == 0 || (pcm.length & 1) != 0 || pcm.length > CHUNK_BYTES
                        || bytes + pcm.length > MAX_BYTES
                        || !Base64.getEncoder().encodeToString(pcm).equals(delta)) return false;
                if (timing != null && bytes == 0) timing.wire(callbackAt);
                bytes += pcm.length;
            } finally {
                Arrays.fill(pcm, (byte) 0);
            }
            return dispatch(delta);
        }
    };

    private void finish(boolean success) {
        if (closed) return;
        close();
        listener.onEnd(success);
    }

    void close() {
        if (closed) return;
        closed = true;
        pending = null;
        main.removeCallbacks(timeout);
        new Thread(socket::close, "kw-screen-tts-close").start();
    }
}
