package com.keepwork.mobile;

import android.content.Context;
import android.media.AudioAttributes;
import android.media.AudioFormat;
import android.media.AudioTrack;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.util.Base64;
import java.io.IOException;
import java.net.URI;
import java.util.UUID;
import java.util.concurrent.ArrayBlockingQueue;
import java.util.concurrent.FutureTask;
import java.util.concurrent.TimeUnit;
import java.util.function.BooleanSupplier;
import java.util.function.Consumer;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** One personal streaming TTS or muted Keepwork readout. No capture, history, tools or retries. */
final class DragonNarrator {
    private static final String OPEN = "@open";
    private static final int RATE = 24000;
    private static final int START_MS = 15000;
    private static final int MAX_MS = 90000;
    private final Context app;
    private final DragonVoice.Profile profile;
    private final boolean personal;
    private volatile String failureHint;
    private final String text;
    private final BooleanSupplier allowed;
    private final Consumer<Boolean> finished;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final Runnable timeout = () -> complete(false);
    private final DoubaoRealtimeClient.RealtimeAuthProvider auth = DoubaoRealtimeClient.activeAuthProvider();
    private final DoubaoRealtimeClient client = new DoubaoRealtimeClient();
    private final ArrayBlockingQueue<String> events = new ArrayBlockingQueue<>(64);
    private volatile boolean stopped;
    private boolean started;
    private Runnable audioStart;
    private boolean firstWrite = true;

    DragonNarrator(Context context, DragonVoice.Profile profile, String text, Consumer<Boolean> finished) {
        this(context, profile, text, () -> true, finished);
    }

    DragonNarrator(Context context, DragonVoice.Profile profile, String text, BooleanSupplier allowed,
                   Consumer<Boolean> finished) {
        this.app = context.getApplicationContext();
        this.profile = profile;
        this.personal = profile != null && profile.personal();
        this.failureHint = profile != null && profile.fishSpeaker != null
                ? "大肥鱼语音暂不可用，请检查个人中继、音色 ID 和 TTS 3.0 权限"
                : personal ? "个人播报失败，请检查中继和 TTS 3.0 权限，已保留文字"
                : "小龙女语音暂不可用，已保留文字";
        this.text = text;
        this.allowed = allowed;
        this.finished = finished;
    }

    void onAudioStart(Runnable callback) { audioStart = callback; }
    String failureHint() { return failureHint; }

    void start() {
        if (started || stopped) return;
        started = true;
        try {
            String token = auth.resolveToken(app);
            if (token != null && !token.isEmpty() && !CompanionSession.loginExpired(token)
                    && text != null && text.length() <= 512 && ConversationTimeline.safe(text)
                    && profile != null && !profile.voice.isEmpty() && allowed.getAsBoolean()) {
                main.postDelayed(timeout, START_MS);
                new Thread(() -> run(token), "kw-read-reply").start();
                return;
            }
        } catch (RuntimeException unavailable) { /* No account or service. */ }
        main.post(timeout);
    }

    // Main thread only. Wake the audio worker immediately, even if no more frames arrive.
    void stop() {
        if (stopped) return;
        stopped = true;
        main.removeCallbacks(timeout);
        events.clear();
        events.offer("");
        // A socket write may be blocked. A submitted ticket POST must still resolve for cleanup.
        new Thread(client::close, "kw-read-close").start();
    }

    private void complete(boolean success) {
        if (stopped) return;
        stop();
        finished.accept(success);
    }

    private void run(String token) {
        String task = "and-" + UUID.randomUUID().toString().replace("-", "");
        String room = "pet-" + task.substring(0, 12);
        boolean success = false;
        boolean requestStarted = false;
        try {
            if (stopped) return;
            if (personal) {
                PersonalVoice.Route route;
                try {
                    route = PersonalVoice.route(app, "/tts", profile.fishSpeaker);
                } catch (IOException unpaired) {
                    failureHint = DoubaoRealtimeClient.PAIR_VOICE;
                    return;
                }
                if (stopped) return;
                client.connectPersonal(route, listener);
                success = read(token);
                return;
            }
            VoiceWarmup.attach(app, client);
            if (stopped) return;
            requestStarted = true;
            DoubaoRealtimeClient.Ticket ticket = auth.requestStartTicket(app, token, task, room,
                    profile.voice, "", () -> !stopped, ignored -> {});
            if (stopped || !trusted(ticket.wsUrl)) return;
            client.connect(ticket.wsUrl, listener);
            success = read(token);
        } catch (Exception unavailable) {
            // Never include the ticket, response, user text or a transport exception in diagnostics.
        } finally {
            boolean result = success;
            main.post(() -> complete(result));
            // Use the original identity even after logout, timeout or a late ticket. A failed
            // start response can also mean that the server created a task before the link broke.
            if (requestStarted) auth.requestStopTicket(app, token, task, room);
        }
    }

    private static boolean trusted(String address) {
        URI expected = URI.create(BuildConfig.REALTIME_WS_URL), actual = URI.create(address);
        return "wss".equalsIgnoreCase(actual.getScheme()) && actual.getHost() != null
                && actual.getHost().equalsIgnoreCase(expected.getHost())
                && (actual.getPort() == -1 ? 443 : actual.getPort()) == (expected.getPort() == -1 ? 443 : expected.getPort())
                && expected.getRawPath().equals(actual.getRawPath())
                && actual.getRawUserInfo() == null && actual.getRawFragment() == null;
    }

    // Bounded backpressure, including when synthesis gets ahead of the playback head.
    private final DoubaoRealtimeClient.Listener listener = new DoubaoRealtimeClient.Listener() {
        public void onOpen() { if (personal) onTextMessage(OPEN); }
        public void onError(String message) {
            if (personal && (DoubaoRealtimeClient.PAIR_VOICE.equals(message)
                    || DoubaoRealtimeClient.VOICE_LIMIT.equals(message)
                    || DoubaoRealtimeClient.VOICE_OFFLINE.equals(message))) failureHint = message;
            onTextMessage("");
        }
        public void onClosed(int code, String ignored) { onTextMessage(""); }
        public void onTextMessage(String value) {
            if (value.length() > 256 * 1024) value = "";
            try {
                while (!stopped && !events.offer(value, 50, TimeUnit.MILLISECONDS)) {}
            } catch (InterruptedException interrupted) {
                Thread.currentThread().interrupt();
                main.post(timeout);
            }
        }
    };

    private JSONObject create() throws JSONException {
        JSONObject audio = new JSONObject()
                .put("input", new JSONObject().put("format",
                        new JSONObject().put("type", "pcm").put("sample_rate", 16000)))
                .put("output", new JSONObject().put("format",
                        new JSONObject().put("type", "pcm").put("sample_rate", RATE)).put("voice", profile.voice));
        JSONObject frame = new JSONObject().put("type", "session.create").put("session",
                new JSONObject().put("model", "1.2.6.1").put("audio", audio).put("tools", new JSONArray()));
        profile.apply(frame);
        return frame;
    }

    private void send(JSONObject frame) throws IOException {
        if (!client.sendText(frame.toString(), () -> !stopped)) throw new IOException();
    }

    // Login and the workspace grant can change during the handshake. Check on the UI thread
    // immediately before the only frame containing any task content.
    private boolean maySpeak(String token) throws Exception {
        FutureTask<Boolean> check = new FutureTask<>(() -> !stopped && allowed.getAsBoolean()
                && token.equals(auth.resolveToken(app)) && !CompanionSession.loginExpired(token));
        main.post(check);
        return check.get(3, TimeUnit.SECONDS);
    }

    private boolean read(String token) throws Exception {
        boolean created = false, sent = false, speaking = false;
        String response = "";
        RealtimePCMStream decoder = personal ? new RealtimePCMStream(RealtimePCMStream.Format.INT16)
                : new RealtimePCMStream();
        AudioTrack track = null;
        int frames = 0;
        try {
            if (personal) {
                // This route has no gateway.ready or session. Send just one vetted utterance.
                if (!OPEN.equals(events.poll(START_MS, TimeUnit.MILLISECONDS)) || stopped || !maySpeak(token)) return false;
                send(new JSONObject().put("type", "tts.speak").put("text", text));
                sent = true;
                if (stopped) return false;
                track = openTrack();
            }
            while (!stopped) {
                String json = events.poll(speaking ? 8 : 15, TimeUnit.SECONDS);
                if (stopped || json == null || json.isEmpty()) return false;
                JSONObject event = new JSONObject(json);
                String type = event.optString("type", "");
                if (personal && !type.startsWith("response.output_audio.")) return false;
                if (type.startsWith("response.output_audio.")) {
                    if (!sent) return false;
                    JSONObject nested = event.optJSONObject("response");
                    String id = event.optString("response_id", "");
                    if (id.isEmpty() && nested != null) id = nested.optString("id", "");
                    if (response.isEmpty()) response = id;
                    if (!id.isEmpty() && !id.equals(response)) return false;
                }
                switch (type) {
                    case "gateway.ready":
                        if (!sent && !created && event.optBoolean("client_session_init", true)) {
                            send(create());
                            created = true;
                        }
                        break;
                    case "session.created":
                    case "session.updated":
                        if (profile.rejects(event)) return false;
                        if (sent) break;
                        send(new JSONObject().put("type", "input_audio_mute.commit"));
                        if (!maySpeak(token)) return false;
                        send(new JSONObject().put("type", "speech_text_buffer.commit").put("text", text));
                        sent = true;
                        // Set up the stream while the gateway renders the first sentence.
                        track = openTrack();
                        break;
                    case "response.output_audio.started":
                        if (personal && speaking) return false;
                        speaking = true;
                        break;
                    case "response.output_audio.delta":
                        if (!speaking) return false;
                        byte[] pcm = decoder.decode(Base64.decode(event.getString("delta"), Base64.DEFAULT));
                        if (pcm.length == 0) break;
                        frames += write(track, pcm);
                        break;
                    case "response.output_audio.done":
                        if (!speaking || track == null) return false;
                        frames += write(track, decoder.finish());
                        return drain(track, frames);
                    case "response.canceled":
                    case "response.function_call_arguments.done":
                    case "error":
                        return false;
                    default:
                        if (personal) return false;
                }
            }
            return false;
        } finally {
            if (track != null) {
                try { track.pause(); track.flush(); } catch (RuntimeException ignored) {}
                track.release();
            }
        }
    }

    private static AudioTrack openTrack() {
        int min = AudioTrack.getMinBufferSize(RATE, AudioFormat.CHANNEL_OUT_MONO, AudioFormat.ENCODING_PCM_16BIT);
        AudioTrack track = new AudioTrack.Builder()
                .setAudioAttributes(new AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_ASSISTANT)
                        .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build())
                .setAudioFormat(new AudioFormat.Builder().setSampleRate(RATE).setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                        .setChannelMask(AudioFormat.CHANNEL_OUT_MONO).build())
                .setTransferMode(AudioTrack.MODE_STREAM).setPerformanceMode(AudioTrack.PERFORMANCE_MODE_LOW_LATENCY)
                .setBufferSizeInBytes(Math.max(min, 3840)).build();
        try {
            track.play();
            return track;
        } catch (RuntimeException failure) {
            track.release();
            throw failure;
        }
    }

    // Nonblocking writes keep cancellation independent of audio driver backpressure.
    private int write(AudioTrack track, byte[] pcm) throws Exception {
        int offset = 0;
        long lastWrite = SystemClock.elapsedRealtime();
        while (!stopped && offset < pcm.length) {
            int sent = track.write(pcm, offset, pcm.length - offset, AudioTrack.WRITE_NON_BLOCKING);
            if (sent < 0 || (sent & 1) != 0) throw new IOException();
            if (sent == 0) {
                if (SystemClock.elapsedRealtime() - lastWrite > 2000) throw new IOException();
                Thread.sleep(5);
            } else {
                offset += sent;
                lastWrite = SystemClock.elapsedRealtime();
                if (firstWrite) {
                    firstWrite = false;
                    main.post(() -> {
                        if (stopped) return;
                        main.removeCallbacks(timeout);
                        main.postDelayed(timeout, MAX_MS);
                        if (audioStart != null) audioStart.run();
                    });
                }
            }
        }
        return offset / 2;
    }

    private boolean drain(AudioTrack track, int frames) throws Exception {
        // Very short utterances on older tracks may never meet the start threshold.
        int padding = track.getBufferSizeInFrames() - frames;
        if (padding > 0) write(track, new byte[padding * 2]);
        long deadline = SystemClock.elapsedRealtime() + 2000;
        while (!stopped && track.getPlaybackHeadPosition() < frames) {
            if (SystemClock.elapsedRealtime() >= deadline) return false;
            Thread.sleep(5);
        }
        return !stopped && frames > 0;
    }
}
