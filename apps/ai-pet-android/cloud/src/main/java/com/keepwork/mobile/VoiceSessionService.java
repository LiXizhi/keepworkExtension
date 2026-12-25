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
import java.util.concurrent.RejectedExecutionException;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.TimeUnit;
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
    static final String EXTRA_PERSONAL_FISH = "personalFish";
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

    static boolean canLeadVideo(String key) {
        VoiceSessionService svc = instance;
        return BuildConfig.PERSONAL_VOICE && svc != null && key != null && !key.isEmpty()
                && svc.personalRouteActive && canAddScreen(key);
    }

    static boolean canAddScreen(String key) {
        VoiceSessionService svc = instance;
        return canPauseForInput(key) && svc.phoneScreen == null && svc.matchesTarget()
                && screenRouteAllowed(svc.dragonVoice, svc.personalRouteActive, svc.activeTicket);
    }

    // Projection, the call and the Rust handle are owned by the main thread.
    // A tools-only update keeps the existing socket, history and mic state.
    static boolean attachScreen(String key, PhoneScreenService screen) {
        VoiceSessionService svc = instance;
        if (!canAddScreen(key) || !screen.allowed()) return false;
        svc.cancelPhoneRead();
        svc.recognition.reset();
        svc.phoneScreen = screen;
        svc.recovery.clearShareState();
        svc.resetListening(svc.uplink);
        if (svc.uplink != null) svc.uplink.setScreenSharing(true);
        svc.stage("screen-attach");
        svc.feedLocalEvent("{\"type\":\"set_phone_screen\",\"enabled\":true}");
        svc.notifyUi();
        if (svc.paused) svc.showSharingPause();
        return svc.phoneScreen == screen;
    }

    static void detachScreen(PhoneScreenService screen) {
        VoiceSessionService svc = instance;
        if (svc == null || svc.phoneScreen != screen) return;
        screenInvalidated(screen);
        if (svc.reading != null && svc.reading.id != null && svc.ready && !svc.paused && !svc.muted)
            svc.reportScreen(svc.reading.id, "共享已停止，本轮没有可用画面。", null);
        svc.cancelPhoneRead();
        svc.recognition.reset();
        svc.phoneScreen = null;
        svc.recovery.sharingEnded();
        svc.resetListening(svc.uplink);
        if (svc.uplink != null) svc.uplink.setScreenSharing(false);
        if (svc.screenPreflight != null) svc.screenPreflight.cancel();
        svc.screenPreflight = null;
        svc.stage("screen-detach");
        svc.feedLocalEvent("{\"type\":\"set_phone_screen\",\"enabled\":false}");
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
    private final ScheduledExecutorService player = Executors.newSingleThreadScheduledExecutor();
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
    private volatile PhoneScreenService phoneScreen;
    private CompanionTextClient phoneRead;
    private ScreenPreflight screenPreflight;
    // Debug metrics have no transcripts, audio, pixels, URLs or account values.
    private volatile long lastVoiceAt, screenTxFrames;
    private volatile long lastAudioSentAt;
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
    private boolean awaitingRenewedSpeech;
    private RelayStore relayStore;

    private boolean current(long epoch) {
        return generation == epoch && active.get() && instance == this;
    }

    private boolean matchesTarget() {
        return matchesTarget(authProvider.resolveToken(this));
    }

    private boolean voiceScreenCurrent(PhoneScreenService screen, long content) {
        return voiceScreenCurrent(screen, content, authProvider.resolveToken(this));
    }

    private boolean voiceScreenCurrent(PhoneScreenService screen, long content, String token) {
        return screen != null && screen == phoneScreen && !target.isEmpty() && targetValidator != null
                && screen.canReportVoice(content, target,
                new CompanionSession.VoiceLogin(authProvider.providerId(), token), host);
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
                stage("voice-end-target");
                stopSessionAndService("会话目标已更改，请重新连接");
                return;
            }
            if (!hasPermission()) {
                stage("voice-end-permission");
                stopSessionAndService("录音授权已失效，请重新连接");
                return;
            }
            if (limits.inactiveExpired(now)) {
                stage("voice-end-inactive");
                stopSessionAndService(paused ? "暂停时间较长，已自动断开" : "静音时间较长，已自动断开");
                return;
            }
            if (!paused && wakeLock != null && now >= renewWakeLockAt) {
                try { renewWakeLock(); }
                catch (RuntimeException unavailable) { pauseForInterruption("audio_unavailable"); }
            }
            // A closing upstream socket can lose its final error event. On the
            // paired route rotate during genuine quiet, while audio still flows.
            if (personalRouteActive && ready && captured && !paused && !muted
                    && phoneScreen == null && !speakingOrDraining() && "listening".equals(state)
                    && wsClient != null && wsClient.isOpen()
                    && limits.quietSegmentDue(now, lastVoiceAt, lastAudioSentAt)) {
                CompanionSession session = CompanionSession.current();
                if (session != null && session.proposal().isEmpty() && !session.inFlightForDisplay())
                    renewSilentSession();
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
    private volatile AudioFocusRequest focusRequest;
    private volatile long focusGeneration;
    private volatile boolean outputOnDemand;
    private Object modeGuard;
    private final VoicePlaybackFocus outputFocus = new VoicePlaybackFocus();
    private final Runnable probePlayback = () -> {
        int head = drainingHead();
        outputFocus.probe(SystemClock.elapsedRealtime(), head);
    };
    private final Runnable stalledPlayback = this::checkStalledPlayback;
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
    private int replyStartHead;
    private int videoUnderruns = -1;
    private volatile RealtimePCMStream observedHead;

    private boolean speakingOrDraining() {
        return draining != null || "speaking".equals(state);
    }

    // Main thread. A completed response needs no network cancellation.
    private void interruptReply() {
        if (recovery.ownsTurn() && direct != null && !direct.chosen) {
            cancelPhoneRead();
            recovery.newSpeech();
            recognition.reset();
            notifyUi();
            return;
        }
        if (draining != null) {
            if (direct != null && direct.chosen) {
                recovery.newSpeech();
                cancelDirect();
            }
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
            stage("voice-pause-invalid");
            muted = !muted;
            limits.captureState(paused, muted, SystemClock.elapsedRealtime());
            feedLocalEvent("{\"type\":\"set_muted\",\"muted\":" + muted + "}");
            if (muted) {
                if (direct != null && direct.guard != null) suppressScreenReply = true;
                cancelPhoneRead();
                stopMicrophone();
            }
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
        recovery.clearShareState();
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
        if (intent.getBooleanExtra(EXTRA_PERSONAL_FISH, false)) {
            CompanionSession session = CompanionSession.current();
            dragonVoice = session == null ? null : session.fishVoiceForCall(target);
            if (dragonVoice == null) {
                stopSessionAndService("大肥鱼声线已更改，请重新开始通话");
                return;
            }
        } else {
            String selected = extra(intent, EXTRA_VOICE);
            dragonVoice = selected.isEmpty() ? null :
                    new DragonVoice.Profile(selected, intent.getBooleanExtra(EXTRA_CLONE_3, false));
        }
        voice = dragonVoice == null ? BuildConfig.REALTIME_DEFAULT_VOICE : dragonVoice.voice;
        persona = extra(intent, EXTRA_INSTRUCTIONS);
        String turns = extra(intent, EXTRA_CONTEXT);
        try {
            history = turns.isEmpty() ? new JSONArray() : new JSONArray(turns);
            startedAt = SystemClock.elapsedRealtime();
            limits = new VoiceSessionLimits(BuildConfig.REALTIME_IDLE_SILENCE_PAUSE_SECS);
            awaitingRenewedSpeech = false;
            limits.captureState(paused, muted, startedAt);
            phoneScreen = PhoneScreenService.active();
            if (phoneScreen != null && !phoneScreen.allowed()) phoneScreen = null;
            JSONObject config = new JSONObject()
                    .put("protocol", BuildConfig.REALTIME_PROTOCOL)
                    // Some servers accept mid-call updates but select only tools from session.create.
                    // Declaration does not authorize an image or a readable turn.
                    .put("declarePhoneScreen", CompanionTextClient.supported())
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
        stage("voice-pause-invalid");
        if (!matchesTarget() || !hasPermission()) {
            stopSessionAndService("会话或录音授权已失效，请重新连接");
            return;
        }
        ownMic();
        paused = false;
        limits.captureState(paused, muted, SystemClock.elapsedRealtime());
        if (reconnectRequired || !ready) {
            connectWithHistory(tapAt);
        } else {
            // The socket survived the pause, but the microphone still needs to be
            // reacquired. Give WebView teardown and the watchdog a fresh deadline.
            ready = false;
            beginTiming(tapAt);
            stage("resume-start");
            feedLocalEvent("{\"type\":\"resume_by_user\",\"nowMs\":" + SystemClock.elapsedRealtime() + "}");
        }
    }

    private void connectWithHistory(long tapAt) {
        try {
            feedLocalEvent(new JSONObject().put("type", "network_reconnected")
                    .put("nowMs", SystemClock.elapsedRealtime()).put("requireHistoryWriteAck", true)
                    .put("contextTurns", history).toString());
            if (active.get() && !paused) connect(tapAt);
        } catch (Exception invalid) {
            stopSessionAndService("恢复上下文失败，请重新连接");
        }
    }

    private static boolean silenceExpiry(String frame) {
        if (!frame.contains("45000003")) return false;
        try {
            JSONObject event = new JSONObject(frame);
            JSONObject error = event.optJSONObject("error");
            Object code = event.has("code") ? event.opt("code") : error == null ? null : error.opt("code");
            return VoiceSessionLimits.silenceExpiry(event.optString("type"), code);
        } catch (org.json.JSONException malformed) {
            return false;
        }
    }

    // Rotate a healthy quiet segment or handle an explicit silence expiry before
    // the core enters Failed. Actual disconnects still require a user tap.
    private void renewSilentSession() {
        long now = SystemClock.elapsedRealtime();
        if (!matchesTarget() || !hasPermission()) {
            stopSessionAndService("会话或录音授权已失效，请重新连接");
            return;
        }
        if (paused || muted || !captureAuthorized() || uplink == null || uplink.closed()
                || !VoiceArbiter.shared().ownsRealtimeCall(arbiterOwnerId)
                || VoiceArbiter.shared().webCaptureOutstanding()
                || !limits.allowRenewal(now, ready, captured)) {
            pauseForInterruption("network_error");
            return;
        }
        stage("silence-renew");
        awaitingRenewedSpeech = true;
        // Invalidate queued writes and late results before retiring any devices.
        // Keep the same foreground call, focus listener, wake lock and start time.
        closeTransport();
        closeAudioDevices();
        completedUser = liveUser = liveAi = "";
        if (phoneScreen != null && phoneScreen == PhoneScreenService.active())
            PhoneScreenService.stopSharing();
        CompanionSession session = CompanionSession.current();
        if (session != null) session.discardInterruptedTurn(target);
        // An automatic renewal has no user tap. Releasing the old devices can
        // block, so start the handshake deadline in beginTiming, after cleanup.
        // Manual start and resume still count from the original tap.
        if (active.get() && !paused && !muted) connectWithHistory(0L);
    }

    // Debug diagnostics contain only fixed stage names and elapsed time.
    private void stage(String name) {
        stageAt(name, SystemClock.elapsedRealtime());
    }

    private void stageAt(String name, long when) {
        if (BuildConfig.DEBUG)
            android.util.Log.d("PetVoice", name + " +" + Math.max(0, when - connectAt) + "ms");
    }

    // ScreenSpeechStream uses the same monotonic clock from its socket
    // reader and the main thread. stageAt only reads the volatile origin.
    void traceSpeechStage(String label, long elapsed) {
        stageAt(label, elapsed);
    }

    private void beginTiming(long tapAt) {
        long now = SystemClock.elapsedRealtime();
        firstPlayback = true;
        if (BuildConfig.DEBUG) observedStages.clear();
        connectAt = tapAt > 0 && tapAt <= now ? tapAt : now;
        screenTxFrames = lastVoiceAt = lastAudioSentAt = 0;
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
        boolean personal = dragonVoice != null && dragonVoice.personal();
        String fishSpeaker = personal ? dragonVoice.fishSpeaker : null;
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
                    route = PersonalVoice.route(getApplicationContext(), "/rt", fishSpeaker);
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
        heldRelayCancel = false;
        recentFinalIds.clear();
        localCapable = false;
        recovery.reset();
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
                boolean expired = silenceExpiry(text);
                main.post(() -> {
                    if (current(epoch) && rustHandle != 0L) {
                        if (expired) { renewSilentSession(); return; }
                        if (personal && localEvent(text)) return;
                        if (BuildConfig.DEBUG) traceReply(text, receivedAt);
                        if (dragonVoice != null && sessionEvent) {
                            try {
                                if (dragonVoice.rejects(new JSONObject(text))) {
                                    stopSessionAndService("网关返回了其他音色，请在伙伴声音中重新选择");
                                    return;
                                }
                            } catch (org.json.JSONException ignored) { /* The core validates events. */ }
                        }
                        if (personal && text.contains("conversation.item.input_audio_transcription.started")) {
                            try {
                                if ("conversation.item.input_audio_transcription.started".equals(
                                        new JSONObject(text).optString("type"))) {
                                    recognition.started();
                                    if (phoneScreen != null) {
                                        // Rust also abandons a pending tool on 'started'.
                                        // Let the first real delta/final begin the next turn
                                        // instead. Mic barge-in and consent changes stay live.
                                        if (holdScreenStart()) {
                                            stage("screen-start-held");
                                            return;
                                        }
                                        stage("screen-asr-start");
                                        // Invalidate the old image and reply without
                                        // erasing an already captured quiet tail.
                                        clearVisualTurn();
                                    } else {
                                        stage("voice-started");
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

    // Negotiated only on the pinned personal voice socket. A listen reset
    // erases the previous route's samples, including on mute and detach.
    private final VoiceRecovery recovery = new VoiceRecovery();
    private volatile boolean localCapable;
    private VoiceUplink localInput;
    private volatile boolean waitingForLocalChat;
    private boolean heldRelayCancel;
    private final java.util.ArrayDeque<String> recentFinalIds = new java.util.ArrayDeque<>();

    // The relay emits an untagged cancellation immediately before a possible
    // barge-in. Release that one notification only on confirmed new input.
    // Never cancel a later response, or send a cancel upstream.
    private void releaseRelayCancel() {
        if (!heldRelayCancel) return;
        heldRelayCancel = false;
        if (rustHandle != 0L)
            applyRustEnvelope(RealtimeCoreBridge.feedServerJson(rustHandle,
                    "{\"type\":\"response.canceled\",\"relay_barge_in\":true}"));
    }

    private void resetListening(VoiceUplink input) {
        if (input != null && input == localInput) recovery.routeChanged();
        else recovery.reset();
        localInput = input;
        if (!personalRouteActive || !localCapable || wsClient == null) return;
        long epoch = generation;
        DoubaoRealtimeClient socket = wsClient;
        boolean enabled = input != null && ready && !muted && !paused;
        writer.execute(() -> socket.sendText("{\"type\":\"baifan.asr.listen\",\"enabled\":" + enabled + "}",
                () -> current(epoch) && socket == wsClient && (!enabled || (uplink == input && !muted && !paused))));
    }

    // Main thread, before feeding gateway events to the realtime core. A local
    // result does not create a provider item, tool id, or synthetic cloud final.
    private boolean localEvent(String frame) {
        if (!frame.contains("baifan.") && !frame.contains("gateway.ready")
                && !frame.contains("conversation.item.input_audio_transcription.completed")
                && !frame.contains("relay_barge_in") && !heldRelayCancel && !recovery.ownsTurn()) return false;
        try {
            JSONObject event = new JSONObject(frame);
            String kind = event.optString("type");
            String item = event.optString("item_id", "");
            boolean duplicate = !item.isEmpty() && recentFinalIds.contains(item);
            if ("conversation.item.input_audio_transcription.completed".equals(kind)
                    && !duplicate && !item.isEmpty() && item.length() <= 256) {
                if (recentFinalIds.size() == 32) recentFinalIds.removeFirst();
                recentFinalIds.addLast(item);
            }
            if (!duplicate && recovery.ownsTurn() && (waitingForScreenAnswer || waitingForLocalChat)
                    && "conversation.item.input_audio_transcription.completed".equals(kind)
                    && ready && !paused && !muted) {
                String words = event.optString("text", "").trim();
                if (words.isEmpty()) words = event.optString("transcript", "").trim();
                if (recovery.confirmWords(SystemClock.elapsedRealtime(), words, liveUser)) {
                    stage("voice-confirmed-interrupt");
                    releaseRelayCancel();
                    suppressScreenReply = true;
                    clearVisualTurn();
                    recognition.reset();
                }
            }
            if ("response.canceled".equals(kind) && event.optBoolean("relay_barge_in")
                    && phoneScreen != null && holdScreenStart()) {
                heldRelayCancel = true;
                stage("screen-cancel-held");
                return true;
            }
            if (heldRelayCancel) {
                if ("response.output_audio.done".equals(kind) || "response.output_audio.started".equals(kind)
                        || "response.canceled".equals(kind)) heldRelayCancel = false;
                else if (!duplicate && !recovery.ownsTurn() && ScreenInput.newWords(kind, event.optString("delta"),
                        event.optString("text"), event.optString("transcript"))) releaseRelayCancel();
            }
            if ("gateway.ready".equals(kind) && !ready && event.optBoolean("client_session_init")) {
                localCapable = event.optBoolean("baifan_local_asr") && dragonVoice != null && dragonVoice.personal();
            } else if ("baifan.local_transcript".equals(kind)) {
                stage("voice-local-ready");
                if (!acceptLocal(event.optLong("id"), event.optString("text").trim()))
                    stage("voice-local-superseded");
                return true;
            }
            // Do not turn the provider's belated copy into a second subtitle,
            // tool call or response. The next real mic onset releases this gate.
            // Real tool ids must still reach the core for deduplication and
            // a refusal. They cannot authorize another screen or desktop action.
            if ("response.function_call_arguments.done".equals(kind)) return false;
            return recovery.ownsTurn() && (kind.startsWith("conversation.item.input_audio_transcription.")
                    || kind.startsWith("response.") || "conversation.item.created".equals(kind));
        } catch (org.json.JSONException malformed) { return false; }
    }

    private boolean acceptLocal(long id, String text) throws org.json.JSONException {
        if (!localCapable || !personalRouteActive || id <= 0 || text.length() < 2 || text.length() > 128
                || !ConversationTimeline.safe(text) || ScreenFacts.sensitive(text)
                || !ready || paused || muted) return false;
        PhoneScreenService screen = phoneScreen;
        if (screen == null && !matchesTarget()) return false;
        if (screen != null) text = ScreenQuestion.localVideo(text);
        boolean invite = screen == null && ScreenInvitation.requested(text);
        if (draftBlocked || (screen != null && !screenFinal && attempted
                && (reading == null || !requestIntent.accepts(text)))) {
            stage("voice-local-conflict");
            return false;
        }
        if (screen != null) {
            if (!voiceScreenCurrent(screen, screen.contentEpoch()) || screen.awaitingVoiceTool()
                    || !screenRouteAllowed(dragonVoice, true, activeTicket)) {
                stage("voice-local-route-changed");
                return false;
            }
            if (!ScreenQuestion.complete(text)
                    || !(ScreenFacts.supportsReadout(text) || VideoQuestion.complete(text))) {
                stage("voice-local-not-question");
                if (BuildConfig.DEBUG) stage(ScreenQuestion.rejectionStage(text));
                return false;
            }
        } else if (!invite && (!recovery.afterShare() || !CompanionTextClient.supported()
                || PhoneScreenService.active() != null || ScreenQuestion.refused(text))) {
            stage(recovery.afterShare() ? "voice-local-chat-blocked" : "voice-local-not-invitation");
            return false;
        }
        if (!recovery.claim(id, SystemClock.elapsedRealtime())) {
            stage("voice-local-stale");
            return false;
        }
        stage(invite ? "voice-local-invite" : screen != null ? "voice-local-screen" : "voice-local-chat");
        traceFinal(true, recovery.claimedTail(id));
        suppressScreenReply = false;
        String prefix = callId + "-" + generation + "-";
        String recoveredId = !screenFinal && !completedDraft && screenItem.startsWith(prefix)
                ? screenItem.substring(prefix.length()) : "local-" + id;
        subtitle(new JSONObject().put("isUser",true).put("definite",true)
                .put("source","voice").put("screenEligible",screen != null)
                .put("itemId",recoveredId).put("text",text));
        suppressScreenReply = true;
        if (screen != null) {
            if (reading != null) reading.tryReadAloud();
            // A memory-only reply can finish its read synchronously in
            // subtitle(). It already owns this turn's personal speaker.
            else if (direct == null || !direct.localOnly || !direct.attached()) screenUnavailable();
        } else if (!invite) {
            answerAfterSharing(text, id);
        }
        notifyUi();
        return true;
    }

    // No screen input, history, device tools or fabricated realtime tool result.
    // Only the single utterance approved for ordinary post-share conversation.
    private void answerAfterSharing(String question, long owner) {
        if (owner == 0 || recovery.ownerId() != owner || !recovery.afterShare() || paused || muted
                || phoneScreen != null || PhoneScreenService.active() != null) return;
        String token = authProvider.resolveToken(this);
        if (!matchesTarget(token)) { stage("voice-chat-cancelled"); return; }
        DirectSpeech reply = new DirectSpeech();
        direct = reply;
        reply.localOnly = true;
        reply.chat = new ScreenSpeechStream.PostShare(owner);
        waitingForLocalChat = true;
        reply.stream.prepare();
        CompanionTextClient request = newScreenRequest(getApplicationContext());
        phoneRead = request;
        stage("voice-chat-request");
        BooleanSupplier valid = () -> current(reply.epoch) && phoneTurn == reply.turn
                && reply.chat.current(recovery.ownerId(), recovery.afterShare()) && !paused && !muted && phoneScreen == null;
        main.postDelayed(() -> {
            if (phoneRead == request && direct == reply) {
                stage("voice-chat-timeout-" + request.progress());
                phoneRead = null;
                request.cancel();
                cancelDirect();
                if (valid.getAsBoolean()) missedAnswer();
            }
        }, 6500);
        workers.execute(() -> {
            String result = null;
            try {
                result = request.askVoiceText(token, question, valid);
            } catch (java.io.IOException | RuntimeException unavailable) { /* No replay. */ }
            boolean failed = result == null;
            String answer = result == null ? "" : result.trim();
            main.post(() -> {
                if (phoneRead != request || direct != reply) return;
                phoneRead = null;
                if (!valid.getAsBoolean() || !matchesTarget(token) || !reply.allowed()) {
                    stage("voice-chat-cancelled");
                    cancelDirect();
                    return;
                }
                if (!reply.chat.received(answer)) {
                    stage(failed ? "voice-chat-failed-" + request.progress() : "voice-chat-rejected");
                    cancelDirect();
                    missedAnswer();
                    return;
                }
                reply.words = answer;
                if (reply.chat.prepareFailed()) {
                    // The preconnection has already closed. Do not open a second socket.
                    reply.onEnd(ScreenSpeechStream.Result.FAILED);
                    return;
                }
                stage("voice-chat-tts");
                reply.stream.speak(answer, true, false);
            });
        });
    }

    private void missedAnswer() {
        android.widget.Toast.makeText(this, "这句没能回答，请再问一次",
                android.widget.Toast.LENGTH_SHORT).show();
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
            boolean updatedMute = envelope.optBoolean("muted", muted);
            if (updatedMute != muted) stage("voice-pause-invalid");
            muted = updatedMute;
            JSONArray frames = envelope.getJSONArray("tx");
            JSONArray actions = envelope.getJSONArray("actions");
            long replyGeneration = envelope.optLong("playbackGeneration", -1);
            long replyRound = envelope.optLong("roundId", -1);
            if (recovery.ownsTurn()) {
                for (int i=0; i<actions.length(); i++) {
                    JSONObject action = actions.optJSONObject(i);
                    if (action != null) action.put("recoveredTurn", true);
                }
            }
            if (frames.length() == 0) {
                deliver(epoch, actions, replyGeneration, replyRound);
                return;
            }
            JSONObject init = frames.optJSONObject(0);
            if (init == null) init = new JSONObject(frames.optString(0));
            boolean creating = !ready && "session.create".equals(init.optString("type"));
            boolean updating = "session.update".equals(init.optString("type"));
            boolean restoring = !ready && history.length() > 0 && actions.length() > 0
                    && "history_write_pending".equals(actions.getJSONObject(0).optString("type"));
            if ((creating || restoring) && (!matchesTarget() || !hasPermission())) {
                stopSessionAndService("会话或录音授权已失效，请重新连接");
                return;
            }
            if (!ready && history.length() > 0 && !restoring) {
                restoring = creating && init.has("extension");
                if (restoring) stage("history-init");
            } else if (restoring) stage("history-write");
            if (restoring) {
                statusLine = "正在接续当前会话…";
                notifyUi();
            }
            DoubaoRealtimeClient socket = wsClient;
            if ((creating || updating) && dragonVoice != null && dragonVoice.clone3) {
                if (creating) dragonVoice.apply(init);
                if (personalRouteActive) {
                    JSONObject spec = init.getJSONObject("session");
                    // The core supplies the actual final utterance for this tool.
                    // Do not ask the model to regenerate it as a function argument.
                    JSONArray tools = spec.optJSONArray("tools");
                    for (int i=0; tools != null && i<tools.length(); ++i) {
                        JSONObject tool = tools.optJSONObject(i);
                        if (tool == null || !"read_phone_screen".equals(tool.optString("name"))) continue;
                        tool.put("parameters", new JSONObject().put("type","object")
                                .put("properties",new JSONObject()));
                        if (creating) {
                            stage("screen-declared");
                            spec.put("instructions", spec.optString("instructions")
                                    + "\n每次询问手机画面都重新调用 read_phone_screen，之前未授权或曾经读过也一样。"
                                    + "不说过渡语。按本次结果直接说出所问的事实、原文或数字，不重复问题。简短问题只答一句。"
                                    + "用户明确要视频吐槽、标题、配音或画面对比时，只读本轮工具给出的一句，不续写。"
                                    + "本次结果若是一个简短的姿势、颜色或英文标签，原样读出即结束。"
                                    + "画面左右以观看者为准，不添加朝向、动作或原因。");
                        }
                    }
                }
                frames.put(0, init);
            }
            final boolean traceCreate = BuildConfig.DEBUG && creating;
            // A local barge-in must silence playback even if the socket is blocked.
            boolean immediate = actions.length() > 0 && "stop_and_flush_playback".equals(
                    actions.getJSONObject(0).optString("type"));
            if (immediate) deliver(epoch, actions, replyGeneration, replyRound);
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
                if (screenGuard != null && current(epoch)) {
                    stage("screen-sent");
                    main.post(() -> {
                        DirectSpeech speech = direct;
                        if (speech != null && speech.guard == screenGuard && speech.allowed()) {
                            speech.sent = true;
                            speech.drain(true);
                        }
                    });
                }
                // This is a native write barrier. It is not a model-side acknowledgement.
                if (!immediate) main.post(() -> deliver(epoch, actions, replyGeneration, replyRound));
            });
        } catch (Exception invalid) {
            stopSessionAndService("实时语音消息处理失败，请重新连接");
        }
    }

    private void deliver(long epoch, JSONArray actions, long replyGeneration, long replyRound) {
        for (int i = 0; i < actions.length() && current(epoch); i++) {
            JSONObject action = actions.optJSONObject(i);
            if (action != null) handleRustAction(action, replyGeneration, replyRound);
        }
        if (current(epoch) && actions.length() > 0) notifyUi();
    }

    private String listeningStatus() {
        return muted ? "已静音" : "正在听";
    }

    private void handleRustAction(JSONObject action, long replyGeneration, long replyRound) {
        String kind = action.optString("type", "");
        // The provider may still be generating the original response after
        // direct playback was stopped, muted or drained. Only a new utterance
        // or a new transport can admit another response.
        if ("subtitle".equals(kind) && action.optBoolean("isUser")) suppressScreenReply = false;
        // An ordinary reply without a tool request cannot know what is on the screen.
        else if (reading != null && ("audio_pcm24k_b64".equals(kind) || "subtitle".equals(kind)))
            reading.tryReadAloud();
        if (VideoFallback.blockOutput(suppressScreenReply || (direct != null && direct.fallback != null),
                kind, action.optBoolean("isUser"), action.has("reason"))) return;
        DirectSpeech pending = direct;
        if (pending != null && pending.onRealtime(kind,action)) return;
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
                if (outputOnDemand && !action.has("reason") && playbackGeneration == replyGeneration)
                    outputFocus.realtime(playbackStream, generation, replyGeneration, replyRound);
                break;
            case "audio_pcm24k_b64":
                waitingForScreenAnswer = false;
                if (BuildConfig.DEBUG && phoneScreen != null && !tracedStream) {
                    stage("screen-audio");
                    tracedStream = true;
                }
                // Only a playable, authorized packet can retire the waiting
                // personal speaker here. Ordinary shared chat stays unchanged.
                enqueuePlayback(action.optLong("generation", -1), action.optString("delta", ""),
                        pending != null && pending.videoResponse && direct == null);
                break;
            case "playback_done":
                // The done action names the completed round. Its envelope can
                // already name the next round, but still identifies the generation.
                enqueuePlayback(playbackGeneration, null);
                if (draining == playbackStream && outputFocus.completed(playbackStream,
                        replyGeneration, action.optLong("roundId", -1))) {
                    stage("voice-rt-done-queued");
                    long delay = outputFocus.probeDelay(SystemClock.elapsedRealtime());
                    if (delay >= 0) {
                        main.postDelayed(probePlayback, delay);
                        main.postDelayed(probePlayback, delay + VoicePlaybackFocus.PROBE_MS);
                    }
                }
                playbackStream = null;
                break;
            case "subtitle":
                // Only a new, finalized voice turn admitted by the core may
                // enable Mac actions again. Local fallback text bypasses this path.
                if (awaitingRenewedSpeech && ready && captured && !muted && !paused
                        && action.optBoolean("isUser") && action.optBoolean("definite")
                        && "voice".equals(action.optString("source")) && !action.optBoolean("recoveredTurn")
                        && !action.optString("text").trim().isEmpty()) awaitingRenewedSpeech = false;
                if (!paused && action.optBoolean("definite")) traceFinal(action.optBoolean("isUser"));
                if (!paused) subtitle(action);
                break;
            case "phone_screen_ready":
                if (phoneScreen != null) phoneScreen.voiceToolReady();
                break;
            case "phone_screen_call":
                if (action.optBoolean("recoveredTurn") || recovery.ownsTurn())
                    reportScreen(action.optString("call_id"), "本轮已处理，不再读取画面。", null);
                else readPhoneScreen(action);
                break;
            case "mac_tool_call":
                if (awaitingRenewedSpeech) {
                    sendToolResult(generation, action.optString("call_id"), VoiceMacReceipt.Outcome.EXPIRED.forVoice());
                    break;
                }
                if (action.optBoolean("recoveredTurn") || recovery.ownsTurn()) {
                    sendToolResult(generation, action.optString("call_id"), new JSONObject());
                    break;
                }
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
                stage("voice-end-silence");
                stopSessionAndService("连续静音较长，已自动断开");
                break;
            case "session_limit_warning":
                statusLine = "本次通话即将到达时长上限";
                break;
            case "session_limit_reached":
                stage("voice-end-limit");
                stopSessionAndService("已达到单次通话时长上限");
                break;
            case "reconnect_tool_guard":
                statusLine = "先前操作状态未知，请核对，不会自动重发";
                break;
            case "error":
                stage("voice-end-upstream");
                stopSessionAndService(personalRouteActive ? "个人实时语音出错，请检查全双工 3.0 和音色权限"
                        : "实时语音服务返回错误，请重新连接");
                break;
        }
    }

    private void traceFinal(boolean isUser) {
        traceFinal(isUser, lastVoiceAt);
    }

    private void traceFinal(boolean isUser, long last) {
        if (BuildConfig.DEBUG && isUser && phoneScreen != null && last > 0 && last >= connectAt
                && SystemClock.elapsedRealtime() - last <= VoiceRecovery.TIMEOUT_MS + 700) {
            stageAt("speech-end-est", last);
            if (lastVoiceAt == last) lastVoiceAt = 0;
        } else if (BuildConfig.DEBUG && isUser && recovery.afterShare() && phoneScreen == null && last > 0 && last >= connectAt
                && SystemClock.elapsedRealtime() - last <= VoiceRecovery.TIMEOUT_MS + 700) {
            // Ordinary voice activity is also used by the continuous-call timer.
            stageAt("voice-chat-tail", last);
        }
        stage(isUser ? "user-final" : "assistant-final");
    }

    private void subtitle(JSONObject action) {
        limits.interaction(SystemClock.elapsedRealtime());
        boolean user = action.optBoolean("isUser");
        boolean definite = action.optBoolean("definite");
        String text = action.optString("text", "");
        String item = callId + "-" + generation + "-" + action.optString("itemId");
        if (user) {
            if (definite) completedUser = text;
            onScreenSpeech(item, text, definite, "voice".equals(action.optString("source"))
                    && action.optBoolean("screenEligible"));
            liveUser = text;
            liveAi = "";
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

    // One audio owner per visual turn. The original tool remains active so the
    // realtime session can maintain its context and provide a complete fallback.
    // Neither track allocation nor microphone ownership changes for direct speech.
    private DirectSpeech direct;
    private boolean suppressScreenReply;
    // A tiny, grant-local pronunciation dictionary. It contains only
    // fixed synthesized names and labels that reached the end of playback.
    private final VideoPronunciation pronunciations = new VideoPronunciation();
    private final Runnable expirePronunciations = () -> pronunciations.expire(SystemClock.elapsedRealtime());
    private DragonVoice.Profile soundVoice;
    private PhoneScreenService soundScreen;
    private long soundContent, soundGeneration;

    private void clearPronunciations() {
        main.removeCallbacks(expirePronunciations);
        pronunciations.clear();
        soundVoice = null;
        soundScreen = null;
        if (direct != null) direct.eraseSynthesis();
    }
    private WarmSpeech spare;
    private long nextWarmAt;

    // Only the original, paired, visible call may prepare an empty socket.
    // It can never send text or receive an answer until an actual readout
    // adopts it. Keep one slot for the call and one for the speech stream.
    private final class WarmSpeech implements ScreenSpeechStream.Listener {
        final long epoch = generation;
        final DragonVoice.Profile profile = dragonVoice;
        final PhoneScreenService screen = phoneScreen;
        final long content = screen.contentEpoch();
        final BooleanSupplier samePhrase;
        final long expires;
        long confirmedTurn = -1;
        final ScreenSpeechStream stream = new ScreenSpeechStream(VoiceSessionService.this, main, this,
                profile == null ? null : profile.fishSpeaker);
        final Runnable expiry = () -> { if (spare == this) dropWarmSpeech(); };

        WarmSpeech(BooleanSupplier samePhrase, long now) {
            this.samePhrase = samePhrase;
            expires = now + VideoLead.LIFETIME;
        }
        boolean currentOwner() {
            return current(epoch) && !paused && !muted && ready && personalRouteActive
                    && profile == dragonVoice && screen == phoneScreen && screen.contentEpoch() == content
                    && screen.contentVisible() && SystemClock.elapsedRealtime() < expires;
        }
        public boolean allowed() { return false; }
        public void onReady() { if (spare == this) stage("screen-warm-ready"); }
        public void onAudio(String ignored) { }
        public void onEnd(ScreenSpeechStream.Result ignored) { if (spare == this) dropWarmSpeech(); }
    }

    private void prepareWarmSpeech(BooleanSupplier samePhrase) {
        long now = SystemClock.elapsedRealtime();
        if (spare != null || now < nextWarmAt || !personalRouteActive || phoneScreen == null
                || reading != null || (direct != null && !direct.finished) || draftBlocked
                || phoneScreen.awaitingVoiceTool() || !samePhrase.getAsBoolean() || !matchesTarget()
                || !phoneScreen.allowed() || !samePhrase.getAsBoolean()) return;
        nextWarmAt = now + 5000L;
        spare = new WarmSpeech(samePhrase, now);
        main.postDelayed(spare.expiry, VideoLead.LIFETIME);
        stage("screen-warm-start");
        spare.stream.prepare();
    }

    private void dropWarmSpeech() {
        WarmSpeech old = spare;
        spare = null;
        if (old == null) return;
        main.removeCallbacks(old.expiry);
        old.stream.close();
    }

    private ScreenSpeechStream speaker(DirectSpeech owner) {
        WarmSpeech old = spare;
        if (old != null) {
            spare = null;
            main.removeCallbacks(old.expiry);
            if (old.confirmedTurn == owner.turn && old.currentOwner() && old.stream.claim(old, owner)) {
                stage("screen-warm-used");
                return old.stream;
            }
            old.stream.close();
        }
        return new ScreenSpeechStream(this, main, owner, dragonVoice == null ? null : dragonVoice.fishSpeaker);
    }

    // The projection service and all call transitions run on the main thread.
    static void screenInvalidated(PhoneScreenService screen) {
        VoiceSessionService svc = instance;
        if (svc != null && svc.phoneScreen == screen) {
            svc.dropPreview();
            svc.clearVideoContext();
            svc.clearPronunciations();
            svc.dropWarmSpeech();
            if (svc.direct == null) return;
            if (svc.direct.guard != null) svc.suppressScreenReply = true;
            svc.cancelDirect();
        }
    }

    private void cancelDirect() {
        DirectSpeech old = direct;
        waitingForLocalChat = false;
        direct = null;
        if (old == null) return;
        main.removeCallbacks(old.expireHandoff);
        old.stream.close();
        old.eraseSynthesis();
        old.chunks.clear();
        if (old.chosen && (old.track == playbackStream || old.track == draining))
            discardPersonalAudio();
    }

    // The generic waiting timer can expire before a slow vision request
    // starts its first audio. Ignore only an empty onset, never new words.
    private boolean holdScreenStart() {
        boolean pendingSpeech = direct != null && direct.screen != null && direct.guard != null
                && !direct.chosen && !direct.finished && direct.attached();
        return ScreenInput.keepAnswer(screenFinal, waitingForScreenAnswer || reading != null || pendingSpeech,
                speakingOrDraining());
    }

    private final class DirectSpeech implements ScreenSpeechStream.Listener {
        final long epoch = generation, turn = phoneTurn;
        final boolean recovered = recovery.ownsTurn();
        final PhoneScreenService screen = phoneScreen;
        final long content = screen == null ? 0 : screen.contentEpoch();
        final ScreenSpeechStream stream = speaker(this);
        final java.util.ArrayDeque<String> chunks = new java.util.ArrayDeque<>();
        BooleanSupplier guard;
        RealtimePCMStream track;
        String words = "", captionId = "";
        boolean sent, chosen, ended, finished, localOnly;
        int soundKey = -1, size;
        byte[] synthesis;
        boolean completeSpeech, videoReadout, videoResponse;
        ScreenSpeechStream.PostShare chat; // Only assigned by answerAfterSharing.
        VideoFallback fallback;
        final ScreenInput.PendingAudio<JSONObject> pendingAudio = new ScreenInput.PendingAudio<>();
        final Runnable expireHandoff = () -> {
            if (pendingAudio.realtimeOnly()) rejectHandoff();
        };

        void rejectHandoff() {
            if (direct != this) return;
            // Retiring only the first packet would let the next one bypass
            // this turn's grant. A new user subtitle resets suppression.
            if (videoResponse && guard != null) suppressScreenReply = true;
            cancelDirect();
        }

        void eraseSynthesis() {
            if (synthesis != null) java.util.Arrays.fill(synthesis, (byte)0);
            synthesis = null;
            soundKey = -1;
            size = 0;
        }
        String pronunciationStage() {
            if (VideoPronunciation.color(words) >= 0) return "screen-color-voice";
            if (VideoPronunciation.pose(words) >= 0) return "screen-pose-voice";
            return "screen-label-voice";
        }
        // Only called after an independently sampled and validated result.
        // Never match by question, past frame or recognition draft.
        void speakVerified(int key, boolean verifiedVideo) {
            videoReadout = verifiedVideo;
            // publish() checked the target, grant, epoch and attached speaker
            // synchronously. Do not repeat the credential reads on this stack.
            if (key >= 0 && guard != null && attached()) {
                if (soundVoice != dragonVoice || soundScreen != screen || soundContent != content
                        || soundGeneration != epoch) {
                    clearPronunciations();
                    soundVoice = dragonVoice;
                    soundScreen = screen;
                    soundContent = content;
                    soundGeneration = epoch;
                }
                byte[] known = pronunciations.copy(key, SystemClock.elapsedRealtime());
                if (known != null) {
                    try {
                        stream.close();
                        stage(pronunciationStage());
                        chunks.add(Base64.encodeToString(known, Base64.NO_WRAP));
                        ended = true;
                        drain(true);
                    } finally { java.util.Arrays.fill(known, (byte)0); }
                    return;
                }
                soundKey = key;
                synthesis = new byte[VideoPronunciation.limit(key)];
            }
            stream.speak(words, VideoFallback.soleSpeaker(localOnly, fallback), verifiedVideo);
        }
        void savePronunciation(long frames) {
            if (synthesis == null) return;
            if (finished && chosen && completeSpeech && size > 0 && frames * 2 == size
                    && soundVoice == dragonVoice && soundScreen == screen && soundContent == content
                    && soundGeneration == epoch && guard != null && allowed()) {
                pronunciations.put(soundKey, java.util.Arrays.copyOf(synthesis, size), SystemClock.elapsedRealtime());
                main.postDelayed(expirePronunciations, VideoPronunciation.TTL_MS);
                stage(pronunciationStage() + "-ready");
            } else if (BuildConfig.DEBUG) stage("screen-voice-not-saved");
            eraseSynthesis();
        }

        boolean attached() {
            return this == direct && current(epoch) && turn == phoneTurn && personalRouteActive
                    && (!recovered || recovery.ownsTurn())
                    && (chat == null || chat.current(recovery.ownerId(), recovery.afterShare()))
                    && screen == phoneScreen && ready && !paused && !muted && audio.player() != null;
        }
        public boolean allowed() {
            return attached() && (screen != null ? voiceScreenCurrent(screen, content)
                    : localOnly && recovery.ownsTurn() && PhoneScreenService.active() == null && matchesTarget());
        }
        public void onReady() {
            if (direct == this) stage(screen == null ? "voice-tts-ready" : "screen-tts-ready");
        }
        public void onFirstPacket(long receivedAt) {
            if (direct == this) stageAt(screen == null ? "voice-tts-packet" : "screen-tts-packet", receivedAt);
        }
        public void onAudio(String delta) {
            if (!chosen && chunks.isEmpty()) stage(screen == null ? "voice-tts-first" : "screen-tts-first");
            if (synthesis != null) {
                byte[] pcm = Base64.decode(delta, Base64.DEFAULT);
                if (pcm.length > synthesis.length - size) {
                    if (BuildConfig.DEBUG) stage("screen-voice-too-long");
                    eraseSynthesis();
                }
                else {
                    System.arraycopy(pcm, 0, synthesis, size, pcm.length);
                    size += pcm.length;
                }
                java.util.Arrays.fill(pcm, (byte)0);
            }
            chunks.addLast(delta);
            // ScreenSpeechStream.dispatch just checked allowed() in this same main-thread callback.
            drain(true);
        }
        public void onEnd(ScreenSpeechStream.Result result) {
            if (direct != this) return;
            boolean success = result == ScreenSpeechStream.Result.COMPLETE;
            completeSpeech = success;
            if (!success) eraseSynthesis();
            if (!success && !chosen) {
                boolean soleRoute = VideoFallback.soleSpeaker(localOnly, fallback);
                boolean eligible = (soleRoute || guard != null) && allowed();
                if (chat != null && eligible && waitingForLocalChat && chat.waitForText()) {
                    stage("voice-chat-prepare-failed");
                    return;
                }
                stage(screen == null ? "voice-tts-failed" : "screen-tts-failed");
                if (!soleRoute && !eligible) {
                    rejectHandoff();
                    return;
                }
                if (pendingAudio.awaitRealtime(videoResponse, !soleRoute, eligible)) {
                    // The synthesis socket is closed. Keep this turn's normal
                    // playback guard until the first real packet, not its PCM
                    // or words. Do not lengthen the microphone waiting gate.
                    finished = true;
                    chunks.clear();
                    words = captionId = "";
                    stage("screen-wait-realtime");
                    main.postDelayed(expireHandoff, 8000L);
                    if (sent) releaseCaption();
                    else pendingAudio.take();
                    return;
                }
                if (!soleRoute) releaseCaption();
                if (soleRoute && eligible) {
                    boolean caption = screen != null && videoReadout && screenFinal && guard != null && guard.getAsBoolean()
                            && (fallback != null ? fallback.allowCaption(completedUser, words)
                                    : ScreenSpeechStream.allowVideoCaption(completedUser, words));
                    if (chat != null && screen == null && localOnly && recovered
                            && chat.takeCaption(eligible, chosen, waitingForLocalChat)) {
                        waitingForLocalChat = false;
                        stage("voice-chat-caption-only");
                        caption = true;
                        publishWords();
                        if (allowed()) notifyUi();
                    } else if (caption) {
                        waitingForScreenAnswer = false;
                        stage("screen-caption-only");
                        publishWords();
                    }
                    // Publishing a caption can synchronously change the owner.
                    if (caption && !allowed()) {
                        if (direct == this) cancelDirect();
                        return;
                    }
                    if (result.explainRefusal(eligible, chosen, soleRoute)) {
                        if (screen == null || (screenFinal && guard != null && guard.getAsBoolean())) {
                            if (screen != null) waitingForScreenAnswer = false;
                            stage(screen == null ? "voice-tts-refused" : "screen-tts-refused");
                            android.widget.Toast.makeText(VoiceSessionService.this,
                                    (caption ? "已发送文字回复。" : "") + "语音合成被拒绝，请检查个人音色权限和可用额度",
                                    android.widget.Toast.LENGTH_LONG).show();
                        }
                    } else if (caption) {
                        android.widget.Toast.makeText(VoiceSessionService.this,
                                "语音未能播出，文字回复已发到本次对话",
                                android.widget.Toast.LENGTH_SHORT).show();
                    } else if (screen == null) missedAnswer();
                    else screenUnavailable();
                }
                if (direct == this) cancelDirect();
                return;
            }
            ended = true;
            if (!success) stage("screen-direct-interrupted");
            drain();
        }
        void drain() { drain(false); }
        private void publishWords() {
            try {
                stage("assistant-final");
                subtitle(new JSONObject().put("isUser",false).put("definite",true)
                        .put("itemId",captionId.isEmpty() ? (screen == null ? "chat-" : "screen-")+turn : captionId).put("text",words));
            } catch (org.json.JSONException impossible) { throw new AssertionError(impossible); }
        }
        void drain(boolean verifiedNow) {
            if ((!localOnly && !sent) || finished || (chunks.isEmpty() && !chosen)) return;
            if (!(verifiedNow ? attached() : allowed())) { cancelDirect(); return; }
            boolean first = !chosen;
            if (first) {
                pendingAudio.take();
                chosen = true;
                suppressScreenReply = true;
                stage(screen == null ? "voice-direct-play" : "screen-direct-play");
                discardPersonalAudio();
                track = new RealtimePCMStream(RealtimePCMStream.Format.INT16);
                playbackStream = draining = track;
                waitingForLocalChat = waitingForScreenAnswer = false;
                stage(screen == null ? "voice-chat-audio" : "screen-audio");
                tracedStream = true;
            }
            if (playbackStream != track) return;
            while (!chunks.isEmpty()) enqueuePlayback(playbackGeneration,chunks.removeFirst());
            if (first) {
                publishWords();
                if (screen == null || !videoReadout) notifyUi();
                else {
                    // Keep projection sampling and its permission checks synchronous.
                    // Let queued PCM reach the player before the speaking redraw.
                    updateSampling();
                    main.postDelayed(() -> {
                        if (direct == this && current(epoch) && draining == track
                                && phoneScreen == screen && phoneTurn == turn && !muted && !paused) {
                            publishVoiceState();
                        }
                    }, 100L);
                }
            }
            if (ended && this == direct && playbackStream == track) {
                finished = true;
                enqueuePlayback(playbackGeneration,null);
                playbackStream = null;
            }
        }
        // The core still consumes the original response IDs. Cancel, mute, a
        // new ASR turn and local barge-in remain authoritative for both paths.
        boolean onRealtime(String kind, JSONObject action) {
            if (chosen || guard == null || localOnly) return false;
            if (pendingAudio.waitingForWrite(sent) && ("audio_pcm24k_b64".equals(kind)
                    || ("subtitle".equals(kind) && !action.optBoolean("isUser")))) return true;
            if ("subtitle".equals(kind) && !action.optBoolean("isUser")) {
                if (pendingAudio.realtimeOnly()) {
                    if (allowed()) return false;
                    rejectHandoff();
                    return true;
                }
                captionId = action.optString("itemId");
                pendingAudio.hold(action);
                return true;
            }
            if ("playback_done".equals(kind)) {
                stage("screen-empty-audio");
                boolean retire = sent && pendingAudio.realtimeOnly();
                if (sent) pendingAudio.realtimeDone();
                if (retire) cancelDirect();
                return false;
            }
            if (!"audio_pcm24k_b64".equals(kind)) return false;
            boolean active = playbackStream != null && audio.sessionReady
                    && action.optLong("generation", -1) == playbackGeneration;
            if (!pendingAudio.playable(action.optString("delta"), active)) return true;
            if (!allowed()) { rejectHandoff(); return true; }
            cancelDirect();
            releaseCaption();
            return false;
        }
        void releaseCaption() {
            JSONObject caption = pendingAudio.take();
            if (caption == null || paused || muted) return;
            if (caption.optBoolean("definite")) traceFinal(false);
            subtitle(caption);
        }
    }

    private void screenUnavailable() {
        waitingForScreenAnswer = false;
        android.widget.Toast.makeText(this, "本次没看清，请在共享的应用里重新问一次",
                android.widget.Toast.LENGTH_SHORT).show();
    }

    private final VideoContext videoContext = new VideoContext();
    private final Runnable expireVideoContext = videoContext::clear;

    private void clearVideoContext() {
        main.removeCallbacks(expireVideoContext);
        videoContext.clear();
    }

    // A projection-specific opt-in is required to send a neutral frame before
    // knowing the question. A silent voice socket never has this permission.
    private Preview preview;
    private long nextPreviewAt;

    private final class Preview {
        final PhoneScreenService screen = phoneScreen;
        final long epoch = generation, content = screen.contentEpoch();
        final VideoLead lead = new VideoLead(screen, epoch, content, endpointVersion, SystemClock.elapsedRealtime());
        final CompanionTextClient request = newScreenRequest(getApplicationContext(),true);
        final PhoneScreenService.Proof proof = PhoneScreenService.Proof.forPreview();
        final Runnable timeout = () -> { if (preview == this) dropPreview(); };
        final BooleanSupplier sameUtterance;
        Preview(BooleanSupplier sameUtterance) { this.sameUtterance = sameUtterance; }
        java.util.function.Consumer<String> consumer;
        String observation;

        void start(String token) {
            proof.bindVideo(videoContext,screen,epoch,content);
            main.postDelayed(timeout, VideoLead.LIFETIME);
            stage("video-lead-start");
            screen.askVoice(request,token,VideoCommentary.prompt(VideoCommentary.PREVIEW),
                    VideoCommentary.PREVIEW,proof,answer -> {
                if (preview != this && consumer == null) return;
                // Never retain arbitrary model prose. Only normalized slots
                // from the same neutral, no-history visual task can be joined.
                String fact = ConversationTimeline.safe(answer) && !ScreenFacts.sensitive(answer)
                        ? VideoCommentary.fact(VideoCommentary.PREVIEW,answer) : "";
                stage(fact.isEmpty() ? "video-lead-miss" : "video-lead-ready");
                if (consumer != null) {
                    consumer.accept(fact.isEmpty() ? "看不清" : fact);
                } else if (sameUtterance.getAsBoolean()
                        && lead.matches(phoneScreen,generation,screen.contentEpoch(),endpointVersion,
                        SystemClock.elapsedRealtime()) && screen.leadingVideo()) {
                    observation = fact.isEmpty() ? "看不清" : fact;
                } else dropPreview();
            });
        }
    }

    private void dropPreview() {
        Preview old = preview;
        preview = null;
        if (old == null) return;
        main.removeCallbacks(old.timeout);
        old.observation = null;
        old.proof.clear();
        old.screen.cancel(old.request);
        stage("video-lead-dropped");
    }

    private void preparePhrase(long epoch, VoiceUplink stream, PhoneScreenService screen,
                               long content, long revision, long onset, BooleanSupplier sameUtterance) {
        BooleanSupplier same = () -> current(epoch) && stream == uplink && !stream.closed()
                && ready && personalRouteActive && !paused && !muted && screen == phoneScreen
                && sameUtterance.getAsBoolean() && screen.contentVisible()
                && screen.contentEpoch() == content && revision == endpointVersion
                && !waitingForScreenAnswer && !waitingForLocalChat && !speakingOrDraining();
        long now = SystemClock.elapsedRealtime();
        if (!same.getAsBoolean() || now-onset > 400 || reading != null || phoneRead != null
                || screen.awaitingVoiceTool() || draftBlocked || (direct != null && !direct.finished)) return;
        if (preview != null) dropPreview();
        if (spare != null && (!spare.currentOwner() || !spare.samePhrase.getAsBoolean())) dropWarmSpeech();
        prepareWarmSpeech(same);
        if (!screen.leadingVideo() || now < nextPreviewAt || !same.getAsBoolean()
                || !screenRouteAllowed(dragonVoice,true,activeTicket)) return;
        String token = authProvider.resolveToken(this);
        if (!voiceScreenCurrent(screen,content,token) || !screen.allowed()) return;
        nextPreviewAt = now + 8000L;
        preview = new Preview(sameUtterance);
        preview.start(token);
    }

    private Preview takePreview(boolean compatible, PhoneScreenService screen, long epoch, long content) {
        Preview p = preview;
        if (p == null) return null;
        if (!compatible || !p.sameUtterance.getAsBoolean() || !screen.leadingVideo() || !p.proof.freshReuse()
                || !p.lead.take(screen,epoch,content,endpointVersion,SystemClock.elapsedRealtime())) {
            dropPreview();
            return null;
        }
        preview = null;
        main.removeCallbacks(p.timeout);
        stage("video-lead-used");
        return p;
    }

    // One observation per turn. Only an actual tool call gets a socket result.
    // A verified readout can use the personal speaker without a tool ID.
    private final class ScreenRead {
        final long epoch = generation, turn = phoneTurn;
        final PhoneScreenService screen = phoneScreen;
        final long content = screen.contentEpoch();
        PhoneScreenService.Proof proof;
        String id, result;
        boolean checking, localOnly;
        // Only an eligible final can use a moving frame. An opted-in
        // observation is claimed by its own phrase and neutral task only.
        private boolean videoFrame, commentary, recall;
        private int nextStyles;
        private VideoFallback fallback;
        private long videoStarted;
        private String videoRequest = "";
        String literal = "";
        ScreenRead(String callId) {
            id = callId;
            proof = personalRouteActive ? new PhoneScreenService.Proof() : null;
        }
        private boolean sameTurn() {
            return reading == this && current(epoch) && !paused && !muted && ready
                    && phoneTurn == turn && screen == phoneScreen && screen.contentVisible()
                    && content == screen.contentEpoch() && (proof == null || proof.freshReuse());
        }
        boolean valid() {
            return sameTurn() && voiceScreenCurrent(screen, content);
        }
        void start(String token, String question) {
            videoFrame = screenFinal && VideoQuestion.complete(question)
                    && question.trim().equals(completedUser.trim());
            // Recalling a previous shot never acquires a new frame, even
            // when the observation is absent or has expired.
            if (VideoCommentary.recallOnly(question)) {
                dropPreview();
                // The subtitle path just checked voiceScreenCurrent on this
                // thread. A tool entry must also check its exact voice target.
                if (!videoFrame || !(id == null ? sameTurn() : valid()) || ScreenQuestion.refused(question)) {
                    retire();
                    if (id != null) reportScreen(id, "这次无法确认之前的画面。", null);
                    return;
                }
                videoRequest = question.trim();
                recall = commentary = true;
                if (proof != null) {
                    direct = new DirectSpeech();
                    direct.stream.prepare();
                }
                String answer = videoContext.recall(screen, epoch, content,
                        SystemClock.elapsedRealtime(), videoRequest);
                if (answer.isEmpty()) fallback = VideoFallback.RECALL_MISS;
                stage(fallback != null ? fallback.stage : "screen-recall-hit");
                literal = result = fallback != null ? fallback.words : answer;
                // The subtitle path publishes synchronously just below in
                // onScreenSpeech, after arming the acoustic interrupt guard.
                // A real tool call has already armed it in readPhoneScreen.
                if (id != null) join();
                return;
            }
            if (proof != null && !videoFrame && id != null && screenFinal
                    && question.equals(completedUser.trim()) && !ScreenQuestion.refused(question)
                    && !VideoButton.screenRegion(question).isEmpty()) proof.checkButton = true;
            Preview early = takePreview(videoFrame && proof != null && VideoCommentary.canUsePreview(question),
                    screen,epoch,content);
            if (early != null) proof = early.proof;
            CompanionTextClient request = early == null ? newScreenRequest(getApplicationContext(),videoFrame) : early.request;
            phoneRead = request;
            long sentBefore = screenTxFrames;
            String prompt = "只报问题所需的可见事实，省略开场、解释和问题。保留必要位置、标点、单位和完整数字。"
                    + "不超过300字，不执行操作或调用工具。";
            if (videoFrame) {
                videoStarted = early == null ? SystemClock.elapsedRealtime() : early.lead.started;
                videoRequest = question.trim();
                commentary = VideoCommentary.accepts(question);
                if (proof != null && VideoCommentary.canUsePreview(question))
                    proof.bindVideo(videoContext, screen, epoch, content);
                stage("screen-video-request");
                prompt = VideoQuestion.prompt(question);
            } else if (proof != null && id == null && !screenFinal) {
                prompt += "用户仍在说话。简明列出所问对象外观、位置和相关文字或数字，便于回答后半句。";
            }
            if (proof != null && (id == null || videoFrame) && personalRouteActive) {
                if (!videoFrame) prompt += "若画面只有单个几何图形和数字，依次只报颜色、形状、阿拉伯数字，用逗号分隔。";
                DirectSpeech candidate = new DirectSpeech();
                direct = candidate;
                // The silent socket now covers both the claim and the read
                // window. No need to delay a handshake for a larger image.
                candidate.stream.prepare();
            }
            java.util.function.Consumer<String> receive = answer -> {
                if (reading != this || phoneRead != request || phoneTurn != turn) return;
                phoneRead = null;
                if (BuildConfig.DEBUG) android.util.Log.d("PetScreen", "frames=" + (screenTxFrames - sentBefore)
                        + " " + request.timingSummary());
                if (BuildConfig.DEBUG && request.videoFrame() && !request.timingSummary().isEmpty())
                    android.util.Log.d("PetScreen", request.videoTimings());
                stage("screen-read-done");
                result = (videoFrame || valid()) && ConversationTimeline.safe(answer) && !ScreenFacts.sensitive(answer) ? answer : "";
                // The ordinary voice route publishes the observation without
                // a personal readout. Decode the same evidence exactly once.
                if (proof == null && videoFrame && !commentary && !result.isEmpty()
                        && (VideoQuestion.lineFigure(question) || VideoQuestion.sceneSide(question) != 0
                        || VideoQuestion.wholeScene(question))) {
                    result = VideoQuestion.answer(question, result);
                    if (result.isEmpty()) result = "这帧没看清，请暂停一下再问。";
                }
                join();
            };
            if (early == null) screen.askVoice(request, token, prompt, question, proof, receive);
            else if (early.observation != null) receive.accept(early.observation);
            else early.consumer = receive;
        }
        void tryReadAloud() {
            if (localOnly || id != null || !personalRouteActive || proof == null || !valid()
                    || !requestIntent.canReadAloud(completedUser, screenFinal)
                    || !(videoFrame || ScreenFacts.supportsReadout(completedUser))) return;
            localOnly = true;
            suppressScreenReply = true;
            stage("screen-no-tool");
            join();
        }
        void join() {
            if (reading != this || result == null || checking) return;
            boolean directQuestion = requestIntent.canReadAloud(completedUser, screenFinal);
            if (commentary && (!screenFinal || !videoRequest.equals(completedUser.trim())
                    // Recall never crosses an async boundary before publish(),
                    // which checks the live login, host and grant again.
                    || (id == null && !directQuestion) || !(recall ? sameTurn() : valid()))) {
                cancelObservation();
                return;
            }
            if (commentary && !recall) {
                String previous = videoContext.previous(screen,epoch,content,SystemClock.elapsedRealtime());
                nextStyles = videoContext.nextStyles(videoRequest,result);
                literal = VideoCommentary.reply(videoRequest,result,previous,nextStyles);
                if (literal.isEmpty()) {
                    fallback = VideoFallback.commentary(videoRequest, result, previous);
                    stage(fallback.stage);
                    literal = fallback.words;
                    if (fallback.discardFrame) result = literal;
                } else {
                    stage(VideoCommentary.needsPrior(videoRequest) ? "screen-video-compare" : "screen-video-quip");
                }
            } else if (videoFrame && !recall) {
                literal = proof != null && screenFinal && (id != null || directQuestion)
                        && VideoQuestion.complete(completedUser) ? VideoQuestion.answer(completedUser, result) : "";
            } else if (!recall) {
                if (proof != null && proof.foundButton && id != null && screenFinal
                        && VideoPronunciation.color(result + "。") >= 0) {
                    literal = result + "。";
                    stage("screen-static-button");
                } else {
                    literal = proof != null && directQuestion && ScreenFacts.supportsReadout(completedUser)
                            ? ScreenFacts.describe(completedUser, result) : "";
                }
            }
            // Start the on-device equality check in parallel with tool dispatch.
            // A draft or a nonliteral answer must still wait for the real tool.
            if (id == null && !localOnly && literal.isEmpty()) return;
            // For a video the final publication below is synchronous. Do the full
            // owner/epoch/visibility check there, never cache it between callbacks.
            if (videoFrame && proof != null && literal.isEmpty()
                    && VideoFallback.rejectNonliteral(completedUser, localOnly, id != null, result.isEmpty())) {
                // Ambiguous motion is not a command for another model to fill
                // in. Keep the speaker and return no unverified prose to the call.
                if (BuildConfig.DEBUG && VideoQuestion.sceneSide(completedUser) != 0)
                    stage("screen-region-" + VideoQuestion.regionRejection(result));
                if (!result.isEmpty() && VideoQuestion.motion(completedUser)) {
                    stage("screen-motion-unconfirmed");
                    if (BuildConfig.DEBUG) stage("screen-motion-" + VideoQuestion.motionRejection(result));
                }
                fallback = VideoFallback.UNCLEAR;
                stage(fallback.stage);
                literal = result = fallback.words;
            }
            if (result.isEmpty() || (!videoFrame && !valid())) {
                boolean notify = localOnly && valid();
                cancelDirect();
                retire();
                stage("screen-unavailable");
                if (notify) screenUnavailable();
                if (id != null && current(epoch) && !paused && !muted && ready && matchesTarget())
                    reportScreen(id, "本次未能读取手机画面。请在共享的应用中使用悬浮窗提问。", null);
                return;
            }
            if (proof == null) { publish(true); return; }
            if (literal.isEmpty()) {
                stage("screen-no-literal");
                cancelDirect();
                // Let the real tool interpret nonliteral observations. If it
                // produces no speech, never read arbitrary screen text aloud.
                if (id != null && screenFinal && proof != null) direct = new DirectSpeech();
            } else if (direct == null) {
                // The speculative socket may already have timed out. A
                // fresh handshake can overlap the local frame verification.
                direct = new DirectSpeech();
                direct.stream.prepare();
            }
            if (videoFrame) {
                // A playing video changes between JPEGs. Only the current
                // foreground grant, content epoch, voice turn and target may
                // consume this single frame. Never fetch a replacement image.
                if (!recall) stage("screen-video-frame");
                finishCheck(screenFinal);
                return;
            }
            // Static lookups still need the local byte-for-byte frame proof.
            checking = true;
            stage("screen-proof-start");
            CompanionTextClient check = new CompanionTextClient();
            phoneRead = check;
            screen.confirm(check, proof, same -> {
                if (reading != this || phoneRead != check) return;
                stage("screen-proof-end");
                phoneRead = null;
                checking = false;
                finishCheck(same);
            });
        }
        void finishCheck(boolean same) {
            if (direct != null) direct.words = literal;
            if (id == null && !localOnly) {
                localOnly = true;
                suppressScreenReply = true;
                stage("screen-no-tool");
            }
            publish(same);
        }
        void publish(boolean same) {
            boolean ok = valid() && same;
            boolean staticButton = proof != null && proof.checkButton;
            String answer = videoFrame && !literal.isEmpty() ? literal : result;
            // Claim output before the real tool result can elicit a stale
            // caption or PCM. Keep its guarded write and sent barrier intact.
            if (proof != null && fallback != null && current(epoch) && phoneTurn == turn && screen == phoneScreen)
                suppressScreenReply = true;
            if (ok && !recall && videoFrame && screenFinal && videoRequest.equals(completedUser.trim())) {
                if (!commentary && fallback == null && VideoQuestion.wholeScene(videoRequest)) {
                    videoContext.previous(screen,epoch,content,SystemClock.elapsedRealtime());
                    nextStyles = videoContext.nextStyles(videoRequest,result);
                }
                // Compare only the two most recent authorized observations. Never
                // retain an old fact across an unreadable frame or cache a joke.
                if (fallback != null && fallback.discardFrame) {
                    clearVideoContext();
                } else if (proof != null && proof.reusedFrame()) {
                    stage("screen-video-identical");
                } else {
                    clearVideoContext();
                    videoContext.remember(screen,epoch,content,SystemClock.elapsedRealtime(),videoRequest,result);
                    if (proof != null) proof.rememberFrame();
                    videoContext.limitTo(videoStarted);
                    main.postDelayed(expireVideoContext, videoContext.remaining(SystemClock.elapsedRealtime()));
                }
                if (fallback == null) videoContext.publishedCurrent(nextStyles);
            }
            retire();
            if (!ok) {
                cancelDirect();
                stage("screen-changed");
                if (localOnly && current(epoch) && screen == phoneScreen && !paused && !muted)
                    screenUnavailable();
                if (id != null && current(epoch) && !paused && !muted && ready && matchesTarget())
                    reportScreen(id, staticButton
                            ? "画面已变化，未确认按钮颜色。若在看视频，请用户明确问视频里的按钮。"
                            : "画面已变化或不可见，请用户在新页面重新提问。", null);
                return;
            }
            if (recall && fallback == null) videoContext.publishedRecall(videoRequest);
            stage(recall ? "screen-recall-answer" : "screen-vision");
            BooleanSupplier guard = () -> current(epoch) && !paused && !muted && phoneTurn == turn
                    && screen.canReport(content);
            // valid() above checked this turn's target and projection. Verify the
            // exact prepared speaker belongs to them before reusing that check.
            boolean waitForToolAudio = proof != null && screenFinal && id != null && literal.isEmpty();
            if (direct != null && (waitForToolAudio || !direct.words.isEmpty()) && direct.attached()
                    && direct.screen == screen && direct.content == content && direct.turn == turn) {
                direct.guard = guard;
                direct.videoResponse = videoFrame;
                direct.fallback = fallback;
                direct.localOnly = localOnly;
                if (localOnly) stage("screen-verified-readout");
                if (waitForToolAudio) {
                    DirectSpeech backup = direct;
                    backup.stream.prepare();
                    main.postDelayed(() -> {
                        if (direct != backup || backup.chosen || backup.finished || !backup.sent || !backup.allowed()) return;
                        stage(videoFrame ? "screen-video-no-audio" : "screen-page-no-audio");
                        backup.words = videoFrame ? "这帧没能确认，请暂停一下再问。" : "没能确认当前画面，请再问一次。";
                        backup.stream.speak(backup.words, false, false);
                    }, 2600L);
                } else {
                    stage("screen-direct-start");
                    int key = -1;
                    if (videoFrame && !commentary && fallback == null) {
                        if (VideoButton.eligible(completedUser)) key = VideoPronunciation.color(literal);
                        else if (VideoButton.labelEligible(completedUser)) key = VideoPronunciation.label(literal);
                        else if (VideoQuestion.lineFigure(completedUser)) key = VideoPronunciation.pose(literal);
                    }
                    direct.speakVerified(key, videoFrame && !literal.isEmpty());
                }
            } else {
                stage(direct == null ? "screen-no-stream" : "screen-readout-stale");
                cancelDirect();
                if (localOnly || (proof != null && fallback != null)) screenUnavailable();
            }
            if (id != null) reportScreen(id, answer, guard);
        }
        void retire() {
            if (reading == this) {
                reading = null;
                fastEndpoint = false;
            }
            if (proof != null) proof.clear();
            result = null;
        }
    }

    private ScreenRead reading;
    private String screenItem = "";
    private boolean screenFinal, attempted, draftBlocked, completedDraft;
    private ScreenQuestion requestIntent = new ScreenQuestion();
    private volatile boolean waitingForScreenAnswer;
    private volatile long signalAt, endpointVersion;
    private final VoiceBoundary.Recognition recognition = new VoiceBoundary.Recognition();
    private volatile boolean fastEndpoint;

    private void cancelPhoneRead() {
        ++endpointVersion;
        dropPreview();
        clearVideoContext();
        clearPronunciations();
        dropWarmSpeech();
        heldRelayCancel = false;
        clearVisualTurn();
    }

    private void clearVisualTurn() {
        ++phoneTurn;
        fastEndpoint = screenFinal = attempted = draftBlocked = completedDraft = waitingForScreenAnswer = false;
        screenItem = "";
        requestIntent = new ScreenQuestion();
        cancelObservation();
    }

    private void cancelObservation() {
        if (phoneRead != null && direct != null && direct.screen == null && direct.localOnly)
            stage("voice-chat-cancelled");
        cancelDirect();
        if (reading != null) reading.retire();
        CompanionTextClient old = phoneRead;
        phoneRead = null;
        if (phoneScreen != null) phoneScreen.cancel(old);
        else if (old != null) old.cancel();
    }

    private void onScreenSpeech(String item, String text, boolean definite, boolean voiceInput) {
        recognition.update(SystemClock.elapsedRealtime(), definite);
        // A partial transcript and a missing-final recovery share the same
        // acoustic phrase. Never discard its start or upload a second image
        // just because the local recognizer uses a different item ID.
        boolean recoveredDraft = definite && recovery.ownsTurn() && !completedDraft;
        if (!item.equals(screenItem) && !recoveredDraft) {
            if (screenFinal) discardPersonalAudio();
            clearVisualTurn();
        }
        screenItem = item;
        completedDraft = definite;
        if (definite) draftBlocked = false;
        fastEndpoint = false;
        if (definite) {
            // A final advances the mic revision. Verify the acoustic ticket
            // before that advance and bind only this confirmed visual turn.
            if (spare != null) {
                if (voiceInput && spare.currentOwner() && spare.samePhrase.getAsBoolean()
                        && ScreenQuestion.canUseWarmVideo(text)) spare.confirmedTurn = phoneTurn;
                else dropWarmSpeech();
            }
            ++endpointVersion;
        }
        if (!definite && !text.trim().isEmpty() && ScreenQuestion.refused(text)) draftBlocked = true;
        screenFinal = definite && voiceInput;
        if (phoneScreen == null || phoneScreen.awaitingVoiceTool() || !personalRouteActive
                || !voiceInput || !ready || paused || muted) return;
        if (!definite) stage("screen-draft");
        if (attempted && !requestIntent.accepts(text)) {
            // No second POST after an ASR correction. The canceled turn cannot
            // leak an old observation into a new question.
            if (reading != null) stage("screen-ignore");
            cancelObservation();
        }
        if (!attempted && requestIntent.observe(text, definite) && phoneScreen.contentVisible()
                && screenRouteAllowed(dragonVoice, personalRouteActive, activeTicket)) {
            String token = authProvider.resolveToken(this);
            if (!voiceScreenCurrent(phoneScreen, phoneScreen.contentEpoch(), token)) return;
            attempted = true;
            ScreenRead candidate = new ScreenRead(null);
            reading = candidate;
            stage("screen-prefetch");
            candidate.start(token, text);
            main.postDelayed(() -> {
                if (reading == candidate && candidate.id == null && !candidate.localOnly) cancelObservation();
            }, 8500L);
        }
        if (definite) {
            // Snapshot the pending turn *before* join can consume a local
            // answer. Drop anything not claimed by this final.
            dropPreview();
            waitingForScreenAnswer = reading != null;
            long turn = phoneTurn;
            ScreenRead candidate = reading;
            if (candidate != null) {
                candidate.join();
                main.postDelayed(() -> {
                    if (phoneTurn == turn && reading == candidate) candidate.tryReadAloud();
                }, 420L);
            }
            main.postDelayed(() -> { if (phoneTurn == turn) waitingForScreenAnswer = false; }, 8000L);
        } else {
            // One writer behind the actual mic tail handles both drafts and
            // missing text. Never race a bare commit against the recovery ID.
            fastEndpoint = (!draftBlocked && VideoQuestion.complete(text) && ScreenQuestion.complete(text))
                    || (reading != null && requestIntent.accepts(text) && ScreenQuestion.complete(text));
        }
    }

    // Ordered behind the actual quiet tail. No transcription, tool or image
    // is synthesized here. Only the current socket may accept this hint.
    private Runnable boundaryHint(VoiceBoundary boundary, long epoch, VoiceUplink stream,
                                  DoubaoRealtimeClient socket, PhoneScreenService screen,
                                  long version, long now) {
        final long ticket = boundary.ticket();
        final long writeTicket = boundary.writeTicket();
        final int duration = localCapable ? boundary.recoveryMs() : 0;
        final long tail = BuildConfig.DEBUG ? lastVoiceAt : 0;
        final long content = screen == null ? 0 : screen.contentEpoch();
        BooleanSupplier valid = () -> current(epoch) && stream == uplink && !stream.closed()
                && ready && !muted && !paused && socket == wsClient && phoneScreen == screen
                && (screen == null || (screen.contentVisible() && screen.contentEpoch() == content))
                && endpointVersion == version && boundary.ticket() == ticket
                && !waitingForScreenAnswer && !waitingForLocalChat && !speakingOrDraining();
        return () -> {
            BooleanSupplier onTime = () -> valid.getAsBoolean() && SystemClock.elapsedRealtime() - now < 500
                    && boundary.writeTicket() == writeTicket && recognition.canCommit(SystemClock.elapsedRealtime());
            if (!onTime.getAsBoolean()) return;
            long id = duration == 0 ? 0 : recovery.request(now, valid, tail);
            String hint = "{\"type\":\"input_audio_buffer.commit\""
                    + (id == 0 ? "" : ",\"baifan_recover\":{\"id\":" + id + ",\"ms\":" + duration + "}") + "}";
            if (socket.sendText(hint, onTime)) {
                if (id != 0) stage("voice-local-request");
                recognition.sent(SystemClock.elapsedRealtime());
                stage("voice-boundary");
                if (screen != null) main.post(() -> prepareWarmSpeech(valid));
                main.postDelayed(() -> {
                    if (id != 0) recovery.expire(id);
                    if (!valid.getAsBoolean() || !matchesTarget() ||
                            (screen != null && !screen.canReport(content))) return;
                    stage("voice-no-transcript");
                    android.widget.Toast.makeText(this, "还没听清，请再说一次",
                            android.widget.Toast.LENGTH_SHORT).show();
                }, id == 0 ? 3000L : VoiceRecovery.TIMEOUT_MS);
            } else if (id != 0) recovery.expire(id);
        };
    }

    static boolean screenRouteAllowed(DragonVoice.Profile profile, boolean personalRouteActive,
                                      DoubaoRealtimeClient.Ticket ticket) {
        if (!CompanionTextClient.supported()) return false;
        if (profile != null && profile.personal()) return personalRouteActive && ticket == null;
        return !personalRouteActive && ticket != null && CompanionTextClient.trustedScreenSocket(ticket.wsUrl);
    }

    static CompanionTextClient newScreenRequest(Context app) {
        return newScreenRequest(app, false);
    }

    private static CompanionTextClient newScreenRequest(Context app, boolean videoFrame) {
        return new CompanionTextClient(url -> VoiceTicketHttp.open(app, url), true, videoFrame);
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
                || !screenRouteAllowed(dragonVoice, personalRouteActive, activeTicket)) {
            cancelObservation();
            reportScreen(id, "当前通话无法查看手机屏幕，请核对屏幕共享和语音服务。", null);
            return;
        }
        stage("screen-tool");
        if (personalRouteActive && (!screenFinal || !question.equals(completedUser.trim()))) {
            stage(!screenFinal ? "screen-tool-no-final" : "screen-tool-mismatch");
            reportScreen(id, "本次提问已变化，不再读取画面。", null);
            return;
        }
        if (ScreenQuestion.refusedTool(question)) {
            stage(ScreenQuestion.refused(question) ? "screen-tool-refused" : "screen-tool-incomplete");
            cancelObservation();
            reportScreen(id, "本轮不读取手机画面，请勿重试或改用其他工具。", null);
            return;
        }
        // The tool can arrive after the verified readout has taken ownership
        // of playback. Close that real request without canceling the speaker.
        if (reading == null && direct != null && (direct.localOnly || direct.fallback != null) && direct.allowed()) {
            stage("screen-late-tool");
            reportScreen(id, "本轮已由手机处理，无需重复播报。", null);
            return;
        }
        // Some gateways dispatch the tool without echoing session.updated.
        if (screen.awaitingVoiceTool()) {
            screen.voiceToolReady();
            notifyUi();
        }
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
            // Until proof validation finishes, a genuine request still owns
            // the response. Resume realtime playback if synthesis is unavailable.
            if (reading.localOnly) {
                reading.localOnly = false;
                suppressScreenReply = false;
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
            if (focusRequest == null && !outputOnDemand && !watchAudioMode()) requestAudioFocus();
            if (!captureAuthorized()) throw new IllegalStateException("通话音频被占用");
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
                    limits.interaction(SystemClock.elapsedRealtime());
                    main.removeCallbacks(startupDeadline);
                    state = "listening";
                    stage("audio-ready");
                }
                statusLine = listeningStatus();
                // Queue behind any unmute or history control frame.
                VoiceUplink stream = uplink;
                if (stream != null) {
                    if (localCapable && localInput != stream) resetListening(stream);
                    writer.execute(stream::ready);
                }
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
        AudioManager.AudioRecordingCallback monitor;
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
            if (Build.VERSION.SDK_INT >= 29 && monitor != null) {
                try { input.unregisterAudioRecordingCallback(monitor); } catch (RuntimeException ignored) {}
                monitor = null;
            }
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
                || VoiceArbiter.shared().webCaptureOutstanding() || !captureAuthorized() || muted || paused)
            throw new IllegalStateException("录音授权或设备已变更");
        final Recorder recorder = audio.recorder().get();
        final AudioRecord capture = recorder.input;
        if (Build.VERSION.SDK_INT >= 29 && recorder.monitor == null) {
            // Observe only this recorder. A late callback from a released route
            // must not pause a different call or implicitly resume capture.
            recorder.monitor = new AudioManager.AudioRecordingCallback() {
                @Override public void onRecordingConfigChanged(
                        java.util.List<android.media.AudioRecordingConfiguration> configs) {
                    if (!active.get() || paused || muted || uplink == null || audio.recorder() == null
                            || audio.recorder().get() != recorder) return;
                    for (android.media.AudioRecordingConfiguration config : configs) {
                        if (config.getClientAudioSessionId() == capture.getAudioSessionId() && config.isClientSilenced()) {
                            stage("voice-record-silenced");
                            pauseForInterruption("audio_unavailable");
                            return;
                        }
                    }
                }
            };
            capture.registerAudioRecordingCallback(getMainExecutor(), recorder.monitor);
        }
        stage("mic-activate");
        capture.startRecording();
        if (expireStartup()) return;
        if (!captureAuthorized() || capture.getRecordingState() != AudioRecord.RECORDSTATE_RECORDING
                || (unmuteUntil != 0 && SystemClock.elapsedRealtime() >= unmuteUntil)) {
            throw new IllegalStateException("录音设备不可用");
        }
        main.removeCallbacks(unmuteDeadline);
        unmuteUntil = 0;

        final long epoch = generation;
        final DoubaoRealtimeClient socket = wsClient;
        final long handle = rustHandle;
        final boolean personal = personalRouteActive;
        final VoiceUplink stream = VoiceUplink.forCall(phoneScreen != null, personalRouteActive);
        signalAt = 0;
        recognition.reset();
        uplink = stream;
        main.postDelayed(microphoneDeadline, 2000L);
        stage("mic-start");
        workers.execute(() -> sendAudio(epoch, stream, socket, handle));
        workers.execute(() -> {
            byte[] chunk = new byte[1280];
            int bargeMs = 0;
            long bargeGeneration = playbackGeneration;
            boolean firstFrame = true, firstSignal = true;
            long lastActivityAt = 0;
            ScreenInput filter = new ScreenInput();
            ScreenInput.Onset onset = new ScreenInput.Onset();
            VoiceBoundary boundary = new VoiceBoundary();
            VideoLead.Onset videoOnset = new VideoLead.Onset();
            long echoUntil = 0, lastLift = 0;
            boolean wasSharing = false;
            try {
            while (current(epoch) && uplink == stream && !paused) {
                // A blocking read and its queued callback can cross a reply boundary.
                final long reply = playbackGeneration;
                PhoneScreenService screen = phoneScreen;
                boolean personalScreen = personal && screen != null;
                long content = personalScreen ? screen.contentEpoch() : 0;
                long revision = endpointVersion;
                int n;
                try {
                    n = capture.read(chunk, 0, stream.readBytes());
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
                Runnable after = null;
                if (personal) {
                    if (speakingOrDraining()) echoUntil = now + 300;
                    boolean waiting = waitingForScreenAnswer || waitingForLocalChat;
                    boolean onRoute = ready && now >= echoUntil && screen == phoneScreen
                            && (screen == null || (screen.contentVisible() && content == screen.contentEpoch()));
                    boolean listening = onRoute && !waiting;
                    if (videoOnset.offer(rms,n/32,personalScreen && listening && !speakingOrDraining())) {
                        long utterance = videoOnset.sequence();
                        main.post(() -> preparePhrase(epoch,stream,screen,content,revision,now,
                                () -> videoOnset.sequence() == utterance));
                    }
                    long observedTurn = phoneTurn;
                    long owner = recovery.ownerId();
                    // Physical sound alone must never discard an answer that
                    // has yet to speak. A fresh final can confirm this onset.
                    if (onset.interrupt(observedTurn, owner, rms, n/32, waiting && onRoute)) {
                        main.post(() -> {
                            if (current(epoch) && uplink == stream && observedTurn == phoneTurn
                                    && phoneScreen == screen && (screen == null || (content == screen.contentEpoch()
                                    && screen.contentVisible())) && ready && !paused && !muted
                                    && (waitingForScreenAnswer || waitingForLocalChat) && !speakingOrDraining()) {
                                recovery.heardOnset(owner, now);
                                stage("voice-onset-held");
                            }
                        });
                    }
                    if (onset.resume(observedTurn, onRoute && !speakingOrDraining() ? owner : 0,
                            rms, n/32, waiting)) {
                        main.post(() -> {
                            if (current(epoch) && uplink == stream && observedTurn == phoneTurn
                                    && phoneScreen == screen && !paused && !muted && ready
                                    && (screen == null || (screen.contentVisible() && content == screen.contentEpoch()))
                                    && !waitingForScreenAnswer && !waitingForLocalChat && !speakingOrDraining()
                                    && recovery.release(owner)) {
                                stage("voice-recovery-resume");
                                if ((reading != null && reading.localOnly)
                                        || (direct != null && direct.localOnly && !direct.chosen))
                                    clearVisualTurn();
                                recognition.reset();
                            }
                        });
                    }
                    if (wasSharing && screen == null && listening) stage("voice-listening");
                    if (screen != null || listening) wasSharing = screen != null;
                    boolean hint = boundary.frame(rms,n/32,revision,listening,fastEndpoint,personalScreen);
                    if (BuildConfig.DEBUG) {
                        String diagnostic = boundary.takeDiagnostic();
                        if (diagnostic != null) stage(diagnostic);
                    }
                    if (listening && (n==640 || n==1280)) {
                        if (boundary.liftSpeech(chunk,n,rms) && now - lastLift > 2000) {
                            stage("voice-faint");
                            lastLift = now;
                        }
                        if (hint && revision == endpointVersion && recognition.canCommit(now)) {
                            fastEndpoint = false;
                            stage("voice-quiet-tail");
                            after = boundaryHint(boundary,epoch,stream,socket,screen,revision,now);
                        }
                    }
                }
                if (personalScreen && rms > 0.14f) {
                    if (now - signalAt >= 300) {
                        stage("screen-signal");
                    }
                    signalAt = now;
                }
                byte[] outgoing = chunk;
                if (personalScreen && n == 640) {
                    outgoing = filter.apply(chunk, rms, waitingForScreenAnswer);
                } else filter.clear();
                boolean accepted = stream.offer(outgoing, n, after);
                if (BuildConfig.DEBUG) {
                    String diagnostic = stream.takeDiagnostic();
                    if (diagnostic != null) stage(diagnostic);
                }
                if (!accepted) {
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
                if (rms > 0.14f) lastVoiceAt = now;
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
                    bargeMs = 0;
                }
                if (reply == playbackGeneration && speakingOrDraining() && rms > 0.24f) {
                    if ((bargeMs += n / 32) >= 120) {
                        bargeMs = 0;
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
                    bargeMs = 0;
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
                boolean allowed = RealtimeCoreBridge.shouldSendUplink(handle);
                if (!allowed || !socket.sendAudio(pcm, currentStream)) {
                    main.post(() -> {
                        if (currentStream.getAsBoolean()) {
                            stage(allowed ? "uplink-write-failed" : "uplink-core-blocked");
                            pauseForInterruption("network_error");
                        }
                    });
                    return;
                }
                lastAudioSentAt = SystemClock.elapsedRealtime();
                if (BuildConfig.DEBUG) ++screenTxFrames;
                Runnable after = stream.afterSending(pcm);
                if (after != null && currentStream.getAsBoolean()) after.run();
                if (first && currentStream.getAsBoolean()) { stage("uplink-frame"); first = false; }
            }
        } catch (InterruptedException interrupted) {
            Thread.currentThread().interrupt();
        }
    }

    private void preparePlayback(long epoch) {
        VoiceAudio.Device<AudioTrack> owner = audio.newPlayer();
        boolean deferred = outputOnDemand;
        stage("player-prepare");
        player.execute(() -> {
            try {
                owner.prepare(() -> startPlayback(deferred));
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

    private AudioTrack startPlayback(boolean deferred) {
        int minPlay = AudioTrack.getMinBufferSize(24000, AudioFormat.CHANNEL_OUT_MONO, AudioFormat.ENCODING_PCM_16BIT);
        boolean enhance = V5Stage.enabled(this)
                && getSharedPreferences("companion-v3", MODE_PRIVATE).getBoolean(VoiceSpeaker.PREF, false);
        int normalBytes = Math.max(minPlay * 2, 4800);
        // The worker primes the queue once per reply on tracks supporting a low start threshold.
        boolean adjustable = (enhance || deferred) && Build.VERSION.SDK_INT >= 31;
        int bufferBytes = adjustable ? Math.max(normalBytes, PlaybackBuffer.VIDEO_BYTES) : normalBytes;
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
            if (enhance) speaker.attach(track, audioManager, main);
            if (adjustable && Build.VERSION.SDK_INT >= 31) {
                // Capacity absorbs scheduling jitter. Do not make the hardware
                // wait for a second preroll or route audio to a new device.
                boolean ready = false;
                try { ready = track.setStartThresholdInFrames(1) == 1; }
                catch (RuntimeException unsupported) { /* Use the original queue size below. */ }
                if (!ready) {
                    try { track.setBufferSizeInFrames(normalBytes / 2); } catch (RuntimeException unavailable) {}
                }
                playout.configure(ready && enhance);
            }
            if (!deferred) track.play();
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

    // Only the admitted realtime tail may outlast the last-packet watchdog.
    // Sample on main: the serial player itself could be blocked in write().
    private int drainingHead() {
        VoiceAudio.Device<AudioTrack> owner = audio.player();
        if (owner == null || !outputFocus.draining(draining, owner, focusGeneration, generation, playbackGeneration)
                || playbackStream != null || discarded == draining || direct != null || !outputOnDemand
                || focusRequest == null || !current(generation) || !personalRouteActive || !audio.sessionReady
                || paused || muted || !ready || !captured || uplink == null || uplink.closed()) return -1;
        try {
            Recorder recorder = audio.recorder() == null ? null : audio.recorder().get();
            AudioTrack track = owner.get();
            if (wsClient == null || !wsClient.isOpen() || track == null
                    || track.getPlayState() != AudioTrack.PLAYSTATE_PLAYING
                    || recorder == null || recorder.input.getRecordingState() != AudioRecord.RECORDSTATE_RECORDING
                    || !captureAuthorized() || !hasPermission() || !matchesTarget()
                    || !VoiceArbiter.shared().ownsRealtimeCall(arbiterOwnerId)
                    || VoiceArbiter.shared().webCaptureOutstanding()) return -1;
            return headPosition(track);
        } catch (RuntimeException unavailable) { return -1; }
    }

    private void checkStalledPlayback() {
        if (!outputOnDemand || focusRequest == null || !active.get() || paused) return;
        int head = drainingHead();
        long retry = outputFocus.recheck(SystemClock.elapsedRealtime(), head);
        if (retry > 0 && main.postDelayed(stalledPlayback, retry)) {
            stage("voice-rt-drain-progress");
            return; // only the normal ordered tail can release playback
        }
        stage("voice-output-stalled");
        pauseForInterruption("audio_unavailable");
    }

    private void enqueuePlayback(long gen, String delta) {
        enqueuePlayback(gen, delta, false);
    }

    private void enqueuePlayback(long gen, String delta, boolean videoHandoff) {
        final long epoch = generation;
        final RealtimePCMStream stream = playbackStream;
        final VoiceAudio.Device<AudioTrack> owner = audio.player();
        if (stream == null || owner == null || gen != playbackGeneration || paused || !audio.sessionReady) return;
        final boolean deferred = outputOnDemand;
        if (deferred && delta != null && !delta.isEmpty()) {
            try {
                if (!outputFocus.owns(stream,owner,focusGeneration)) {
                    if (!captureAuthorized()) throw new IllegalStateException("通话音频被占用");
                    if (focusRequest == null) requestAudioFocus();
                    if (focusRequest == null || !current(epoch) || paused) return;
                    outputFocus.granted(stream,owner,focusGeneration);
                }
                main.removeCallbacks(probePlayback);
                main.removeCallbacks(stalledPlayback);
                outputFocus.packet(SystemClock.elapsedRealtime());
                main.postDelayed(stalledPlayback, VoicePlaybackFocus.STALL_MS);
            } catch (RuntimeException unavailable) {
                pauseForInterruption("audio_unavailable");
                return;
            }
        }
        final long request = focusGeneration;
        boolean watchEnd = delta == null && personalRouteActive;
        final PlaybackBuffer.Source origin = videoHandoff ? PlaybackBuffer.Source.REALTIME
                : direct != null && direct.track == stream && direct.videoReadout
                ? PlaybackBuffer.Source.DIRECT : PlaybackBuffer.Source.ORDINARY;
        final long arrivalMs = SystemClock.elapsedRealtime();
        if (watchEnd) draining = stream;
        player.execute(() -> {
            // Do not compare against playbackStream: done may already have detached this reply.
            AudioTrack track = owner.get();
            BooleanSupplier valid = () -> current(epoch) && gen == playbackGeneration
                    && owner == audio.player() && !paused && discarded != stream
                    && (!deferred || (focusRequest != null && request == focusGeneration
                    && outputFocus.owns(stream,owner,request)));
            if (track == null || !valid.getAsBoolean()) {
                if (watchEnd) main.post(() -> finishTail(stream));
                return;
            }
            if (writtenStream != stream) {
                writtenStream = stream;
                if (BuildConfig.DEBUG) observedHead = stream;
                framesWritten = 0;
                replyStartHead = deferred || (personalRouteActive && phoneScreen != null) ? headPosition(track) : -1;
                videoUnderruns = origin != PlaybackBuffer.Source.ORDINARY
                        || (BuildConfig.DEBUG && phoneScreen != null) ? underruns(track) : -1;
                if (BuildConfig.DEBUG && origin != PlaybackBuffer.Source.ORDINARY)
                    stage(origin == PlaybackBuffer.Source.REALTIME ? "screen-buffer-rt" : "screen-buffer-direct");
            }
            try {
                byte[] pcm = delta == null ? stream.finish() : stream.decode(Base64.decode(delta, Base64.DEFAULT));
                boolean waiting = playout.pending(stream);
                byte[] readyPcm = playout.offer(stream, pcm, delta == null, origin, arrivalMs);
                PlaybackBuffer.Source source = playout.source(stream);
                boolean adaptive = source != PlaybackBuffer.Source.ORDINARY;
                if (readyPcm != null) {
                    if (BuildConfig.DEBUG && adaptive && framesWritten == 0 && readyPcm.length > 0)
                        stage(delta == null ? "screen-buffer-end" : "screen-buffer-full");
                    // Only check while more audio is arriving. The final drain
                    // of a complete utterance can itself increment this counter.
                    if (delta != null && videoUnderruns >= 0 && framesWritten > 0
                            && readyPcm.length > 0 && underruns(track) > videoUnderruns) {
                        playout.underrun(stream);
                        if (BuildConfig.DEBUG) stage(source == PlaybackBuffer.Source.DIRECT
                                ? "screen-video-underrun" : "screen-rt-underrun");
                        videoUnderruns = -1;
                    }
                    if (readyPcm.length > 0) writePCM(readyPcm, stream, track, owner, valid, epoch);
                } else if (!waiting) {
                    if (BuildConfig.DEBUG && phoneScreen != null) stage("screen-buffer-wait");
                    if (BuildConfig.DEBUG && adaptive)
                        stage("screen-buffer-ms-" + playout.waitMs(stream));
                    Runnable release = () -> {
                        if (!valid.getAsBoolean()) return;
                        byte[] tail = playout.expire(stream);
                        if (tail == null) return;
                        if (BuildConfig.DEBUG && adaptive) stage("screen-buffer-expired");
                        writePCM(tail, stream, track, owner, valid, epoch);
                    };
                    Runnable fromMain = () -> {
                        if (!valid.getAsBoolean()) return;
                        try { player.execute(release); }
                        catch (RejectedExecutionException closed) { /* Service destroyed. */ }
                    };
                    if (adaptive) {
                        // Same serial queue as offer/finish. A later packet or cancellation
                        // can overtake either deadline path, consuming the preroll at most once.
                        try {
                            player.schedule(() -> {
                                if (!valid.getAsBoolean()) return;
                                PlaybackBuffer.Deadline route = playout.deadline(stream);
                                if (route == PlaybackBuffer.Deadline.PLAYER) release.run();
                                else if (route == PlaybackBuffer.Deadline.MAIN) {
                                    if (BuildConfig.DEBUG) stage("screen-buffer-short");
                                    main.post(fromMain);
                                }
                            }, playout.waitMs(stream), TimeUnit.MILLISECONDS);
                        } catch (RejectedExecutionException closed) { /* Service destroyed. */ }
                    } else {
                        main.postDelayed(fromMain, personalRouteActive && phoneScreen != null
                                ? 60 : PlaybackBuffer.WAIT_MS);
                    }
                }
            } catch (RuntimeException badPacket) {
                outputFocus.failed(stream);
                playout.expire(stream);
                stream.abort();
            } finally {
                if (watchEnd && draining == stream) {
                    long frames = framesWritten;
                    long deadline = SystemClock.elapsedRealtime() + 1500;
                    int startHead = replyStartHead;
                    main.post(() -> checkTail(stream, track, frames, valid, deadline, startHead));
                }
            }
        });
    }

    private void checkTail(RealtimePCMStream stream, AudioTrack track, long frames,
                           BooleanSupplier valid, long deadline, int startHead) {
        if (draining != stream) return;
        try {
            if (valid.getAsBoolean() && SystemClock.elapsedRealtime() < deadline) {
                long played = PlaybackBuffer.played(startHead, track.getPlaybackHeadPosition());
                boolean saving = direct != null && direct.track == stream && direct.synthesis != null;
                if (played < frames) {
                    main.postDelayed(() -> checkTail(stream, track, frames, valid, deadline, startHead), 32);
                    return;
                }
                if (saving && startHead >= 0) direct.savePronunciation(frames);
            } else if (BuildConfig.DEBUG && direct != null && direct.track == stream && direct.synthesis != null) {
                stage("screen-voice-tail-unverified");
            }
        } catch (RuntimeException closed) { /* Owner released its device. */ }
        finishTail(stream);
    }

    private void finishTail(RealtimePCMStream stream) {
        if (draining != stream) return;
        if (direct != null && direct.track == stream) direct.eraseSynthesis();
        draining = null;
        if (outputOnDemand && outputFocus.end(stream)) {
            flushPlayback();
            stage("voice-output-released");
        }
        notifyUi();
    }

    private void writePCM(byte[] pcm, RealtimePCMStream stream, AudioTrack track,
                          VoiceAudio.Device<AudioTrack> owner, BooleanSupplier valid, long epoch) {
        try {
            for (int offset = 0; offset < pcm.length && valid.getAsBoolean();) {
                // Recheck ownership between bounded writes even when the server sends a large delta.
                int bytes = Math.min(pcm.length - offset, SpeakerBoost.CHUNK_BYTES);
                boolean shared = phoneScreen != null;
                boolean trackStart = BuildConfig.DEBUG && framesWritten == 0 && (shared || recovery.afterShare());
                boolean timingVideo = trackStart && playout.source(stream) != PlaybackBuffer.Source.ORDINARY;
                if (timingVideo) stage("screen-write-enter");
                int head = trackStart ? headPosition(track) : -1;
                int written = 0;
                if (offset == 0 && track.getPlayState() != AudioTrack.PLAYSTATE_PLAYING) {
                    // Never start a deferred track empty when PCM is already
                    // available. A stopped track must not receive a blocking write.
                    if (shared && outputOnDemand && framesWritten == 0)
                        written = speaker.prime(track, pcm);
                    if (!valid.getAsBoolean()) {
                        if (owner == audio.player()) flushPlayback(track);
                        return;
                    }
                    track.play();
                }
                if (written == 0 && valid.getAsBoolean()) written = speaker.write(track, pcm, offset, bytes);
                if (!valid.getAsBoolean()) {
                    // A blocking write can race immediate flush. Clear its late remainder
                    // before the serial executor admits any new audio on the same track.
                    if (owner == audio.player() && !paused && current(epoch)) flushPlayback(track);
                    return;
                }
                if (written <= 0 || (written & 1) != 0) {
                    outputFocus.failed(stream);
                    stream.abort();
                    return;
                }
                offset += written;
                framesWritten += written / 2;
                if (trackStart) {
                    stage(shared ? "screen-write" : "voice-chat-write");
                    if (head >= 0) {
                        long wrote = SystemClock.elapsedRealtime();
                        main.post(() -> {
                            if (timingVideo && stream == observedHead && valid.getAsBoolean())
                                stage("screen-write-main");
                            observePlayback(track, stream, valid, head, wrote, shared);
                        });
                    }
                }
                if (firstPlayback) {
                    stage("playback-frame");
                    firstPlayback = false;
                }
            }
        } catch (RuntimeException badTrack) {
            outputFocus.failed(stream);
            stream.abort();
        }
    }

    private static int underruns(AudioTrack track) {
        try { return track.getUnderrunCount(); }
        catch (RuntimeException closed) { return -1; }
    }

    private static int headPosition(AudioTrack track) {
        try { return track.getPlaybackHeadPosition(); }
        catch (RuntimeException closed) { return -1; }
    }

    private void observePlayback(AudioTrack track, RealtimePCMStream stream, BooleanSupplier valid,
                                 int head, long wrote, boolean shared) {
        if (stream != observedHead || !valid.getAsBoolean()) return;
        long elapsed = SystemClock.elapsedRealtime() - wrote;
        int position = headPosition(track);
        if (position < 0 || elapsed > 2000) {
            stage("voice-head-unconfirmed");
        } else if (position > head) {
            // A late first advance is a measured delay, never backdate it
            // to the write or credit it to the next reply on this track.
            if (elapsed > 800) stage("voice-head-late");
            stage(shared ? "screen-playing" : "voice-chat-playing");
        } else {
            main.postDelayed(() -> observePlayback(track, stream, valid, head, wrote, shared), 12L);
        }
    }

    private void flushPlayback() {
        VoiceAudio.Device<AudioTrack> owner = audio.player();
        flushPlayback(owner == null ? null : owner.get());
        if (outputOnDemand) abandonAudioFocus();
    }

    private void flushPlayback(AudioTrack track) {
        if (track == null) return;
        try {
            track.pause();
            track.flush();
            if (!outputOnDemand && focusRequest != null && !paused) track.play();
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
        resetListening(null);
        captured = false;
        lastRms = 0;
        audio.stopRecorder();
    }

    private void closeAudioDevices() {
        if (outputOnDemand) abandonAudioFocus();
        draining = null;
        playbackStream = null;
        stopMicrophone();
        audio.close();
    }

    private void stopAudioPipeline() {
        closeAudioDevices();
        abandonAudioFocus();
        Object previous = modeGuard;
        modeGuard = null;
        outputOnDemand = false;
        if (Build.VERSION.SDK_INT >= 31 && previous != null) {
            try { audioManager.removeOnModeChangedListener((AudioManager.OnModeChangedListener) previous); }
            catch (RuntimeException ignored) { /* Already invalidated. */ }
        }
    }

    private void showSharingPause() {
        if (phoneScreen == null || muted || !PetOverlayService.isRunning()) return;
        android.widget.Toast.makeText(this, "通话已暂停，轻点小角色后选「继续」",
                android.widget.Toast.LENGTH_LONG).show();
    }

    private void pauseForInterruption(String reason) {
        if (!active.get()) return;
        completedUser = "";
        boolean broken = !ready || "network_error".equals(reason);
        boolean focusLoss = "audio_focus_loss".equals(reason);
        if (broken || muted || !focusLoss) stage("voice-pause-invalid");
        if (paused && !broken) return;
        if (broken) stage("voice-transport-interrupted");
        else if (focusLoss && !muted) stage("voice-focus-paused");
        else stage("voice-capture-paused");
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
        if (!broken) showSharingPause();
    }

    private void closeTransport() {
        generation++;
        localCapable = false;
        localInput = null;
        recovery.reset();
        suppressScreenReply = false;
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
        stage(phoneScreen == null ? "voice-end-chat" : "voice-end-sharing");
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
        recovery.clearShareState();
        history = null;
        lastStatusLine = statusLine = finalStatus;
        stopForeground(STOP_FOREGROUND_REMOVE);
        for (StateListener listener : listeners) listener.onCallEnded(ended, finalStatus);
    }

    private void stopSessionAndService(String finalStatus) {
        finishSession(finalStatus);
        stopSelfResult(lastStartId);
    }

    // A media application may request transient playback focus on every
    // foreground transition. While listening we have no output to arbitrate.
    // Keep the call-mode and per-recorder interruption guards independent.
    private boolean watchAudioMode() {
        if (Build.VERSION.SDK_INT < 31 || audioManager == null || !VoicePlaybackFocus.eligible(
                Build.VERSION.SDK_INT, personalRouteActive, PetOverlayService.isRunning(), phoneScreen != null))
            return false;
        AudioManager.OnModeChangedListener listener = new AudioManager.OnModeChangedListener() {
            @Override public void onModeChanged(int mode) {
                if (modeGuard != this || !active.get() || paused || mode == AudioManager.MODE_NORMAL) return;
                stage("voice-mode-busy");
                pauseForInterruption("audio_unavailable");
            }
        };
        try {
            audioManager.addOnModeChangedListener(getMainExecutor(),listener);
        } catch (RuntimeException unavailable) {
            stage("voice-mode-unavailable");
            return false;
        }
        modeGuard = listener;
        outputOnDemand = true;
        stage("voice-focus-on-demand");
        return true;
    }

    private boolean captureAuthorized() {
        if (!outputOnDemand) return focusRequest != null;
        try {
            return modeGuard != null && audioManager.getMode() == AudioManager.MODE_NORMAL
                    && !audioManager.isMicrophoneMute();
        } catch (RuntimeException unavailable) { return false; }
    }

    private void requestAudioFocus() {
        if (audioManager == null) return;
        if (Build.VERSION.SDK_INT >= 26) {
            // A warm resume may reuse the same socket. Ignore queued callbacks
            // from an older focus request even within one transport generation.
            long requestId = ++focusGeneration;
            boolean alongsideMedia = outputOnDemand || phoneScreen != null || (personalRouteActive && PetOverlayService.isRunning());
            int gain = alongsideMedia ? AudioManager.AUDIOFOCUS_GAIN_TRANSIENT_MAY_DUCK
                    : AudioManager.AUDIOFOCUS_GAIN_TRANSIENT_EXCLUSIVE;
            focusRequest = new AudioFocusRequest.Builder(gain)
                    .setAudioAttributes(new AudioAttributes.Builder()
                            .setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
                            .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                            .build())
                    .setOnAudioFocusChangeListener(change -> {
                        if (focusRequest == null || requestId != focusGeneration || !active.get() || paused) return;
                        if (change == AudioManager.AUDIOFOCUS_LOSS || change == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT) {
                            stage(change == AudioManager.AUDIOFOCUS_LOSS ? "voice-focus-loss" : "voice-focus-transient");
                            pauseForInterruption("audio_focus_loss");
                        } else if (change == AudioManager.AUDIOFOCUS_GAIN) stage("voice-focus-gain");
                        else if (change == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK) stage("voice-focus-duck");
                    }, main)
                    .build();
            if (audioManager.requestAudioFocus(focusRequest) != AudioManager.AUDIOFOCUS_REQUEST_GRANTED) {
                stage("voice-focus-denied");
                abandonAudioFocus();
                throw new IllegalStateException("音频焦点不可用");
            }
            stage(alongsideMedia ? "voice-focus-shared" : "voice-focus-exclusive");
        }
    }

    private void abandonAudioFocus() {
        main.removeCallbacks(probePlayback);
        main.removeCallbacks(stalledPlayback);
        outputFocus.clear();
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
        updateSampling();
        publishVoiceState();
    }

    private void updateSampling() {
        if (phoneScreen != null) {
            boolean sampling = !phoneScreen.awaitingVoiceTool() && ready && captured && !paused && !muted
                    && screenRouteAllowed(dragonVoice, personalRouteActive, activeTicket);
            phoneScreen.setSampling(sampling);
            if (sampling && personalRouteActive && screenPreflight == null && phoneScreen.allowed()) {
                prepareScreenTransport(phoneScreen);
            } else if (!sampling && screenPreflight != null) screenPreflight.cancel();
        }
    }

    private void publishVoiceState() {
        if (!active.get()) return;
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
