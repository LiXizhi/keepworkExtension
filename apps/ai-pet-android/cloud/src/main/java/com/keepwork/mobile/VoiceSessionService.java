package com.keepwork.mobile;

import android.Manifest;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.PackageManager;
import android.content.pm.ServiceInfo;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioFormat;
import android.media.AudioManager;
import android.media.AudioRecord;
import android.media.AudioTrack;
import android.media.MediaRecorder;
import android.media.audiofx.AcousticEchoCanceler;
import android.media.audiofx.NoiseSuppressor;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.PowerManager;
import android.os.SystemClock;
import android.util.Base64;
import org.json.JSONArray;
import org.json.JSONObject;
import java.util.UUID;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Android 14/15 compliant `microphone` foreground service owning a user-started
 * continuous background & lock-screen Keepwork Doubao S2S 3.0 Pro voice session.
 */
public final class VoiceSessionService extends Service {
    static final String ACTION_START = "com.keepwork.mobile.voice.START";
    static final String ACTION_STOP = "com.keepwork.mobile.voice.STOP";
    static final String ACTION_TOGGLE_MUTE = "com.keepwork.mobile.voice.TOGGLE_MUTE";
    static final String ACTION_RESUME = "com.keepwork.mobile.voice.RESUME";
    static final String ACTION_BARGE_IN = "com.keepwork.mobile.voice.BARGE_IN";
    static final String ACTION_SEND_TEXT = "com.keepwork.mobile.voice.SEND_TEXT";
    static final String EXTRA_TEXT = "text";
    static final String EXTRA_VOICE = "voice";

    private static final String CHANNEL_ID = "baifan_realtime_voice";
    private static final int NOTIFICATION_ID = 4201;

    interface StateListener {
        void onVoiceState(String state, boolean active, boolean muted, boolean paused,
                          String statusLine, String liveUser, String liveAi, float rms);
    }

    private static volatile VoiceSessionService instance;
    private static volatile StateListener uiListener;
    private static volatile String lastStatusLine = "";

    static void setListener(StateListener listener) {
        uiListener = listener;
        VoiceSessionService svc = instance;
        if (svc != null && listener != null) {
            svc.notifyUi();
        } else if (listener != null && lastStatusLine != null && !lastStatusLine.isEmpty()) {
            listener.onVoiceState("idle", false, false, false, lastStatusLine, "", "", 0f);
        }
    }

    static String lastStatusLine() {
        return lastStatusLine == null ? "" : lastStatusLine;
    }

    static boolean isRunning() {
        return instance != null && instance.active.get();
    }

    private final Handler main = new Handler(Looper.getMainLooper());
    private final ExecutorService workers = Executors.newCachedThreadPool();
    private final AtomicBoolean active = new AtomicBoolean(false);
    private final AtomicBoolean captureLoopRunning = new AtomicBoolean(false);
    private final String arbiterOwnerId = "and-realtime-" + UUID.randomUUID();
    private DoubaoRealtimeClient.RealtimeAuthProvider authProvider = DoubaoRealtimeClient.activeAuthProvider();

    private long rustHandle = 0L;
    private DoubaoRealtimeClient wsClient;
    private DoubaoRealtimeClient.Ticket activeTicket;
    private String activeToken = "";
    private RelayStore relayStore;
    private volatile long lastVoiceActivityElapsedMs = 0L;

    private final Runnable idleWatchdog = new Runnable() {
        @Override
        public void run() {
            if (!active.get()) return;
            if (!paused && rustHandle != 0L) {
                feedLocalEvent("{\"type\":\"tick_idle\",\"nowMs\":" + SystemClock.elapsedRealtime() + "}");
            }
            if (active.get()) {
                main.postDelayed(this, 5000L);
            }
        }
    };

    private AudioRecord audioRecord;
    private AcousticEchoCanceler aec;
    private NoiseSuppressor ns;
    private AudioTrack audioTrack;
    private AudioManager audioManager;
    private AudioFocusRequest focusRequest;
    private PowerManager.WakeLock wakeLock;

    private volatile String state = "idle";
    private volatile boolean muted = false;
    private volatile boolean paused = false;
    private volatile String statusLine = "豆包实时语音未启动";
    private volatile String liveUser = "";
    private volatile String liveAi = "";
    private volatile float lastRms = 0f;
    private volatile long playbackGeneration = 0L;
    private int bargeInFrames = 0;

    private final BroadcastReceiver noisyReceiver = new BroadcastReceiver() {
        @Override
        public void onReceive(Context context, Intent intent) {
            if (AudioManager.ACTION_AUDIO_BECOMING_NOISY.equals(intent.getAction()) && active.get()) {
                pauseForInterruption("route_changed");
            }
        }
    };

    private final AudioManager.OnAudioFocusChangeListener focusListener = change -> {
        if (!active.get()) return;
        if (change == AudioManager.AUDIOFOCUS_LOSS || change == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT) {
            // Phone call or competing recorder: pause capture & require deliberate user resume.
            pauseForInterruption("audio_focus_loss");
        }
    };

    @Override
    public void onCreate() {
        super.onCreate();
        instance = this;
        relayStore = new RelayStore(this);
        audioManager = (AudioManager) getSystemService(AUDIO_SERVICE);
        ensureChannel();
        IntentFilter noisy = new IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY);
        if (Build.VERSION.SDK_INT >= 33) {
            registerReceiver(noisyReceiver, noisy, Context.RECEIVER_NOT_EXPORTED);
        } else {
            registerReceiver(noisyReceiver, noisy);
        }
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        String action = intent == null ? "" : intent.getAction();
        if (ACTION_STOP.equals(action)) {
            stopSessionAndService();
            return START_NOT_STICKY;
        }
        if (ACTION_TOGGLE_MUTE.equals(action)) {
            if (active.get()) {
                muted = !muted;
                feedLocalEvent("{\"type\":\"set_muted\",\"muted\":" + muted + "}");
                statusLine = muted ? "已静音（保持后台通话）" : "豆包实时语音通话中（锁屏/后台持续监听）";
                updateNotification();
                notifyUi();
            }
            return START_NOT_STICKY;
        }
        if (ACTION_BARGE_IN.equals(action)) {
            if (active.get()) {
                feedLocalEvent("{\"type\":\"local_barge_in\"}");
            }
            return START_NOT_STICKY;
        }
        if (ACTION_RESUME.equals(action)) {
            if (active.get() && paused) {
                paused = false;
                startAudioPipeline();
                feedLocalEvent("{\"type\":\"resume_by_user\"}");
                statusLine = "已恢复实时语音通话";
                updateNotification();
                notifyUi();
            }
            return START_NOT_STICKY;
        }
        if (ACTION_SEND_TEXT.equals(action)) {
            String text = intent.getStringExtra(EXTRA_TEXT);
            if (active.get() && text != null && !text.trim().isEmpty()) {
                try {
                    feedLocalEvent(new JSONObject().put("type", "send_text").put("text", text.trim()).toString());
                } catch (Exception ignored) {
                }
            }
            return START_NOT_STICKY;
        }
        if (ACTION_START.equals(action)) {
            if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
                statusLine = "缺少麦克风权限，无法启动后台实时通话";
                notifyUi();
                stopSelf();
                return START_NOT_STICKY;
            }
            startForegroundCompat();
            if (!active.compareAndSet(false, true)) {
                return START_NOT_STICKY;
            }
            VoiceArbiter.shared().acquireRealtimeCall(arbiterOwnerId, () -> {
                if (active.get()) {
                    pauseForInterruption("switched_to_dictation");
                }
            });
            String voice = intent.getStringExtra(EXTRA_VOICE);
            if (voice == null || voice.trim().isEmpty()) voice = BuildConfig.REALTIME_DEFAULT_VOICE;
            final String chosenVoice = voice;
            workers.execute(() -> connectSession(chosenVoice));
        }
        return START_NOT_STICKY;
    }

    private void connectSession(String voice) {
        try {
            authProvider = DoubaoRealtimeClient.activeAuthProvider();
            state = "starting";
            statusLine = "正在连接实时语音网关…";
            notifyUi();

            String token = authProvider.resolveToken(this);
            activeToken = token;
            String taskId = "and-" + UUID.randomUUID().toString().replace("-", "");
            String roomId = "pet-" + taskId.substring(0, 12);

            RelayStore.HostProfile activeHost = relayStore.activeHost();
            boolean hasMac = activeHost != null;
            String vaultInstructions = hasMac ? RelayClient.fetchVaultContext(activeHost) : "";

            DoubaoRealtimeClient.Ticket ticket = authProvider.requestStartTicket(
                    token, taskId, roomId, voice, vaultInstructions);
            activeTicket = ticket;

            JSONObject cfgObj = new JSONObject()
                    .put("protocol", BuildConfig.REALTIME_PROTOCOL)
                    .put("model", "1.2.6.1")
                    .put("voice", voice)
                    .put("enableMacTools", hasMac)
                    .put("idleSilenceWarnSecs", BuildConfig.REALTIME_IDLE_SILENCE_WARN_SECS)
                    .put("idleSilencePauseSecs", BuildConfig.REALTIME_IDLE_SILENCE_PAUSE_SECS)
                    .put("maxSessionMins", BuildConfig.REALTIME_MAX_SESSION_MINS)
                    .put("startedAtMs", SystemClock.elapsedRealtime());
            if (!vaultInstructions.isEmpty()) {
                cfgObj.put("instructions", vaultInstructions);
            }
            String cfg = cfgObj.toString();
            rustHandle = RealtimeCoreBridge.create(cfg);
            if (rustHandle == 0L) throw new IllegalStateException("初始化共享语音核心失败");

            acquireWakeLock();
            startAudioPipeline();
            main.removeCallbacks(idleWatchdog);
            main.postDelayed(idleWatchdog, 5000L);

            wsClient = new DoubaoRealtimeClient();
            wsClient.connect(ticket.wsUrl, new DoubaoRealtimeClient.Listener() {
                @Override
                public void onOpen() {
                    statusLine = "已连接实时语音网关，等待会话就绪…";
                    notifyUi();
                }

                @Override
                public void onTextMessage(String text) {
                    if (rustHandle == 0L) return;
                    String out = RealtimeCoreBridge.feedServerJson(rustHandle, text);
                    if (out != null) applyRustEnvelope(out);
                }

                @Override
                public void onClosed(int code, String reason) {
                    if (active.get()) {
                        statusLine = "语音连接已断开（" + code + "）" + (reason == null ? "" : " " + reason);
                        pauseForInterruption("network_closed");
                    }
                }

                @Override
                public void onError(String message) {
                    if (active.get()) {
                        statusLine = "语音错误：" + message;
                        pauseForInterruption("network_error");
                    }
                }
            });
        } catch (Exception e) {
            String errMsg = e.getMessage() == null ? "启动豆包实时语音失败" : e.getMessage();
            android.util.Log.w("VoiceSessionService", "connectSession failed: " + errMsg);
            stopSessionAndService(errMsg);
        }
    }

    private void feedLocalEvent(String json) {
        long h = rustHandle;
        if (h == 0L) return;
        String out = RealtimeCoreBridge.feedLocalEvent(h, json);
        if (out != null) applyRustEnvelope(out);
    }

    private void applyRustEnvelope(String jsonStr) {
        try {
            JSONObject obj = new JSONObject(jsonStr);
            state = obj.optString("state", state);
            muted = obj.optBoolean("muted", muted);

            JSONArray txList = obj.optJSONArray("tx");
            if (txList != null && wsClient != null) {
                for (int i = 0; i < txList.length(); i++) {
                    JSONObject frame = txList.optJSONObject(i);
                    if (frame != null) wsClient.sendText(frame.toString());
                }
            }

            JSONArray actions = obj.optJSONArray("actions");
            if (actions != null) {
                for (int i = 0; i < actions.length(); i++) {
                    JSONObject a = actions.optJSONObject(i);
                    if (a != null) handleRustAction(a);
                }
            }
            updateNotification();
            notifyUi();
        } catch (Exception ignored) {
        }
    }

    private void handleRustAction(JSONObject action) {
        String kind = action.optString("type", "");
        switch (kind) {
            case "session_ready":
                statusLine = "豆包实时语音通话中（锁屏/切后台保持监听）";
                break;
            case "stop_and_flush_playback":
                playbackGeneration = action.optLong("generation", playbackGeneration + 1);
                flushPlayback();
                break;
            case "audio_pcm24k_b64":
                long gen = action.optLong("generation", playbackGeneration);
                if (gen == playbackGeneration) {
                    String b64 = action.optString("delta", "");
                    if (!b64.isEmpty()) {
                        byte[] pcm = Base64.decode(b64, Base64.DEFAULT);
                        writePlaybackPcm(pcm);
                    }
                }
                break;
            case "subtitle":
                boolean isUser = action.optBoolean("isUser", false);
                boolean definite = action.optBoolean("definite", false);
                String text = action.optString("text", "");
                if (isUser) {
                    liveUser = definite ? "" : text;
                } else {
                    liveAi = definite ? "" : text;
                }
                break;
            case "mac_tool_call":
                String callId = action.optString("call_id", "");
                String name = action.optString("name", "");
                JSONObject args = action.optJSONObject("arguments");
                if (!callId.isEmpty() && !name.isEmpty()) {
                    workers.execute(() -> executeMacToolCall(callId, name, args != null ? args : new JSONObject()));
                }
                break;
            case "pause_capture":
                paused = true;
                stopAudioPipeline();
                break;
            case "idle_silence_warning":
                int pauseIn = action.optInt("pauseInSecs", 60);
                statusLine = "已持续静音较久，" + pauseIn + " 秒内无语音将自动断开以节省额度";
                break;
            case "idle_silence_paused":
                int idleSecs = action.optInt("idleSecs", BuildConfig.REALTIME_IDLE_SILENCE_PAUSE_SECS);
                main.post(() -> stopSessionAndService("连续静音超过 " + idleSecs + " 秒，已自动断开实时通话并释放麦克风"));
                break;
            case "session_limit_warning":
                int remain = action.optInt("remainingSecs", 60);
                statusLine = "本次实时通话即将达到时长上限，约 " + remain + " 秒后自动结束";
                break;
            case "session_limit_reached":
                int maxMins = action.optInt("maxSessionMins", BuildConfig.REALTIME_MAX_SESSION_MINS);
                main.post(() -> stopSessionAndService("单次实时通话已达 " + maxMins + " 分钟上限，已安全断开并释放麦克风"));
                break;
            case "close_transport":
                String closeReason = action.optString("reason", "");
                if ("idle_silence".equals(closeReason) || "max_session_reached".equals(closeReason)) {
                    DoubaoRealtimeClient client = wsClient;
                    if (client != null) {
                        wsClient = null;
                        client.close();
                    }
                }
                break;
            case "error":
                statusLine = "语音错误：" + action.optString("message", "服务异常");
                break;
            default:
                break;
        }
    }

    private void executeMacToolCall(String callId, String name, JSONObject args) {
        JSONObject result = new JSONObject();
        try {
            RelayStore.HostProfile host = relayStore.activeHost();
            if (host == null) {
                result.put("ok", false).put("error", "尚未配对远程 Mac 电脑");
            } else if ("mac_control".equals(name) || "mac_apps".equals(name) || "mac_ui".equals(name)
                    || "computer_use".equals(name) || "take_screenshot".equals(name)) {
                JSONObject callArgs = new JSONObject(args.toString());
                if ("take_screenshot".equals(name)) {
                    callArgs.put("tool", "computer_use").put("action", "screenshot");
                } else if (!"mac_control".equals(name)) {
                    callArgs.put("tool", name);
                }
                result = RelayClient.submitMacAction(host, callArgs);
                String st = result.optString("status", "");
                if ("pending_approval".equals(st) || "approval_required".equals(st)) {
                    RelayClient.MacApproval apr = RelayClient.MacApproval.fromJson(result.optJSONObject("approval"));
                    if (apr != null) {
                        PetOverlayService.addMacApprovalFromVoice(apr);
                    }
                } else if (result.has("imageBase64")) {
                    PetOverlayService.setMacScreenshotFromVoice(result.optString("imageBase64", ""));
                }
            } else if ("mac_agent_task".equals(name) || "dispatch_coding_agent".equals(name)) {
                String prompt = args.optString("prompt", args.optString("text", "")).trim();
                if (prompt.isEmpty()) {
                    result.put("ok", false).put("error", "缺少任务指令 prompt");
                } else {
                    PetOverlayService.submitTaskFromVoice(prompt);
                    RelayClient.postVaultReceipt(host, "Android 语音派发 Mac 任务", prompt, "determined");
                    result.put("ok", true).put("dispatched", true).put("prompt", prompt);
                }
            } else {
                result.put("ok", false).put("error", "未知工具：" + name);
            }
        } catch (Exception e) {
            try {
                result.put("ok", false).put("error", e.getMessage() == null ? "执行失败" : e.getMessage());
            } catch (Exception ignored) {
            }
        }
        try {
            String ev = new JSONObject()
                    .put("type", "tool_result")
                    .put("call_id", callId)
                    .put("result", result)
                    .toString();
            feedLocalEvent(ev);
        } catch (Exception ignored) {
        }
    }

    private void startAudioPipeline() {
        stopAudioPipeline();
        requestAudioFocus();

        int minRec = AudioRecord.getMinBufferSize(16000, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT);
        int recBuf = Math.max(minRec * 2, 3200);
        try {
            audioRecord = new AudioRecord(
                    MediaRecorder.AudioSource.VOICE_COMMUNICATION,
                    16000,
                    AudioFormat.CHANNEL_IN_MONO,
                    AudioFormat.ENCODING_PCM_16BIT,
                    recBuf
            );
            int sessionId = audioRecord.getAudioSessionId();
            if (AcousticEchoCanceler.isAvailable()) {
                aec = AcousticEchoCanceler.create(sessionId);
                if (aec != null) aec.setEnabled(true);
            }
            if (NoiseSuppressor.isAvailable()) {
                ns = NoiseSuppressor.create(sessionId);
                if (ns != null) ns.setEnabled(true);
            }
            audioRecord.startRecording();
        } catch (SecurityException se) {
            statusLine = "麦克风权限被拒绝";
            return;
        }

        int minPlay = AudioTrack.getMinBufferSize(24000, AudioFormat.CHANNEL_OUT_MONO, AudioFormat.ENCODING_PCM_16BIT);
        AudioTrack.Builder tb = new AudioTrack.Builder()
                .setAudioAttributes(new AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
                        .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                        .build())
                .setAudioFormat(new AudioFormat.Builder()
                        .setSampleRate(24000)
                        .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                        .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                        .build())
                .setBufferSizeInBytes(Math.max(minPlay * 2, 4800))
                .setTransferMode(AudioTrack.MODE_STREAM);
        if (Build.VERSION.SDK_INT >= 26) {
            tb.setPerformanceMode(AudioTrack.PERFORMANCE_MODE_LOW_LATENCY);
        }
        audioTrack = tb.build();
        audioTrack.play();

        captureLoopRunning.set(true);
        workers.execute(() -> {
            byte[] chunk = new byte[1280]; // 40ms @ 16kHz mono PCM16LE
            while (captureLoopRunning.get() && active.get() && !paused) {
                AudioRecord rec = audioRecord;
                if (rec == null) break;
                int n = rec.read(chunk, 0, chunk.length);
                if (n <= 0) continue;
                float rms = computeRms(chunk, n);
                lastRms = rms;
                if (!muted && rms > 0.14f) {
                    long now = SystemClock.elapsedRealtime();
                    if (now - lastVoiceActivityElapsedMs >= 1000L) {
                        lastVoiceActivityElapsedMs = now;
                        feedLocalEvent("{\"type\":\"voice_activity\",\"nowMs\":" + now + "}");
                    }
                }
                if ("speaking".equals(state) && !muted && rms > 0.24f) {
                    bargeInFrames++;
                    if (bargeInFrames >= 3) {
                        bargeInFrames = 0;
                        feedLocalEvent("{\"type\":\"local_barge_in\"}");
                    }
                } else {
                    bargeInFrames = 0;
                }
                long h = rustHandle;
                if (h != 0L && RealtimeCoreBridge.shouldSendUplink(h) && wsClient != null) {
                    byte[] exact = (n == chunk.length) ? chunk.clone() : java.util.Arrays.copyOf(chunk, n);
                    wsClient.sendBinary(exact);
                }
            }
        });
    }

    private void writePlaybackPcm(byte[] pcm) {
        AudioTrack track = audioTrack;
        if (track == null || pcm == null || pcm.length == 0) return;
        try {
            if (track.getPlayState() != AudioTrack.PLAYSTATE_PLAYING) track.play();
            track.write(pcm, 0, pcm.length);
        } catch (Exception ignored) {
        }
    }

    private void flushPlayback() {
        AudioTrack track = audioTrack;
        if (track == null) return;
        try {
            track.pause();
            track.flush();
            track.play();
        } catch (Exception ignored) {
        }
    }

    private void stopAudioPipeline() {
        captureLoopRunning.set(false);
        if (aec != null) { try { aec.release(); } catch (Exception ignored) {} aec = null; }
        if (ns != null) { try { ns.release(); } catch (Exception ignored) {} ns = null; }
        if (audioRecord != null) {
            try { audioRecord.stop(); } catch (Exception ignored) {}
            try { audioRecord.release(); } catch (Exception ignored) {}
            audioRecord = null;
        }
        if (audioTrack != null) {
            try { audioTrack.pause(); audioTrack.flush(); audioTrack.stop(); } catch (Exception ignored) {}
            try { audioTrack.release(); } catch (Exception ignored) {}
            audioTrack = null;
        }
        abandonAudioFocus();
    }

    private void pauseForInterruption(String reason) {
        paused = true;
        feedLocalEvent("{\"type\":\"pause_interruption\",\"reason\":\"" + reason + "\"}");
        updateNotification();
        notifyUi();
    }

    private void stopSessionAndService() {
        stopSessionAndService("通话已结束，麦克风已释放");
    }

    private void stopSessionAndService(String finalStatus) {
        active.set(false);
        paused = false;
        state = "idle";
        main.removeCallbacks(idleWatchdog);
        VoiceArbiter.shared().release(VoiceArbiter.Mode.REALTIME_CALL, arbiterOwnerId);
        stopAudioPipeline();
        if (rustHandle != 0L) {
            RealtimeCoreBridge.destroy(rustHandle);
            rustHandle = 0L;
        }
        if (wsClient != null) {
            wsClient.close();
            wsClient = null;
        }
        DoubaoRealtimeClient.Ticket ticket = activeTicket;
        activeTicket = null;
        if (ticket != null) {
            final String tok = activeToken;
            final DoubaoRealtimeClient.RealtimeAuthProvider provider = authProvider;
            workers.execute(() -> provider.requestStopTicket(tok, ticket.taskId, ticket.roomId));
        }
        releaseWakeLock();
        statusLine = (finalStatus == null || finalStatus.isEmpty()) ? "通话已结束，麦克风已释放" : finalStatus;
        lastStatusLine = statusLine;
        notifyUi();
        stopForeground(STOP_FOREGROUND_REMOVE);
        stopSelf();
    }

    private void requestAudioFocus() {
        if (audioManager == null) return;
        if (Build.VERSION.SDK_INT >= 26) {
            focusRequest = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT_EXCLUSIVE)
                    .setAudioAttributes(new AudioAttributes.Builder()
                            .setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
                            .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                            .build())
                    .setOnAudioFocusChangeListener(focusListener)
                    .build();
            audioManager.requestAudioFocus(focusRequest);
        }
    }

    private void abandonAudioFocus() {
        if (audioManager != null && Build.VERSION.SDK_INT >= 26 && focusRequest != null) {
            audioManager.abandonAudioFocusRequest(focusRequest);
            focusRequest = null;
        }
    }

    private void acquireWakeLock() {
        PowerManager pm = (PowerManager) getSystemService(POWER_SERVICE);
        if (pm != null && wakeLock == null) {
            wakeLock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "baifan:realtime-voice");
            wakeLock.setReferenceCounted(false);
            wakeLock.acquire(60 * 60 * 1000L);
        }
    }

    private void releaseWakeLock() {
        if (wakeLock != null) {
            try { if (wakeLock.isHeld()) wakeLock.release(); } catch (Exception ignored) {}
            wakeLock = null;
        }
    }

    private void ensureChannel() {
        if (Build.VERSION.SDK_INT >= 26) {
            NotificationManager nm = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
            if (nm != null && nm.getNotificationChannel(CHANNEL_ID) == null) {
                NotificationChannel ch = new NotificationChannel(
                        CHANNEL_ID, "豆包实时语音通话", NotificationManager.IMPORTANCE_LOW);
                ch.setDescription("保持实时语音对话在切后台与锁屏时持续收音");
                nm.createNotificationChannel(ch);
            }
        }
    }

    private Notification buildNotification() {
        PendingIntent mutePi = PendingIntent.getService(
                this, 1, new Intent(this, VoiceSessionService.class).setAction(ACTION_TOGGLE_MUTE),
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
        PendingIntent stopPi = PendingIntent.getService(
                this, 2, new Intent(this, VoiceSessionService.class).setAction(ACTION_STOP),
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
        Notification.Builder b = Build.VERSION.SDK_INT >= 26
                ? new Notification.Builder(this, CHANNEL_ID)
                : new Notification.Builder(this);
        return b.setSmallIcon(android.R.drawable.ic_btn_speak_now)
                .setContentTitle(BuildConfig.BRAND_DISPLAY_NAME + " · 豆包实时语音")
                .setContentText(statusLine)
                .setOngoing(true)
                .addAction(new Notification.Action.Builder(0, muted ? "取消静音" : "静音", mutePi).build())
                .addAction(new Notification.Action.Builder(0, "挂断", stopPi).build())
                .build();
    }

    private void startForegroundCompat() {
        Notification n = buildNotification();
        if (Build.VERSION.SDK_INT >= 30) {
            startForeground(NOTIFICATION_ID, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE);
        } else {
            startForeground(NOTIFICATION_ID, n);
        }
    }

    private void updateNotification() {
        if (!active.get()) return;
        NotificationManager nm = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
        if (nm != null) nm.notify(NOTIFICATION_ID, buildNotification());
    }

    private void notifyUi() {
        StateListener l = uiListener;
        if (l != null) {
            main.post(() -> l.onVoiceState(state, active.get(), muted, paused, statusLine, liveUser, liveAi, lastRms));
        }
    }

    private static float computeRms(byte[] pcm, int len) {
        int samples = len / 2;
        if (samples <= 0) return 0f;
        double sum = 0;
        for (int i = 0; i + 1 < len; i += 2) {
            short s = (short) ((pcm[i] & 0xFF) | (pcm[i + 1] << 8));
            double f = s / 32768.0;
            sum += f * f;
        }
        double rms = Math.sqrt(sum / samples);
        double db = 20.0 * Math.log10(Math.max(rms, 1e-6));
        return (float) Math.max(0.0, Math.min(1.0, (db + 50.0) / 50.0));
    }

    @Override
    public void onDestroy() {
        try { unregisterReceiver(noisyReceiver); } catch (Exception ignored) {}
        stopAudioPipeline();
        releaseWakeLock();
        workers.shutdownNow();
        if (instance == this) instance = null;
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }
}
