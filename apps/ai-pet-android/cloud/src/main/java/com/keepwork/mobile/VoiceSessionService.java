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
import java.util.Set;
import java.util.UUID;
import java.util.concurrent.CopyOnWriteArraySet;
import java.util.function.BiConsumer;
import java.util.function.BooleanSupplier;
import java.util.function.BiPredicate;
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
    static final String EXTRA_VOICE = "voice";
    static final String EXTRA_CLONE_3 = "voiceClone3";

    private static final String CHANNEL_ID = "baifan_realtime_voice";
    private static final int NOTIFICATION_ID = 4201;

    static final String ACTION_PAUSE = "com.keepwork.mobile.voice.PAUSE";
    static final String EXTRA_TARGET = "voiceTarget";
    static final String EXTRA_HOST_ID = "voiceHost";
    static final String EXTRA_CONTEXT = "contextTurns";
    static final String EXTRA_INSTRUCTIONS = "instructions";
    static final String EXTRA_TAP_AT = "voiceTapAt";
    static final String EXTRA_MUTED = "muted";
    static final String EXTRA_CONTINUOUS_CHAT = "continuousChat";

    interface StateListener {
        void onVoiceState(String state, boolean active, boolean muted, boolean paused,
                          String statusLine, String liveUser, String liveAi, float rms);
        default void onSubtitle(String target, String itemId, boolean isUser, boolean definite, String text) {}
        default void onCallEnded(String key, String reason) {
            onVoiceState("idle", false, false, false, reason, "", "", 0f);
        }
    }

    interface TaskHandler {
        void onTask(String target, String prompt, BiConsumer<Boolean, String> reply);
    }

    private static volatile VoiceSessionService instance;
    private static final Set<StateListener> listeners = new CopyOnWriteArraySet<>();
    private static StateListener activityListener;
    private static TaskHandler taskHandler;
    private static BiPredicate<String, String> targetValidator;
    private static String lastStatusLine = "";

    static void setListener(StateListener listener) {
        removeListener(activityListener);
        activityListener = listener;
        addListener(listener);
    }

    static void addListener(StateListener listener) {
        if (listener == null) return;
        listeners.add(listener);
        VoiceSessionService svc = instance;
        if (svc != null) svc.notifyListener(listener);
        else if (!lastStatusLine.isEmpty()) listener.onVoiceState("idle", false, false, false, lastStatusLine, "", "", 0f);
    }

    static void removeListener(StateListener listener) {
        if (listener != null) listeners.remove(listener);
    }

    static void setTaskHandler(TaskHandler handler) { taskHandler = handler; }
    static void setTargetValidator(BiPredicate<String, String> validator) { targetValidator = validator; }
    static String lastStatusLine() { return lastStatusLine; }
    static boolean isRunning() {
        VoiceSessionService current = instance;
        return current != null && current.active.get();
    }
    static boolean isPaused() { return isRunning() && instance.paused; }
    static boolean isMuted() { return isRunning() && instance.muted; }
    static String currentTarget() { return isRunning() ? instance.target : ""; }

    // Foreground indicators observe the existing call, never start a recorder or bind to another target.
    static long startedAt(String key) {
        VoiceSessionService svc = instance;
        return svc != null && svc.active.get() && !key.isEmpty() && key.equals(svc.target) ? svc.startedAt : 0;
    }
    static float level(String key) {
        VoiceSessionService svc = instance;
        return svc != null && svc.active.get() && !key.isEmpty() && key.equals(svc.target)
                && !svc.paused && !svc.muted && svc.captured ? svc.lastRms : 0f;
    }

    // Main thread only. Pausing before readiness tears down the connection and screen share.
    static boolean canPauseForInput(String key) {
        VoiceSessionService svc = instance;
        return svc != null && svc.active.get() && svc.ready && key.equals(svc.target);
    }

    static void pauseNow() {
        VoiceSessionService svc = instance;
        if (svc != null) svc.pauseForInterruption("selector");
    }

    static void stopNow() {
        VoiceSessionService svc = instance;
        if (svc != null) svc.stopSessionAndService("通话已结束，麦克风已释放");
    }

    // All call state and all Rust transitions are serialized on the main thread.
    // Network and playback jobs only use the captured transport and generation.
    private final Handler main = new Handler(Looper.getMainLooper());
    private final ExecutorService workers = Executors.newCachedThreadPool();
    private final ExecutorService writer = Executors.newSingleThreadExecutor();
    private final ExecutorService player = Executors.newSingleThreadExecutor();
    private final AtomicBoolean active = new AtomicBoolean(false);
    private final String arbiterOwnerId = "and-realtime-" + UUID.randomUUID();
    private final DoubaoRealtimeClient.RealtimeAuthProvider authProvider = DoubaoRealtimeClient.activeAuthProvider();
    private volatile long generation;
    private volatile long rustHandle;
    private volatile DoubaoRealtimeClient wsClient;
    private DoubaoRealtimeClient.Ticket activeTicket;
    // Set on the main thread after unlocking the pinned route and revalidating the account.
    // The relay receives audio and tool text only. Screen bytes always go to Keepwork.
    private boolean personalRouteActive;
    private String activeToken = "";
    private String target = "";
    private RelayStore.HostProfile host;
    private String persona = "";
    private String voice;
    private DragonVoice.Profile dragonVoice;
    private JSONArray history;
    private String completedUser = "";
    private PhoneScreenService phoneScreen;
    private CompanionTextClient phoneRead;
    private ScreenPreflight screenPreflight;
    // Debug metrics have no transcripts, audio, pixels, URLs or account values.
    private volatile long lastVoiceAt, screenTxFrames;
    private boolean tracedStream;
    private volatile long phoneTurn;
    private long waitingForWebUntil;
    private String previousNotification;
    private String callId;
    private int lastStartId;
    private volatile boolean firstPlayback;
    private volatile boolean ready;
    private boolean reconnectRequired;
    private long startedAt;
    private volatile long connectAt;
    private volatile VoiceUplink uplink;
    private boolean captured;
    private final Runnable microphoneDeadline = () -> {
        if (active.get() && uplink != null && !captured) {
            stage("mic-timeout");
            pauseForInterruption("audio_unavailable");
        }
    };
    private final Runnable startupDeadline = this::expireStartup;

    // The handler may be waiting behind synchronous Android audio calls.
    // Check again before admitting audio, even if its timer hasn't run yet.
    private boolean expireStartup() {
        if (!active.get() || paused ||
                !VoiceUplink.startupExpired(ready, connectAt, SystemClock.elapsedRealtime())) return false;
        stage("startup-timeout");
        stopSessionAndService("连接超时，语音未发送，请重试");
        return true;
    }
    private VoiceSessionLimits limits;
    private RelayStore relayStore;

    private boolean current(long epoch) {
        return generation == epoch && active.get() && instance == this;
    }

    private boolean matchesTarget() {
        return matchesTarget(authProvider.resolveToken(this));
    }

    // The exact credentials used to request the ticket must belong to this
    // target. Re-read on every async boundary, never cache a login decision.
    private boolean matchesTarget(String token) {
        if (target.isEmpty() || token == null || token.isEmpty() || targetValidator == null ||
                !targetValidator.test(target, ConversationTimeline.digest(authProvider.providerId(), token))) return false;
        if (host == null) return true;
        RelayStore.HostProfile selected = relayStore.activeHost();
        return selected != null && host.id.equals(selected.id) && host.token.equals(selected.token);
    }

    private final Runnable idleWatchdog = new Runnable() {
        @Override
        public void run() {
            if (!active.get()) return;
            long now = SystemClock.elapsedRealtime();
            if (!matchesTarget()) {
                stopSessionAndService("会话目标已更改，请重新连接");
                return;
            }
            if (!hasPermission()) {
                stopSessionAndService("录音授权已失效，请重新连接");
                return;
            }
            if (limits.sessionExpired(now - startedAt)) {
                stopSessionAndService("已达到单次通话时长上限");
                return;
            }
            if (limits.inactiveExpired(now)) {
                stopSessionAndService(paused ? "暂停时间较长，已自动断开" : "静音时间较长，已自动断开");
                return;
            }
            if (!paused && wakeLock != null && now >= renewWakeLockAt) {
                try { renewWakeLock(); }
                catch (RuntimeException unavailable) { pauseForInterruption("audio_unavailable"); }
            }
            feedLocalEvent("{\"type\":\"tick_idle\",\"nowMs\":" + now + "}");
            if (active.get()) main.postDelayed(this, 5000L);
        }
    };

    private final VoiceSpeaker speaker = new VoiceSpeaker();
    private final PlaybackBuffer playout = new PlaybackBuffer();
    private final VoiceAudio<Recorder, AudioTrack> audio =
            new VoiceAudio<>(Recorder::release, this::releaseTrack);
    private long unmuteUntil;
    private final Runnable unmuteDeadline = () -> {
        if (active.get() && ready && audio.recorder() != null && uplink == null)
            pauseForInterruption("audio_unavailable");
    };
    private AudioManager audioManager;
    private AudioFocusRequest focusRequest;
    private long focusGeneration;
    private PowerManager.WakeLock wakeLock;
    private long renewWakeLockAt;

    private volatile String state = "idle";
    private volatile boolean muted = false;
    private volatile boolean paused = false;
    private volatile String statusLine = "豆包实时语音未启动";
    private volatile String liveUser = "";
    private volatile String liveAi = "";
    private volatile float lastRms = 0f;
    private volatile long playbackGeneration = 0L;
    // The main thread hands one decoder to the serial player for each reply.
    private RealtimePCMStream playbackStream;
    // audio.done ends generation on the server. A phone may still have seconds of
    // queued sound. Keep that reply interruptible until the actual track drains.
    private volatile RealtimePCMStream draining, discarded;
    private RealtimePCMStream writtenStream; // serial player only
    private long framesWritten;

    private boolean speakingOrDraining() {
        return draining != null || "speaking".equals(state);
    }

    // Main thread. A completed response needs no network cancellation.
    private void interruptReply() {
        if (draining != null) {
            discardPersonalAudio();
            notifyUi();
        } else feedLocalEvent("{\"type\":\"local_barge_in\"}");
    }

    private void discardPersonalAudio() {
        RealtimePCMStream reply = draining != null ? draining : playbackStream;
        if (!personalRouteActive || reply == null) return;
        discarded = reply;
        draining = null;
        playbackStream = null;
        flushPlayback();
    }

    private final BroadcastReceiver noisyReceiver = new BroadcastReceiver() {
        @Override
        public void onReceive(Context context, Intent intent) {
            if (AudioManager.ACTION_AUDIO_BECOMING_NOISY.equals(intent.getAction()) && active.get()) {
                pauseForInterruption("route_changed");
            }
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
        lastStartId = startId;
        if (intent == null) {
            if (!active.get()) stopSelf(startId);
            return START_NOT_STICKY;
        }
        String action = intent.getAction();
        String requested = intent.getStringExtra(EXTRA_TARGET);
        if (ACTION_START.equals(action)) {
            if (!active.get()) begin(intent, requested);
            return START_NOT_STICKY;
        }
        if (!active.get()) {
            stopSelf(startId);
            return START_NOT_STICKY;
        }
        if ((requested == null && !intent.hasExtra("callId"))
                || (requested != null && !target.equals(requested))
                || (intent.hasExtra("callId") && !callId.equals(intent.getStringExtra("callId")))) {
            return START_NOT_STICKY;
        }
        if (ACTION_STOP.equals(action) || !matchesTarget()) {
            stopNow();
        } else if (ACTION_TOGGLE_MUTE.equals(action)) {
            muted = !muted;
            limits.captureState(paused, muted, SystemClock.elapsedRealtime());
            feedLocalEvent("{\"type\":\"set_muted\",\"muted\":" + muted + "}");
            if (muted) { cancelPhoneRead(); stopMicrophone(); }
            if ((activeTicket != null || personalRouteActive) && !paused && (!muted || (!ready && audio.sessionReady)))
                prepareAudio(generation);
            if (ready && !paused) statusLine = listeningStatus();
            notifyUi();
        } else if (ACTION_BARGE_IN.equals(action) && ready && !paused) {
            interruptReply();
        } else if (ACTION_PAUSE.equals(action)) {
            pauseNow();
        } else if (ACTION_RESUME.equals(action) && paused) {
            resumeCall(intent.getLongExtra(EXTRA_TAP_AT, SystemClock.elapsedRealtime()));
        }
        return START_NOT_STICKY;
    }

    private static String extra(Intent intent, String key) {
        String value = intent.getStringExtra(key);
        return value == null ? "" : value.trim();
    }

    private void begin(Intent intent, String requested) {
        active.set(true);
        target = requested == null ? "" : requested.trim();
        callId = UUID.randomUUID().toString();
        muted = intent.getBooleanExtra(EXTRA_MUTED, false);
        liveUser = liveAi = completedUser = "";
        paused = ready = reconnectRequired = false;
        previousNotification = null;
        state = "starting";
        statusLine = "正在连接…";
        // Complete the foreground promotion before checking potentially stale
        // bindings. Rejected starts release the service without touching audio.
        if (!hasPermission()) {
            stopSessionAndService("缺少麦克风权限，可改用键盘");
            return;
        }
        try {
            startForegroundCompat();
            if (BuildConfig.DEBUG) {
                long tap = intent.getLongExtra(EXTRA_TAP_AT, 0);
                if (tap > 0) android.util.Log.d("PetVoice",
                        "foreground-ready +" + Math.max(0, SystemClock.elapsedRealtime() - tap) + "ms");
            }
        } catch (RuntimeException denied) {
            stopSessionAndService("请打开应用后继续语音");
            return;
        }
        String hostId = extra(intent, EXTRA_HOST_ID);
        host = hostId.isEmpty() ? null : relayStore.activeHost();
        if ((!hostId.isEmpty() && (host == null || !hostId.equals(host.id))) || !matchesTarget()) {
            stopSessionAndService("请先确认会话目标");
            return;
        }
        ownMic();
        voice = extra(intent, EXTRA_VOICE);
        dragonVoice = voice.isEmpty() ? null : new DragonVoice.Profile(voice,
                PersonalVoice.isPersonal(voice) || intent.getBooleanExtra(EXTRA_CLONE_3, false));
        if (voice.isEmpty()) voice = BuildConfig.REALTIME_DEFAULT_VOICE;
        persona = extra(intent, EXTRA_INSTRUCTIONS);
        String turns = extra(intent, EXTRA_CONTEXT);
        try {
            history = turns.isEmpty() ? new JSONArray() : new JSONArray(turns);
            startedAt = SystemClock.elapsedRealtime();
            limits = new VoiceSessionLimits(intent.getBooleanExtra(EXTRA_CONTINUOUS_CHAT, false),
                    BuildConfig.REALTIME_IDLE_SILENCE_WARN_SECS, BuildConfig.REALTIME_IDLE_SILENCE_PAUSE_SECS,
                    BuildConfig.REALTIME_MAX_SESSION_MINS);
            limits.captureState(paused, muted, startedAt);
            phoneScreen = PhoneScreenService.active();
            if (phoneScreen != null && !phoneScreen.allowed()) phoneScreen = null;
            JSONObject config = new JSONObject()
                    .put("protocol", BuildConfig.REALTIME_PROTOCOL)
                    .put("enablePhoneScreen", phoneScreen != null && CompanionTextClient.supported())
                    .put("model", "1.2.6.1")
                    .put("voice", voice)
                    .put("muted", muted)
                    .put("enableMacTools", host != null)
                    .put("contextTurns", history)
                    .put("useDialogContext", "doubao-s2s3".equals(BuildConfig.REALTIME_PROTOCOL))
                    .put("requireHistoryWriteAck", true)
                    .put("emitTextSubtitle", true)
                    .put("idleSilenceWarnSecs", limits.idleSilenceWarnSecs)
                    .put("idleSilencePauseSecs", limits.idleSilencePauseSecs)
                    .put("maxSessionMins", limits.maxSessionMins)
                    .put("startedAtMs", startedAt);
            if (!persona.isEmpty()) config.put("instructions", persona);
            rustHandle = RealtimeCoreBridge.create(config.toString());
            if (rustHandle == 0L) throw new IllegalStateException();
        } catch (Exception invalid) {
            stopSessionAndService("无法准备会话上下文，请重新同步");
            return;
        }
        main.postDelayed(idleWatchdog, 5000L);
        connect(intent.getLongExtra(EXTRA_TAP_AT, startedAt));
    }

    private void ownMic() {
        waitingForWebUntil = SystemClock.elapsedRealtime() + 4000L;
        VoiceArbiter.shared().acquireRealtimeCall(arbiterOwnerId, () -> pauseForInterruption("switched_to_dictation"));
    }

    private boolean hasPermission() {
        return checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED;
    }

    private void resumeCall(long tapAt) {
        if (!matchesTarget() || !hasPermission()) {
            stopSessionAndService("会话或录音授权已失效，请重新连接");
            return;
        }
        ownMic();
        paused = false;
        limits.captureState(paused, muted, SystemClock.elapsedRealtime());
        if (reconnectRequired || !ready) {
            try {
                feedLocalEvent(new JSONObject().put("type", "network_reconnected")
                        .put("nowMs", SystemClock.elapsedRealtime()).put("requireHistoryWriteAck", true)
                        .put("contextTurns", history).toString());
                if (active.get()) connect(tapAt);
            } catch (Exception invalid) {
                stopSessionAndService("恢复上下文失败，请重新连接");
            }
        } else {
            // The socket survived the pause, but the microphone still needs to be
            // reacquired. Give WebView teardown and the watchdog a fresh deadline.
            ready = false;
            beginTiming(tapAt);
            stage("resume-start");
            feedLocalEvent("{\"type\":\"resume_by_user\",\"nowMs\":" + SystemClock.elapsedRealtime() + "}");
        }
    }

    // Debug diagnostics contain only fixed stage names and elapsed time.
    private void stage(String name) {
        stageAt(name, SystemClock.elapsedRealtime());
    }

    private void stageAt(String name, long when) {
        if (BuildConfig.DEBUG)
            android.util.Log.d("PetVoice", name + " +" + Math.max(0, when - connectAt) + "ms");
    }

    private void beginTiming(long tapAt) {
        long now = SystemClock.elapsedRealtime();
        firstPlayback = true;
        if (BuildConfig.DEBUG) observedStages.clear();
        connectAt = tapAt > 0 && tapAt <= now ? tapAt : now;
        screenTxFrames = lastVoiceAt = 0;
        tracedStream = false;
        if (BuildConfig.DEBUG && phoneScreen != null)
            android.util.Log.d("PetScreen", "t0=" + connectAt);
        main.removeCallbacks(startupDeadline);
        main.postDelayed(startupDeadline, Math.max(0, VoiceUplink.STARTUP_MS - (now - connectAt)));
    }

    private void connect(long tapAt) {
        long epoch = ++generation;
        beginTiming(tapAt);
        reconnectRequired = ready = false;
        if (expireStartup()) return;
        boolean personal = PersonalVoice.isPersonal(voice);
        stage(personal ? "personal-route-start" : "ticket-start");
        statusLine = "正在连接语音服务，尚未收音";
        state = "starting";
        String chosenVoice = voice;
        String instructions = persona;
        BiConsumer<String, Long> report = (label, when) -> {
            if (current(epoch)) stageAt(label, when);
        };
        DoubaoRealtimeClient client = new DoubaoRealtimeClient(report, SystemClock::elapsedRealtime);
        wsClient = client;
        if (!personal) workers.execute(() -> {
            if (current(epoch)) VoiceWarmup.attach(getApplicationContext(), client);
        });
        else if (phoneScreen != null) workers.execute(() -> {
            // Personal audio does not request a Keepwork voice ticket. Prepare the
            // local HTTP engine without sending a speculative request or image.
            if (current(epoch)) VoiceTicketHttp.prepareEngine(getApplicationContext());
        });
        String token = authProvider.resolveToken(this);
        if (!matchesTarget(token)) {
            stopSessionAndService("请先登录后继续对话");
            return;
        }
        if (expireStartup()) return;
        final long requestedAt = connectAt;
        workers.execute(() -> {
            if (!current(epoch)) return;
            try {
                final PersonalVoice.Route route;
                final DoubaoRealtimeClient.Ticket ticket;
                if (personal) {
                    route = PersonalVoice.route(getApplicationContext(), "/rt");
                    if (route == null) throw new IllegalStateException();
                    ticket = null;
                } else {
                    route = null;
                    String taskId = "and-" + UUID.randomUUID().toString().replace("-", "");
                    String roomId = "pet-" + taskId.substring(0, 12);
                    ticket = authProvider.requestStartTicket(
                            getApplicationContext(), token, taskId, roomId, chosenVoice, instructions,
                            () -> current(epoch) && !paused && !VoiceUplink.startupExpired(false, requestedAt, SystemClock.elapsedRealtime()),
                            label -> { if (current(epoch)) stage(label); });
                    if (current(epoch)) stage("ticket-parsed");
                }
                main.post(() -> {
                    if (!current(epoch)) {
                        // The user may have cancelled or switched targets during auth.
                        if (ticket != null) releaseTicket(token, ticket);
                        return;
                    }
                    stage(personal ? "personal-route-ready" : "ticket-ready");
                    statusLine = "正在建立语音连接…";
                    activeTicket = ticket;
                    activeToken = ticket == null ? "" : token;
                    if (expireStartup()) return;
                    if (!matchesTarget()) {
                        stopSessionAndService("会话已切换，已取消连接");
                        return;
                    }
                    personalRouteActive = personal;
                    openSocket(epoch, ticket, route);
                    // Give the recorder a head start while the socket opens.
                    // The target was just checked on this main-loop turn.
                    if (!muted) prepareAuthorizedAudio(epoch);
                    else notifyUi();
                });
            } catch (Exception error) {
                main.post(() -> {
                    if (!current(epoch) || expireStartup()) return;
                    stage(personal ? "personal-route-failed"
                            : error instanceof java.net.SocketTimeoutException ? "ticket-timeout" : "ticket-failed");
                    stopSessionAndService(personal ? DoubaoRealtimeClient.PAIR_VOICE : "语音连接失败，请检查登录或网络后重试");
                });
            }
        });
        notifyUi();
    }

    // Report the first wire event of each category separately from rendered subtitles.
    // Keep arbitrary server strings, message bodies and identifiers out of Logcat.
    private final java.util.Set<String> observedStages = new java.util.HashSet<>();
    private void traceReply(String message, long receivedAt) {
        try {
            String label;
            switch (new JSONObject(message).optString("type")) {
                case "gateway.ready": label = "gateway-ready"; break;
                case "session.created": label = "session-created"; break;
                case "session.updated": label = "session-updated"; break;
                case "response.output_text.delta": label = "in-text-delta"; break;
                case "response.output_text.done": label = "in-text-done"; break;
                case "response.output_audio.started": label = "in-audio-start"; break;
                case "response.output_audio.done": label = "in-audio-done"; break;
                case "response.canceled": label = "in-cancel"; break;
                case "response.function_call_arguments.done": label = "in-tool"; break;
                case "conversation.item.created": label = "in-item"; break;
                default: return;
            }
            if (observedStages.add(label)) {
                stageAt(label, receivedAt);
                if ("gateway-ready".equals(label)) stage("gateway-dispatch");
            }
        } catch (org.json.JSONException ignored) { /* The core handles malformed events. */ }
    }

    private void openSocket(long epoch, DoubaoRealtimeClient.Ticket ticket, PersonalVoice.Route route) {
        boolean personal = route != null;
        DoubaoRealtimeClient.Listener events = new DoubaoRealtimeClient.Listener() {
            @Override public void onOpen() {
                main.post(() -> {
                    if (!current(epoch)) return;
                    stage("socket-open");
                    statusLine = "等待语音服务就绪…";
                    if (!paused && !muted && audio.recorder() != null && audio.player() == null) {
                        // The upgrade beat the recorder. Revalidate ownership
                        // before preparing a player for an early greeting.
                        prepareAudio(epoch);
                        return;
                    }
                    notifyUi();
                });
            }
            @Override public void onTextMessage(String text) {
                long receivedAt = BuildConfig.DEBUG ? SystemClock.elapsedRealtime() : 0;
                // Check the event name on the reader thread, away from UI and audio dispatch.
                boolean sessionEvent = text.contains("session.updated") || text.contains("session.created");
                main.post(() -> {
                    if (current(epoch) && rustHandle != 0L) {
                        if (BuildConfig.DEBUG) traceReply(text, receivedAt);
                        if (dragonVoice != null && sessionEvent) {
                            try {
                                if (dragonVoice.rejects(new JSONObject(text))) {
                                    stopSessionAndService("网关返回了其他音色，请在小龙女声线中重新选择");
                                    return;
                                }
                            } catch (org.json.JSONException ignored) { /* The core validates events. */ }
                        }
                        if (personal && text.contains("conversation.item.input_audio_transcription.started")) {
                            try {
                                if ("conversation.item.input_audio_transcription.started".equals(
                                        new JSONObject(text).optString("type"))) {
                                    if (phoneScreen != null) {
                                        stage("screen-asr-start");
                                        cancelPhoneRead();
                                    }
                                    discardPersonalAudio();
                                    notifyUi();
                                }
                            } catch (org.json.JSONException ignored) { /* Core validates the event. */ }
                        }
                        applyRustEnvelope(RealtimeCoreBridge.feedServerJson(rustHandle, text));
                    }
                });
            }
            @Override public void onClosed(int code, String reason) { onError(""); }
            @Override public void onError(String message) {
                if (!personal) { disconnect(epoch); return; }
                main.post(() -> {
                    if (!current(epoch)) return;
                    if (ready) pauseForInterruption("network_error");
                    else if (DoubaoRealtimeClient.PAIR_VOICE.equals(message)
                            || DoubaoRealtimeClient.VOICE_LIMIT.equals(message)) stopSessionAndService(message);
                    else stopSessionAndService("个人语音连接失败。请检查 Mac 中继和同一 Wi-Fi，使用 USB 时请在 Mac 上重新连接红米语音。");
                });
            }
        };
        if (personal) wsClient.connectPersonal(route, events);
        else wsClient.connect(ticket.wsUrl, events);
    }

    private void disconnect(long epoch) {
        main.post(() -> {
            if (current(epoch)) pauseForInterruption("network_error");
        });
    }

    private void feedLocalEvent(String json) {
        if (rustHandle != 0L) applyRustEnvelope(RealtimeCoreBridge.feedLocalEvent(rustHandle, json));
    }

    private void applyRustEnvelope(String json) { applyRustEnvelope(json, null); }

    private void applyRustEnvelope(String json, BooleanSupplier screenGuard) {
        if (!active.get()) return;
        long epoch = generation;
        try {
            JSONObject envelope = new JSONObject(json);
            state = envelope.optString("state", state);
            muted = envelope.optBoolean("muted", muted);
            JSONArray frames = envelope.getJSONArray("tx");
            JSONArray actions = envelope.getJSONArray("actions");
            if (frames.length() == 0) {
                deliver(epoch, actions);
                return;
            }
            JSONObject init = ready ? null : frames.optJSONObject(0);
            if (!ready && init == null) init = new JSONObject(frames.optString(0));
            boolean creating = init != null && "session.create".equals(init.optString("type"));
            if (creating && personalRouteActive && !matchesTarget()) {
                stopSessionAndService("会话已切换，已取消连接");
                return;
            }
            boolean restoring = !ready && history.length() > 0 && actions.length() > 0
                    && "history_write_pending".equals(actions.getJSONObject(0).optString("type"));
            if (!ready && history.length() > 0 && !restoring) {
                restoring = creating && init.has("extension");
                if (restoring) stage("history-init");
            } else if (restoring) stage("history-write");
            if (restoring) {
                statusLine = "正在接续当前会话…";
                notifyUi();
            }
            DoubaoRealtimeClient socket = wsClient;
            if (creating && dragonVoice != null && dragonVoice.clone3) {
                dragonVoice.apply(init);
                if (personalRouteActive && phoneScreen != null) {
                    JSONObject spec = init.getJSONObject("session");
                    spec.put("instructions", spec.optString("instructions")
                            + "\n手机看屏时不说过渡语。读到结果先直接说出所问的事实、原文或数字，不重复问题。简短问题只答一句。");
                }
                frames.put(0, init);
            }
            final boolean traceCreate = BuildConfig.DEBUG && creating;
            // A local barge-in must silence playback even if the socket is blocked.
            boolean immediate = actions.length() > 0 && "stop_and_flush_playback".equals(
                    actions.getJSONObject(0).optString("type"));
            if (immediate) deliver(epoch, actions);
            writer.execute(() -> {
                for (int i = 0; i < frames.length(); i++) {
                    if (!current(epoch)) return;
                    if (socket == null || !(screenGuard == null ? socket.sendText(frames.optString(i))
                            : socket.sendText(frames.optString(i), screenGuard))) {
                        if (screenGuard != null && !screenGuard.getAsBoolean()) return;
                        disconnect(epoch);
                        return;
                    }
                    if (i == 0 && traceCreate && current(epoch)) stage("create-written");
                }
                if (screenGuard != null && current(epoch)) stage("screen-sent");
                // This is a native write barrier. It is not a model-side acknowledgement.
                if (!immediate) main.post(() -> deliver(epoch, actions));
            });
        } catch (Exception invalid) {
            stopSessionAndService("实时语音消息处理失败，请重新连接");
        }
    }

    private void deliver(long epoch, JSONArray actions) {
        for (int i = 0; i < actions.length() && current(epoch); i++) {
            JSONObject action = actions.optJSONObject(i);
            if (action != null) handleRustAction(action);
        }
        if (current(epoch) && actions.length() > 0) notifyUi();
    }

    private String listeningStatus() {
        return muted ? "已静音" : "正在听";
    }

    private void handleRustAction(JSONObject action) {
        String kind = action.optString("type", "");
        switch (kind) {
            case "history_write_pending":
                if (!paused) feedLocalEvent("{\"type\":\"history_write_complete\"}");
                break;
            case "session_ready":
            case "resume_capture":
                if (!paused && !ready && !audio.sessionReady) {
                    audio.sessionReady = true;
                    stage("session-ready");
                    prepareAudio(generation);
                }
                break;
            case "stop_and_flush_playback":
                if (action.has("reason")) cancelPhoneRead();
                playbackGeneration = action.optLong("generation", playbackGeneration + 1);
                draining = null;
                discarded = null;
                playbackStream = new RealtimePCMStream();
                tracedStream = false;
                flushPlayback();
                break;
            case "audio_pcm24k_b64":
                waitingForScreenAnswer = false;
                if (BuildConfig.DEBUG && phoneScreen != null && !tracedStream) {
                    stage("screen-audio");
                    tracedStream = true;
                }
                enqueuePlayback(action.optLong("generation", -1), action.optString("delta", ""));
                break;
            case "playback_done":
                // The core emits roundId, not generation. Capture the current reply before detaching it.
                enqueuePlayback(playbackGeneration, null);
                playbackStream = null;
                break;
            case "subtitle":
                if (!paused && action.optBoolean("definite")) {
                    boolean isUser = action.optBoolean("isUser");
                    long last = lastVoiceAt;
                    if (BuildConfig.DEBUG && isUser && phoneScreen != null && last >= connectAt
                            && SystemClock.elapsedRealtime() - last <= 3500) {
                        stageAt("speech-end-est", last);
                        lastVoiceAt = 0;
                    }
                    stage(isUser ? "user-final" : "assistant-final");
                }
                if (!paused) subtitle(action);
                break;
            case "phone_screen_call":
                readPhoneScreen(action);
                break;
            case "mac_tool_call":
                if (host != null && !paused && ready && matchesTarget()) offerTool(action);
                break;
            case "pause_capture":
                paused = true;
                cancelPhoneRead();
                stopAudioPipeline();
                break;
            case "idle_silence_warning":
                statusLine = "持续静音，" + action.optInt("pauseInSecs", 60) + " 秒后将自动断开";
                break;
            case "idle_silence_paused":
                stopSessionAndService("连续静音较长，已自动断开");
                break;
            case "session_limit_warning":
                statusLine = "本次通话即将到达时长上限";
                break;
            case "session_limit_reached":
                stopSessionAndService("已达到单次通话时长上限");
                break;
            case "reconnect_tool_guard":
                statusLine = "先前操作状态未知，请核对，不会自动重发";
                break;
            case "error":
                stopSessionAndService(personalRouteActive ? "个人实时语音出错，请检查全双工 3.0 和音色权限"
                        : "实时语音服务返回错误，请重新连接");
                break;
        }
    }

    private void subtitle(JSONObject action) {
        boolean user = action.optBoolean("isUser");
        boolean definite = action.optBoolean("definite");
        String text = action.optString("text", "");
        String item = callId + "-" + action.optString("itemId");
        if (user) {
            onScreenSpeech(item, text, definite, "voice".equals(action.optString("source")));
            liveUser = text;
            liveAi = "";
            if (definite) completedUser = text;
        } else {
            liveAi = text;
            if (definite && !completedUser.isEmpty() && ConversationTimeline.safe(completedUser)
                    && ConversationTimeline.safe(text)) {
                try {
                    history.put(new JSONObject().put("role", "user").put("content", completedUser));
                    history.put(new JSONObject().put("role", "assistant").put("content", text));
                    while (history.length() > 12) history.remove(0);
                } catch (Exception ignored) {}
            }
            if (definite) completedUser = "";
        }
        for (StateListener listener : listeners) listener.onSubtitle(target, item, user, definite, text);
    }

    // Main thread. A draft can trigger one observation, but only the protocol's
    // tool call for that exact finished utterance can release it to the relay.
    private final class ScreenRead {
        final long epoch = generation, turn = phoneTurn;
        final PhoneScreenService screen = phoneScreen;
        final long content = screen.contentEpoch();
        final PhoneScreenService.Proof proof;
        String id, result;
        ScreenRead(String callId) {
            id = callId;
            proof = id == null ? new PhoneScreenService.Proof() : null;
        }
        boolean valid() {
            return reading == this && current(epoch) && !paused && !muted && ready
                    && phoneTurn == turn && matchesTarget() && screen.canReport(content);
        }
        void start(String token, String question) {
            CompanionTextClient request = newScreenRequest(getApplicationContext());
            phoneRead = request;
            long sentBefore = screenTxFrames;
            String prompt = "只报问题所需的可见事实，省略开场、解释和问题。保留必要位置、标点、单位和完整数字。"
                    + "不超过300字，不执行操作或调用工具。";
            if (proof != null && !screenFinal) {
                prompt += "用户仍在说话。简短列明所问对象的主要外观、位置和相关可见文字及数字，便于回答后半句。";
            }
            screen.askVoice(request, token, prompt, question, proof, answer -> {
                if (reading != this || phoneRead != request || phoneTurn != turn) return;
                phoneRead = null;
                if (BuildConfig.DEBUG) android.util.Log.d("PetScreen", "frames=" + (screenTxFrames - sentBefore)
                        + " " + request.timingSummary());
                stage("screen-read-done");
                result = valid() ? answer : "";
                join();
            });
        }
        void join() {
            if (reading != this || id == null || result == null) return;
            if (!valid() || result.isEmpty()) {
                retire();
                stage("screen-unavailable");
                if (current(epoch) && !paused && !muted && ready && matchesTarget())
                    reportScreen(id, "本次未能读取手机画面。请在共享的应用中使用悬浮窗提问。", null);
                return;
            }
            if (proof == null) { publish(true); return; }
            // The image may have changed while the user was still speaking.
            // A fresh on-device comparison never submits another picture.
            CompanionTextClient check = new CompanionTextClient();
            phoneRead = check;
            screen.confirm(check, proof, same -> {
                if (reading != this || phoneRead != check) return;
                phoneRead = null;
                publish(same);
            });
        }
        void publish(boolean same) {
            boolean ok = valid() && same;
            String answer = result;
            retire();
            if (!ok) {
                stage("screen-changed");
                if (current(epoch) && !paused && !muted && ready && matchesTarget())
                    reportScreen(id, "画面已变化或不可见，请用户在新页面重新提问。", null);
                return;
            }
            stage("screen-vision");
            reportScreen(id, answer, () -> current(epoch) && phoneTurn == turn && screen.canReport(content));
        }
        void retire() {
            if (reading == this) reading = null;
            if (proof != null) proof.clear();
            result = null;
        }
    }

    private ScreenRead reading;
    private String screenItem = "";
    private boolean screenFinal, attempted;
    private ScreenQuestion requestIntent = new ScreenQuestion();
    private volatile boolean waitingForScreenAnswer;
    private volatile long signalAt, endpointVersion;
    private boolean committed;

    private void cancelPhoneRead() {
        ++phoneTurn;
        ++endpointVersion;
        committed = screenFinal = attempted = waitingForScreenAnswer = false;
        screenItem = "";
        requestIntent = new ScreenQuestion();
        cancelObservation();
    }

    private void cancelObservation() {
        if (reading != null) reading.retire();
        CompanionTextClient old = phoneRead;
        phoneRead = null;
        if (phoneScreen != null) phoneScreen.cancel(old);
    }

    private void onScreenSpeech(String item, String text, boolean definite, boolean voiceInput) {
        if (!item.equals(screenItem)) {
            cancelPhoneRead();
            screenItem = item;
        }
        long version = ++endpointVersion;
        screenFinal = definite;
        if (phoneScreen == null || !personalRouteActive || !voiceInput || !ready || paused || muted) return;
        if (!definite) stage("screen-draft");
        if (attempted && !requestIntent.accepts(text)) {
            // No second POST after an ASR correction. The canceled turn cannot
            // leak an old observation into a new question.
            if (reading != null) stage("screen-ignore");
            cancelObservation();
        }
        if (!attempted && requestIntent.observe(text, definite) && phoneScreen.contentVisible()
                && phoneScreen.allowed() && screenRouteAllowed(voice, personalRouteActive, activeTicket)) {
            String token = authProvider.resolveToken(this);
            if (!matchesTarget(token)) return;
            attempted = true;
            ScreenRead candidate = new ScreenRead(null);
            reading = candidate;
            stage("screen-prefetch");
            candidate.start(token, text);
            main.postDelayed(() -> {
                if (reading == candidate && candidate.id == null) cancelObservation();
            }, 8500L);
        }
        if (definite) {
            waitingForScreenAnswer = reading != null;
            long turn = phoneTurn;
            main.postDelayed(() -> { if (phoneTurn == turn) waitingForScreenAnswer = false; }, 8000L);
        } else if (!committed && reading != null && ScreenQuestion.complete(text)) {
            scheduleEndpoint(version);
        }
    }

    // A completed visual request and a real quiet tail are both required.
    // A draft update, new speech, mute, interruption or an automatic final wins the race.
    private void scheduleEndpoint(long version) {
        if (version != endpointVersion || committed || reading == null || !reading.valid()) return;
        long last = signalAt;
        long quiet = SystemClock.elapsedRealtime() - last;
        if (last <= connectAt || quiet > 880L) return;
        if (quiet < 360L) {
            main.postDelayed(() -> scheduleEndpoint(version), 365L - quiet);
            return;
        }
        long epoch = generation;
        VoiceUplink stream = uplink;
        DoubaoRealtimeClient socket = wsClient;
        if (stream == null || socket == null) return;
        committed = true;
        writer.execute(() -> {
            BooleanSupplier guard = () -> current(epoch) && uplink == stream && wsClient == socket && ready
                    && !paused && !muted && !stream.closed() && signalAt == last && endpointVersion == version;
            if (guard.getAsBoolean() && socket.sendText("{\"type\":\"input_audio_buffer.commit\"}", guard))
                stage("screen-commit");
        });
    }

    static boolean screenRouteAllowed(String voice, boolean personalRouteActive,
                                      DoubaoRealtimeClient.Ticket ticket) {
        if (!CompanionTextClient.supported()) return false;
        if (PersonalVoice.isPersonal(voice)) return personalRouteActive && ticket == null;
        return !personalRouteActive && ticket != null && CompanionTextClient.trustedScreenSocket(ticket.wsUrl);
    }

    static CompanionTextClient newScreenRequest(Context app) {
        return new CompanionTextClient(url -> VoiceTicketHttp.open(app, url), true);
    }

    private void readPhoneScreen(JSONObject action) {
        String id = action.optString("call_id", "");
        JSONObject args = action.optJSONObject("arguments");
        String question = args == null ? "" : args.optString("question", "").trim();
        if (id.isEmpty() || paused || muted || !ready) return;
        String token = authProvider.resolveToken(this);
        if (!matchesTarget(token)) return;
        PhoneScreenService screen = phoneScreen;
        if (screen == null || !screen.allowed() || question.isEmpty()
                || !screenRouteAllowed(voice, personalRouteActive, activeTicket)) {
            cancelObservation();
            reportScreen(id, "当前通话无法查看手机屏幕，请核对屏幕共享和语音服务。", null);
            return;
        }
        stage("screen-tool");
        waitingForScreenAnswer = personalRouteActive;
        long turn = phoneTurn;
        main.postDelayed(() -> { if (phoneTurn == turn) waitingForScreenAnswer = false; }, 8000L);
        if (attempted) {
            if (reading == null || reading.id != null || !screenFinal || !requestIntent.accepts(question)
                    || !question.equals(completedUser.trim()) || !reading.valid()) {
                cancelObservation();
                reportScreen(id, "本次问题或画面已变化，未使用先前结果。请用户重新提问。", null);
                return;
            }
            reading.id = id;
            reading.join();
            return;
        }
        if (phoneRead != null || reading != null) return;
        reading = new ScreenRead(id);
        reading.start(token, question);
    }

    private void reportScreen(String id, String observation, BooleanSupplier guard) {
        try {
            String event = new JSONObject().put("type", "phone_screen_result").put("call_id", id)
                    .put("text", observation).toString();
            if (rustHandle != 0L) applyRustEnvelope(RealtimeCoreBridge.feedLocalEvent(rustHandle, event), guard);
        } catch (org.json.JSONException ignored) {}
    }

    private void offerTool(JSONObject action) {
        long epoch = generation;
        String key = target;
        RelayStore.HostProfile boundHost = host;
        String toolId = action.optString("call_id", "");
        String name = action.optString("name", "");
        JSONObject args = action.optJSONObject("arguments");
        if (toolId.isEmpty() || args == null) return;
        if ("mac_agent_task".equals(name) || "dispatch_coding_agent".equals(name)) {
            String prompt = args.optString("prompt", args.optString("text", "")).trim();
            AtomicBoolean answered = new AtomicBoolean();
            BiConsumer<Boolean, String> reply = (accepted, message) -> main.post(() -> {
                if (!answered.compareAndSet(false, true) || !current(epoch)) return;
                JSONObject result = new JSONObject();
                boolean ok = Boolean.TRUE.equals(accepted);
                try {
                    result.put("ok", ok).put("dispatched", ok);
                    if (!ok) result.put("error", "任务未获确认或接收状态未知，请勿自动重发");
                } catch (Exception ignored) {}
                sendToolResult(epoch, toolId, result);
            });
            if (taskHandler == null || prompt.isEmpty()) reply.accept(false, "");
            else taskHandler.onTask(key, prompt, reply);
            return;
        }
        String requestedTool = "mac_control".equals(name) ? args.optString("tool", "").trim() : name;
        String requestedAction = args.optString("action", "").trim();
        boolean screenshot = "take_screenshot".equals(name);
        // Match the defaults applied by submitMacAction and the dedicated screenshot endpoint.
        String tool = screenshot ? "computer_use" : requestedTool.isEmpty() ? "mac_apps" : requestedTool;
        String operation = screenshot ? "screenshot" : requestedAction.isEmpty() ? "status" : requestedAction;
        boolean capture = "computer_use".equals(tool) && "screenshot".equals(operation);
        CompanionSession session = CompanionSession.current();
        RelayClient.Handshake peer = session == null ? null : session.handshake;
        CompanionMac mac = CompanionMac.get();
        if (session == null || !session.matchesCurrent(key)) return;
        long selection = session.selectionEpoch();
        long preview = mac.beginVoice(boundHost);
        if (peer == null || preview < 0 || !(capture ? peer.supportsScreenshots : peer.supportsMacControl)
                || !macUnlocked()) {
            sendToolResult(epoch, toolId, VoiceMacReceipt.Outcome.UNAVAILABLE.forVoice());
            return;
        }
        BooleanSupplier sameTarget = () -> session == CompanionSession.current() && selection == session.selectionEpoch()
                && current(epoch) && !paused && matchesTarget();
        BooleanSupplier valid = () -> peer == session.handshake && preview == mac.previewVersion() && macUnlocked();
        workers.execute(() -> {
            if (!current(epoch) || paused) return;
            JSONObject result = null;
            android.graphics.Bitmap[] image = new android.graphics.Bitmap[1];
            VoiceMacReceipt.Outcome outcome = VoiceMacReceipt.Outcome.FAILED;
            try {
                if ("take_screenshot".equals(name)) {
                    args.put("tool", "computer_use").put("action", "screenshot");
                } else if ("mac_apps".equals(name) || "mac_ui".equals(name) || "computer_use".equals(name)) {
                    args.put("tool", name);
                } else if (!"mac_control".equals(name)) {
                    throw new IllegalArgumentException();
                }
                if (sameTarget.getAsBoolean() && valid.getAsBoolean()) {
                    result = RelayClient.submitMacAction(boundHost, args);
                    if (valid.getAsBoolean()) {
                        outcome = VoiceMacReceipt.classify(result, tool, operation,
                                data -> (image[0] = CompanionMac.decodeVoiceImage(data)) != null);
                    }
                }
            } catch (Exception unconfirmed) {
                // A lost response does not establish whether the operation ran. Never replay it.
            }
            JSONObject reply = result;
            VoiceMacReceipt.Outcome received = outcome;
            main.post(() -> {
                if (!sameTarget.getAsBoolean() || !session.matchesCurrent(key)) return;
                VoiceMacReceipt.Outcome receipt = valid.getAsBoolean() ? received : VoiceMacReceipt.Outcome.EXPIRED;
                if (receipt == VoiceMacReceipt.Outcome.CARD) {
                    RelayClient.MacApproval approval = RelayClient.MacApproval.fromJson(reply.optJSONObject("approval"));
                    mac.add(boundHost.id, approval);
                } else if (receipt == VoiceMacReceipt.Outcome.CAPTURED) {
                    mac.showVoiceImage(image[0]);
                }
                if (selection == session.selectionEpoch() && session == CompanionSession.current())
                    sendToolResult(epoch, toolId, receipt.forVoice());
            });
        });
    }

    private boolean macUnlocked() {
        android.app.KeyguardManager guard = getSystemService(android.app.KeyguardManager.class);
        return guard != null && !guard.isDeviceLocked();
    }

    private void sendToolResult(long epoch, String toolId, JSONObject result) {
        if (!current(epoch) || paused || !matchesTarget()) return;
        try {
            feedLocalEvent(new JSONObject().put("type", "tool_result").put("call_id", toolId)
                    .put("result", result).toString());
        } catch (Exception ignored) {}
    }

    private void prepareAudio(long epoch) {
        if (!current(epoch) || paused || (muted && !audio.sessionReady)) return;
        if (expireStartup()) return;
        if (!matchesTarget()) {
            stopSessionAndService("会话或录音授权已失效，请重新连接");
            return;
        }
        prepareAuthorizedAudio(epoch);
    }

    private void prepareAuthorizedAudio(long epoch) {
        if (!current(epoch) || paused || expireStartup()) return;
        if (!hasPermission() || (activeTicket == null && !personalRouteActive)
                || !VoiceArbiter.shared().ownsRealtimeCall(arbiterOwnerId)) {
            stopSessionAndService("会话或录音授权已失效，请重新连接");
            return;
        }
        if (VoiceArbiter.shared().webCaptureOutstanding()) {
            if (SystemClock.elapsedRealtime() > waitingForWebUntil) {
                pauseForInterruption("web_audio_busy");
            } else {
                statusLine = "正在结束网页收音…";
                notifyUi();
                main.postDelayed(() -> prepareAudio(epoch), 80);
            }
            return;
        }
        try {
            if (focusRequest == null) requestAudioFocus();
            acquireWakeLock();
            if (!muted && uplink == null) {
                if (audio.recorder() == null) prepareRecorder(epoch);
                else if (audio.recorder().get() != null) startAudioPipeline();
            }
            if (!current(epoch) || paused || expireStartup()) return;
            if (audio.shouldPreparePlayer(muted, uplink != null, wsClient != null && wsClient.isOpen()))
                preparePlayback(epoch);
            if (audio.ready(muted, uplink != null)) {
                if (expireStartup()) return;
                if (!ready) {
                    ready = true;
                    main.removeCallbacks(startupDeadline);
                    state = "listening";
                    stage("audio-ready");
                }
                statusLine = listeningStatus();
                // Queue behind any unmute or history control frame.
                VoiceUplink stream = uplink;
                if (stream != null) writer.execute(stream::ready);
            }
            notifyUi();
        } catch (RuntimeException unavailable) {
            pauseForInterruption("audio_unavailable");
        }
    }

    // Allocation and effect setup may block the driver. This object cannot
    // start capture until the main thread has revalidated its ownership.
    private static final class Recorder {
        final AudioRecord input;
        final long preparedAt;
        AcousticEchoCanceler echo;
        NoiseSuppressor noise;

        Recorder(AudioRecord input) {
            this.input = input;
            try {
                if (input.getState() != AudioRecord.STATE_INITIALIZED)
                    throw new IllegalStateException("录音设备不可用");
                int id = input.getAudioSessionId();
                if (AcousticEchoCanceler.isAvailable()) {
                    echo = AcousticEchoCanceler.create(id);
                    if (echo != null) echo.setEnabled(true);
                }
                if (NoiseSuppressor.isAvailable()) {
                    noise = NoiseSuppressor.create(id);
                    if (noise != null) noise.setEnabled(true);
                }
                preparedAt = SystemClock.elapsedRealtime();
            } catch (RuntimeException failed) {
                release();
                throw failed;
            }
        }

        void release() {
            if (echo != null) try { echo.release(); } catch (RuntimeException ignored) {}
            if (noise != null) try { noise.release(); } catch (RuntimeException ignored) {}
            try {
                if (input.getRecordingState() == AudioRecord.RECORDSTATE_RECORDING) input.stop();
            } catch (RuntimeException ignored) {}
            try { input.release(); } catch (RuntimeException ignored) {}
        }
    }

    private void prepareRecorder(long epoch) {
        VoiceAudio.Device<Recorder> owner = audio.newRecorder();
        if (ready) {
            // A long-running call has no startup timer when the user unmutes.
            unmuteUntil = SystemClock.elapsedRealtime() + VoiceUplink.STARTUP_MS;
            main.postDelayed(unmuteDeadline, VoiceUplink.STARTUP_MS);
        }
        stage("mic-prepare");
        workers.execute(() -> {
            try {
                if (!current(epoch) || owner != audio.recorder() || muted || paused) return;
                owner.prepare(() -> {
                    int min = AudioRecord.getMinBufferSize(16000, AudioFormat.CHANNEL_IN_MONO,
                            AudioFormat.ENCODING_PCM_16BIT);
                    if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED)
                        throw new SecurityException("麦克风权限已撤销");
                    // The driver query can outlive a mute or a re-dial, even
                    // when the transport generation survives that change.
                    if (!current(epoch) || owner != audio.recorder() || muted || paused
                            || !VoiceArbiter.shared().ownsRealtimeCall(arbiterOwnerId))
                        throw new IllegalStateException("录音设备准备已取消");
                    return new Recorder(new AudioRecord(MediaRecorder.AudioSource.VOICE_COMMUNICATION,
                            16000, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT, Math.max(min * 2, 3200)));
                });
                main.post(() -> {
                    if (!current(epoch) || owner != audio.recorder() || muted || paused) return;
                    stageAt("mic-prepared", owner.get().preparedAt);
                    if (uplink == null) prepareAudio(epoch);
                });
            } catch (RuntimeException unavailable) {
                main.post(() -> {
                    if (current(epoch) && owner == audio.recorder() && !muted && !paused)
                        pauseForInterruption("audio_unavailable");
                });
            }
        });
    }

    private void startAudioPipeline() {
        if (expireStartup()) return;
        if (unmuteUntil != 0 && SystemClock.elapsedRealtime() >= unmuteUntil)
            throw new IllegalStateException("录音设备准备超时");
        if (!hasPermission() || !VoiceArbiter.shared().ownsRealtimeCall(arbiterOwnerId)
                || VoiceArbiter.shared().webCaptureOutstanding() || focusRequest == null || muted || paused)
            throw new IllegalStateException("录音授权或设备已变更");
        final AudioRecord capture = audio.recorder().get().input;
        stage("mic-activate");
        capture.startRecording();
        if (expireStartup()) return;
        if (capture.getRecordingState() != AudioRecord.RECORDSTATE_RECORDING
                || (unmuteUntil != 0 && SystemClock.elapsedRealtime() >= unmuteUntil)) {
            throw new IllegalStateException("录音设备不可用");
        }
        main.removeCallbacks(unmuteDeadline);
        unmuteUntil = 0;

        final long epoch = generation;
        final DoubaoRealtimeClient socket = wsClient;
        final long handle = rustHandle;
        final boolean personalScreen = personalRouteActive && phoneScreen != null;
        final VoiceUplink stream = VoiceUplink.forCall(phoneScreen != null, personalRouteActive);
        signalAt = 0;
        uplink = stream;
        main.postDelayed(microphoneDeadline, 2000L);
        stage("mic-start");
        workers.execute(() -> sendAudio(epoch, stream, socket, handle));
        workers.execute(() -> {
            byte[] chunk = new byte[1280];
            int bargeFrames = 0;
            long bargeGeneration = playbackGeneration;
            boolean firstFrame = true, firstSignal = true;
            long lastActivityAt = 0;
            ScreenInput filter = new ScreenInput();
            try {
            while (current(epoch) && uplink == stream && !paused) {
                // A blocking read and its queued callback can cross a reply boundary.
                final long reply = playbackGeneration;
                int n;
                try {
                    n = capture.read(chunk, 0, stream.readBytes(personalScreen));
                } catch (RuntimeException unavailable) {
                    n = -1;
                }
                if (!current(epoch) || uplink != stream || paused || muted) break;
                if (n < 0) {
                    main.post(() -> {
                        if (current(epoch) && uplink == stream) pauseForInterruption("audio_unavailable");
                    });
                    break;
                }
                if (n == 0) { SystemClock.sleep(10); continue; }
                if (firstFrame) stage("capture-frame");
                float rms = computeRms(chunk, n);
                long now = SystemClock.elapsedRealtime();
                if (personalScreen && rms > 0.14f) {
                    if (now - signalAt >= 300) stage("screen-signal");
                    signalAt = now;
                }
                byte[] outgoing = chunk;
                if (personalScreen && n == 640) {
                    outgoing = filter.apply(chunk, rms, waitingForScreenAnswer);
                } else filter.clear();
                if (!stream.offer(outgoing, n)) {
                    main.post(() -> {
                        if (current(epoch) && uplink == stream)
                            stopSessionAndService("语音发送失败，网络过慢，请重试");
                    });
                    break;
                }
                if (firstFrame) {
                    firstFrame = false;
                    main.post(() -> {
                        if (!current(epoch) || uplink != stream) return;
                        main.removeCallbacks(microphoneDeadline);
                        captured = true;
                        notifyUi();
                    });
                }
                lastRms = rms;
                if (firstSignal && rms > 0.14f) { stage("capture-signal"); firstSignal = false; }
                if (BuildConfig.DEBUG && rms > 0.14f) lastVoiceAt = now;
                if (rms > 0.14f && now - lastActivityAt >= 1000L) {
                    lastActivityAt = now;
                    main.post(() -> {
                        if (current(epoch) && uplink == stream && !paused && !muted) {
                            feedLocalEvent("{\"type\":\"voice_activity\",\"nowMs\":" + now + "}");
                        }
                    });
                }
                if (bargeGeneration != reply) {
                    bargeGeneration = reply;
                    bargeFrames = 0;
                }
                if (reply == playbackGeneration && speakingOrDraining() && rms > 0.24f) {
                    if (++bargeFrames >= (personalScreen && n==640 ? 6 : 3)) {
                        bargeFrames = 0;
                        main.post(() -> {
                            if (current(epoch) && uplink == stream && !paused && !muted
                                    && reply == playbackGeneration && speakingOrDraining()) {
                                // Boosted speaker echo alone can pass the RMS threshold. Keep
                                // explicit interrupts and the microphone uplink independent.
                                VoiceAudio.Device<AudioTrack> output = audio.player();
                                if (output != null && speaker.onSpeaker(output.get())) return;
                                interruptReply();
                            }
                        });
                    }
                } else {
                    bargeFrames = 0;
                }
            }
            } finally {
                filter.clear();
                java.util.Arrays.fill(chunk, (byte)0);
            }
        });
    }

    // A single writer drains the prefix and live frames in FIFO order. No
    // recorder lock is held during I/O. A new mute/resume gets a new stream.
    private void sendAudio(long epoch, VoiceUplink stream, DoubaoRealtimeClient socket, long handle) {
        BooleanSupplier currentStream = () -> current(epoch) && stream == uplink && !paused
                && !muted && socket == wsClient && !stream.closed();
        boolean first = true;
        try {
            byte[] pcm;
            while ((pcm = stream.take()) != null && currentStream.getAsBoolean()) {
                if (!RealtimeCoreBridge.shouldSendUplink(handle) || !socket.sendAudio(pcm, currentStream)) {
                    main.post(() -> {
                        if (currentStream.getAsBoolean()) pauseForInterruption("network_error");
                    });
                    return;
                }
                if (BuildConfig.DEBUG) ++screenTxFrames;
                if (first && currentStream.getAsBoolean()) { stage("uplink-frame"); first = false; }
            }
        } catch (InterruptedException interrupted) {
            Thread.currentThread().interrupt();
        }
    }

    private void preparePlayback(long epoch) {
        VoiceAudio.Device<AudioTrack> owner = audio.newPlayer();
        stage("player-prepare");
        player.execute(() -> {
            try {
                owner.prepare(this::startPlayback);
                long preparedAt = SystemClock.elapsedRealtime();
                main.post(() -> {
                    if (!current(epoch) || owner != audio.player() || paused) return;
                    stageAt("player-ready", preparedAt);
                    if (audio.sessionReady && !ready && (muted || uplink != null)) prepareAudio(epoch);
                });
            } catch (RuntimeException unavailable) {
                main.post(() -> {
                    if (current(epoch) && owner == audio.player() && !paused)
                        pauseForInterruption("audio_unavailable");
                });
            }
        });
    }

    private AudioTrack startPlayback() {
        int minPlay = AudioTrack.getMinBufferSize(24000, AudioFormat.CHANNEL_OUT_MONO, AudioFormat.ENCODING_PCM_16BIT);
        boolean enhance = V5Stage.enabled(this)
                && getSharedPreferences("companion-v3", MODE_PRIVATE).getBoolean(VoiceSpeaker.PREF, false);
        int normalBytes = Math.max(minPlay * 2, 4800);
        // The worker primes the queue once per reply on tracks supporting a low start threshold.
        int bufferBytes = enhance && Build.VERSION.SDK_INT >= 31 ? Math.max(normalBytes, 19200) : normalBytes;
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
                .setBufferSizeInBytes(bufferBytes)
                .setTransferMode(AudioTrack.MODE_STREAM);
        if (Build.VERSION.SDK_INT >= 26) {
            tb.setPerformanceMode(AudioTrack.PERFORMANCE_MODE_LOW_LATENCY);
        }
        AudioTrack track = tb.build();
        try {
            playout.configure(false);
            if (enhance) {
                speaker.attach(track, audioManager, main);
                if (Build.VERSION.SDK_INT >= 31) {
                    try {
                        // A second hardware preroll can swallow short replies even after done.
                        playout.configure(track.setStartThresholdInFrames(1) == 1);
                    } catch (RuntimeException ignored) {
                        // An OEM may not support a separate threshold. Restore the normal queue limit.
                        try { track.setBufferSizeInFrames(normalBytes / 2); } catch (RuntimeException unavailable) {}
                    }
                }
            }
            track.play();
            return track;
        } catch (RuntimeException unavailable) {
            releaseTrack(track);
            throw unavailable;
        }
    }

    private void releaseTrack(AudioTrack track) {
        speaker.detach(track);
        try { track.pause(); track.flush(); track.stop(); } catch (RuntimeException ignored) {}
        try { track.release(); } catch (RuntimeException ignored) {}
    }

    private void enqueuePlayback(long gen, String delta) {
        final long epoch = generation;
        final RealtimePCMStream stream = playbackStream;
        final VoiceAudio.Device<AudioTrack> owner = audio.player();
        if (stream == null || owner == null || gen != playbackGeneration || paused || !audio.sessionReady) return;
        boolean watchEnd = delta == null && personalRouteActive;
        if (watchEnd) draining = stream;
        player.execute(() -> {
            // Do not compare against playbackStream: done may already have detached this reply.
            AudioTrack track = owner.get();
            BooleanSupplier valid = () -> current(epoch) && gen == playbackGeneration
                    && owner == audio.player() && !paused && discarded != stream;
            if (track == null || !valid.getAsBoolean()) {
                if (watchEnd) main.post(() -> finishTail(stream));
                return;
            }
            if (writtenStream != stream) {
                writtenStream = stream;
                framesWritten = 0;
            }
            try {
                byte[] pcm = delta == null ? stream.finish() : stream.decode(Base64.decode(delta, Base64.DEFAULT));
                boolean waiting = playout.pending(stream);
                byte[] readyPcm = playout.offer(stream, pcm, delta == null);
                if (readyPcm != null) {
                    if (readyPcm.length > 0) writePCM(readyPcm, stream, track, owner, valid, epoch);
                } else if (!waiting) {
                    // Never block the player while waiting for more packets. Both the timer
                    // and its worker job can outlive this call or be overtaken by done.
                    main.postDelayed(() -> {
                        if (!valid.getAsBoolean()) return;
                        player.execute(() -> {
                            if (!valid.getAsBoolean()) return;
                            byte[] tail = playout.expire(stream);
                            if (tail != null) writePCM(tail, stream, track, owner, valid, epoch);
                        });
                    }, personalRouteActive && phoneScreen != null ? 95 : PlaybackBuffer.WAIT_MS);
                }
            } catch (RuntimeException badPacket) {
                playout.expire(stream);
                stream.abort();
            } finally {
                if (watchEnd && draining == stream) {
                    long frames = framesWritten;
                    long deadline = SystemClock.elapsedRealtime() + 1500;
                    main.post(() -> checkTail(stream, track, frames, valid, deadline));
                }
            }
        });
    }

    private void checkTail(RealtimePCMStream stream, AudioTrack track, long frames,
                           BooleanSupplier valid, long deadline) {
        if (draining != stream) return;
        try {
            if (valid.getAsBoolean() && SystemClock.elapsedRealtime() < deadline
                    && Integer.toUnsignedLong(track.getPlaybackHeadPosition()) < frames) {
                main.postDelayed(() -> checkTail(stream, track, frames, valid, deadline), 32);
                return;
            }
        } catch (RuntimeException closed) { /* Owner released its device. */ }
        finishTail(stream);
    }

    private void finishTail(RealtimePCMStream stream) {
        if (draining != stream) return;
        draining = null;
        notifyUi();
    }

    private void writePCM(byte[] pcm, RealtimePCMStream stream, AudioTrack track,
                          VoiceAudio.Device<AudioTrack> owner, BooleanSupplier valid, long epoch) {
        try {
            for (int offset = 0; offset < pcm.length && valid.getAsBoolean();) {
                // Recheck ownership between bounded writes even when the server sends a large delta.
                int bytes = Math.min(pcm.length - offset, SpeakerBoost.CHUNK_BYTES);
                boolean trackStart = BuildConfig.DEBUG && framesWritten == 0 && phoneScreen != null;
                int head = trackStart ? headPosition(track) : -1;
                int written = speaker.write(track, pcm, offset, bytes);
                if (!valid.getAsBoolean()) {
                    // A blocking write can race immediate flush. Clear its late remainder
                    // before the serial executor admits any new audio on the same track.
                    if (owner == audio.player() && !paused && current(epoch)) flushPlayback(track);
                    return;
                }
                if (written <= 0 || (written & 1) != 0) {
                    stream.abort();
                    return;
                }
                offset += written;
                framesWritten += written / 2;
                if (trackStart) {
                    stage("screen-write");
                    if (head >= 0) {
                        long deadline = SystemClock.elapsedRealtime() + 800;
                        main.post(() -> observePlayback(track, valid, head, deadline));
                    }
                }
                if (firstPlayback) {
                    stage("playback-frame");
                    firstPlayback = false;
                }
            }
        } catch (RuntimeException badTrack) {
            stream.abort();
        }
    }

    private static int headPosition(AudioTrack track) {
        try { return track.getPlaybackHeadPosition(); }
        catch (RuntimeException closed) { return -1; }
    }

    private void observePlayback(AudioTrack track, BooleanSupplier valid, int head, long deadline) {
        if (!valid.getAsBoolean() || SystemClock.elapsedRealtime() > deadline) return;
        int position = headPosition(track);
        if (position < 0) return;
        if (position > head) stage("screen-playing");
        else main.postDelayed(() -> observePlayback(track, valid, head, deadline), 12L);
    }

    private void flushPlayback() {
        VoiceAudio.Device<AudioTrack> owner = audio.player();
        flushPlayback(owner == null ? null : owner.get());
    }

    private static void flushPlayback(AudioTrack track) {
        if (track == null) return;
        try {
            track.pause();
            track.flush();
            track.play();
        } catch (Exception ignored) {
        }
    }

    private void stopMicrophone() {
        main.removeCallbacks(microphoneDeadline);
        main.removeCallbacks(unmuteDeadline);
        unmuteUntil = 0;
        VoiceUplink stream = uplink;
        uplink = null;
        if (stream != null) stream.close();
        captured = false;
        lastRms = 0;
        audio.stopRecorder();
    }

    private void stopAudioPipeline() {
        draining = null;
        playbackStream = null;
        stopMicrophone();
        audio.close();
        abandonAudioFocus();
    }

    private void pauseForInterruption(String reason) {
        if (!active.get()) return;
        completedUser = "";
        boolean broken = !ready || "network_error".equals(reason);
        if (paused && !broken) return;
        paused = true;
        limits.captureState(paused, muted, SystemClock.elapsedRealtime());
        main.removeCallbacks(startupDeadline);
        if (broken) {
            if (phoneScreen != null && phoneScreen == PhoneScreenService.active())
                PhoneScreenService.stopSharing();
            reconnectRequired = true;
            closeTransport();
        }
        feedLocalEvent("{\"type\":\"pause_interruption\",\"reason\":\"" + reason + "\"}");
        releaseWakeLock();
        statusLine = "audio_unavailable".equals(reason) ? "麦克风不可用，点击继续重试"
                : broken ? "连接已中断，点击继续重新连接" : "已暂停，点击继续";
        notifyUi();
    }

    private void closeTransport() {
        generation++;
        if (screenPreflight != null) screenPreflight.cancel();
        screenPreflight = null;
        cancelPhoneRead();
        ready = false;
        DoubaoRealtimeClient client = wsClient;
        wsClient = null;
        if (client != null) workers.execute(client::close);
        DoubaoRealtimeClient.Ticket ticket = activeTicket;
        activeTicket = null;
        personalRouteActive = false;
        if (ticket != null) releaseTicket(activeToken, ticket);
        activeToken = "";
    }

    private void releaseTicket(String token, DoubaoRealtimeClient.Ticket ticket) {
        Runnable release = () -> authProvider.requestStopTicket(getApplicationContext(), token, ticket.taskId, ticket.roomId);
        // An HTTP start may finish after onDestroy. Always release that late ticket too.
        if (workers.isShutdown()) new Thread(release, "kw-late-ticket-stop").start();
        else workers.execute(release);
    }

    private void finishSession(String finalStatus) {
        if (!active.getAndSet(false)) return;
        main.removeCallbacks(idleWatchdog);
        main.removeCallbacks(startupDeadline);
        closeTransport();
        stopAudioPipeline();
        VoiceArbiter.shared().release(VoiceArbiter.Mode.REALTIME_CALL, arbiterOwnerId);
        if (rustHandle != 0L) {
            RealtimeCoreBridge.destroy(rustHandle);
            rustHandle = 0L;
        }
        releaseWakeLock();
        paused = muted = false;
        state = "idle";
        String ended = target;
        target = completedUser = liveAi = liveUser = persona = "";
        lastRms = 0;
        host = null;
        if (phoneScreen != null) phoneScreen.setSampling(false);
        phoneScreen = null;
        history = null;
        lastStatusLine = statusLine = finalStatus;
        stopForeground(STOP_FOREGROUND_REMOVE);
        for (StateListener listener : listeners) listener.onCallEnded(ended, finalStatus);
    }

    private void stopSessionAndService(String finalStatus) {
        finishSession(finalStatus);
        stopSelfResult(lastStartId);
    }

    private void requestAudioFocus() {
        if (audioManager == null) return;
        if (Build.VERSION.SDK_INT >= 26) {
            // A warm resume may reuse the same socket. Ignore queued callbacks
            // from an older focus request even within one transport generation.
            long requestId = ++focusGeneration;
            focusRequest = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT_EXCLUSIVE)
                    .setAudioAttributes(new AudioAttributes.Builder()
                            .setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
                            .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                            .build())
                    .setOnAudioFocusChangeListener(change -> {
                        if (focusRequest == null || requestId != focusGeneration || !active.get() || paused) return;
                        if (change == AudioManager.AUDIOFOCUS_LOSS || change == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT) {
                            pauseForInterruption("audio_focus_loss");
                        }
                    }, main)
                    .build();
            if (audioManager.requestAudioFocus(focusRequest) != AudioManager.AUDIOFOCUS_REQUEST_GRANTED) {
                throw new IllegalStateException("音频焦点不可用");
            }
        }
    }

    private void abandonAudioFocus() {
        if (audioManager != null && Build.VERSION.SDK_INT >= 26 && focusRequest != null) {
            AudioFocusRequest previous = focusRequest;
            focusRequest = null;
            audioManager.abandonAudioFocusRequest(previous);
        }
    }

    private void acquireWakeLock() {
        PowerManager pm = (PowerManager) getSystemService(POWER_SERVICE);
        if (pm != null && wakeLock == null) {
            wakeLock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "baifan:realtime-voice");
            wakeLock.setReferenceCounted(false);
            renewWakeLock();
        }
    }

    // Renew the non-reference-counted lock only while the same call is live.
    // A stalled service still loses the lock when the bounded lease expires.
    private void renewWakeLock() {
        wakeLock.acquire(60 * 60_000L);
        renewWakeLockAt = SystemClock.elapsedRealtime() + 55 * 60_000L;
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

    private String visibleStatus() {
        if (active.get() && ready && !paused && !muted && !captured) return "正在启动麦克风…";
        if (active.get() && !ready && !paused) {
            if (muted) return "已静音，正在连接…";
            if (captured) return "本机收音中，连接后发送";
        }
        return statusLine;
    }

    private Notification buildNotification() {
        PendingIntent returnPi = PendingIntent.getActivity(this, 3,
                new Intent(this, CompanionActivity.class)
                        .setData(android.net.Uri.fromParts("kw-voice", callId, null))
                        .putExtra("talk", false)
                        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP),
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        PendingIntent mutePi = PendingIntent.getService(
                this, 1, new Intent(this, VoiceSessionService.class).setAction(ACTION_TOGGLE_MUTE)
                        .setData(android.net.Uri.fromParts("kw-voice", callId, null)).putExtra("callId", callId),
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
        PendingIntent stopPi = PendingIntent.getService(
                this, 2, new Intent(this, VoiceSessionService.class).setAction(ACTION_STOP)
                        .setData(android.net.Uri.fromParts("kw-voice", callId, null)).putExtra("callId", callId),
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
        Notification.Builder b = Build.VERSION.SDK_INT >= 26
                ? new Notification.Builder(this, CHANNEL_ID)
                : new Notification.Builder(this);
        return b.setSmallIcon(android.R.drawable.ic_btn_speak_now)
                .setContentTitle(BuildConfig.BRAND_DISPLAY_NAME + " · 豆包实时语音")
                .setContentText(visibleStatus())
                .setContentIntent(returnPi)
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
        String projection = visibleStatus() + muted;
        if (projection.equals(previousNotification)) return;
        previousNotification = projection;
        NotificationManager nm = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
        if (nm != null) nm.notify(NOTIFICATION_ID, buildNotification());
    }

    private void notifyListener(StateListener l) {
        String visibleState = draining != null && !paused ? "speaking" : state;
        if (active.get() && !paused && (!ready || (!muted && !captured)))
            visibleState = captured && !muted ? "buffering" : "starting";
        l.onVoiceState(visibleState, active.get(), muted, paused, visibleStatus(), liveUser, liveAi, lastRms);
    }

    // Only the personal voice path lacks a same-origin start ticket. Prepare the
    // existing engine's pool once, with no ticket, microphone data, image or message.
    private void prepareScreenTransport(PhoneScreenService screen) {
        ScreenPreflight task = new ScreenPreflight();
        screenPreflight = task;
        long epoch = generation;
        Context app = getApplicationContext();
        workers.execute(() -> {
            if (!current(epoch)) return;
            stage("screen-preflight-start");
            boolean prepared = task.run(() -> VoiceTicketHttp.open(app,
                            new java.net.URL(BuildConfig.API_BASE_URL + "/gpt/chat")),
                    () -> current(epoch) && screen.allowed());
            if (current(epoch)) stage(prepared ? "screen-preflight-ready" : "screen-preflight-missed");
        });
    }

    private void notifyUi() {
        if (!active.get()) return;
        if (phoneScreen != null) {
            boolean sampling = ready && captured && !paused && !muted
                    && screenRouteAllowed(voice, personalRouteActive, activeTicket);
            phoneScreen.setSampling(sampling);
            if (sampling && personalRouteActive && screenPreflight == null && phoneScreen.allowed()) {
                prepareScreenTransport(phoneScreen);
            } else if (!sampling && screenPreflight != null) screenPreflight.cancel();
        }
        updateNotification();
        for (StateListener listener : listeners) notifyListener(listener);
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
        finishSession("通话已结束，麦克风已释放");
        writer.shutdownNow();
        player.shutdownNow();
        workers.shutdown();
        if (instance == this) instance = null;
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }
}
