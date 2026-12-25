package com.keepwork.mobile;

import android.Manifest;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.PackageManager;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.speech.RecognitionListener;
import android.speech.RecognizerIntent;
import android.speech.SpeechRecognizer;
import android.speech.tts.TextToSpeech;
import android.speech.tts.UtteranceProgressListener;
import java.util.ArrayList;
import java.util.Locale;
import java.util.UUID;
import java.util.function.BooleanSupplier;

/**
 * Foreground continuous speech-input controller backed by Android SpeechRecognizer + optional TTS.
 *
 * Security & lifecycle invariants (aligned with core VoiceOwner):
 * - Starts capture only from an explicit user action while the hosting Activity is foreground.
 * - Never auto-resumes after audio focus loss, noisy audio route change, screen-off, or backgrounding.
 * - Bounds consecutive silence retries so the microphone never stays open indefinitely.
 * - Pauses speech capture whenever TTS playback is active to prevent acoustic echo loops.
 */
final class VoiceSessionController {
    enum State { IDLE, LISTENING, PAUSED, SPEAKING, UNAVAILABLE }

    interface Listener {
        void onStateChanged(State state, String message);
        void onPartialTranscript(String partial);
        void onFinalUtterance(String utterance);
        // Timeout/error partials are editable text only, never a send trigger.
        default void onRecoveredUtterance(String utterance) { onPartialTranscript(utterance); }
        void onLevelChanged(float normalizedLevel);
    }

    private static final int MAX_CONSECUTIVE_SILENCE = 3;
    private static final long CONTINUOUS_RESTART_DELAY_MS = 350L;
    private static final long SILENCE_RETRY_DELAY_MS = 320L;

    private final Context appContext;
    private final Listener listener;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final AudioManager audioManager;
    private final String arbiterOwnerId = "and-dictation-" + UUID.randomUUID();

    private SpeechRecognizer recognizer;
    private AudioFocusRequest focusRequest;
    private TextToSpeech tts;
    private boolean ttsReady;
    private String pendingTtsText;
    private String utteranceId;
    private DragonNarrator narrator;
    private static DragonNarrator audible;
    private boolean rolePlayback;
    private long playbackEpoch;
    private boolean receiversRegistered;
    private Object modeChangedListener; // AudioManager.OnModeChangedListener on API 31+

    private State state = State.IDLE;
    private boolean continuousMode = true;
    private boolean pausedForAutoSend;
    private boolean preferOnDevice;
    private int consecutiveSilence;
    private int transientRetryCount;
    private int generation;
    private long dictationEpoch = -1;
    private String latestPartial = "";
    private boolean destroyed;

    private final Runnable restartTask = this::beginRecognitionCycle;

    // AudioFocus is requested ONLY for reply playback, never during SpeechRecognizer capture.
    // External RecognitionService processes (e.g. GoogleTTSRecognitionService) request their own
    // transient focus when opening the microphone; holding EXCLUSIVE focus ourselves causes an
    // immediate self-inflicted AUDIOFOCUS_LOSS_TRANSIENT loop.
    private void focusChanged(long epoch, int change) {
        if (change == AudioManager.AUDIOFOCUS_LOSS || change == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT)
            finishPlayback(epoch, "语音播报已被其他音频打断");
    }

    private final BroadcastReceiver systemReceiver = new BroadcastReceiver() {
        @Override
        public void onReceive(Context context, Intent intent) {
            if (destroyed || intent == null) return;
            String action = intent.getAction();
            if (AudioManager.ACTION_AUDIO_BECOMING_NOISY.equals(action)) {
                main.post(() -> pauseByInterruption("音频设备已切换，已暂停收音（需手动点击恢复）"));
            } else if (Intent.ACTION_SCREEN_OFF.equals(action)) {
                main.post(() -> pauseByInterruption("屏幕关闭，已释放麦克风"));
            }
        }
    };

    VoiceSessionController(Context context, Listener listener) {
        this.appContext = context.getApplicationContext();
        this.listener = listener;
        this.audioManager = (AudioManager) appContext.getSystemService(Context.AUDIO_SERVICE);
        registerReceivers();
    }

    State state() {
        return state;
    }

    boolean isListening() {
        return state == State.LISTENING;
    }

    boolean ownsDictation() {
        if (destroyed || dictationEpoch < 0) return false;
        VoiceArbiter leases = VoiceArbiter.shared();
        return state == State.LISTENING
                ? leases.dictationEpoch(arbiterOwnerId) == dictationEpoch
                : state == State.IDLE && leases.acquisitionEpoch() == dictationEpoch;
    }

    boolean isSpeechServiceAvailable() {
        if (SpeechRecognizer.isRecognitionAvailable(appContext)) return true;
        return Build.VERSION.SDK_INT >= 33 && SpeechRecognizer.isOnDeviceRecognitionAvailable(appContext);
    }

    void setContinuousMode(boolean enabled) {
        continuousMode = enabled;
    }

    void setPausedForAutoSend(boolean paused) {
        pausedForAutoSend = paused;
        if (!paused && state == State.LISTENING && continuousMode && recognizer == null) {
            scheduleRestart(CONTINUOUS_RESTART_DELAY_MS);
        }
    }

    /** Starts capture strictly from a deliberate foreground user tap. */
    boolean startByUser() {
        if (destroyed) return false;
        stopSpeaking();
        if (appContext.checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            transition(State.PAUSED, "需要麦克风权限才能使用连续语音输入");
            return false;
        }
        if (!isSpeechServiceAvailable()) {
            transition(State.UNAVAILABLE, "当前设备未安装系统语音识别服务，可直接编辑下方草稿或使用输入法听写");
            return false;
        }
        if (isInCallAudioMode()) {
            transition(State.PAUSED, "当前正在通话中，挂断后轻点「继续说话」");
            return false;
        }
        VoiceArbiter.Result arbitration = VoiceArbiter.shared().acquireDictation(
                arbiterOwnerId,
                false,
                () -> stopByUser("已切换语音入口，连续听写已释放麦克风")
        );
        if (arbitration == VoiceArbiter.Result.BLOCKED_BY_REALTIME_CALL) {
            transition(State.PAUSED, "实时语音通话进行中，请先挂断通话后再开启连续听写");
            return false;
        }
        dictationEpoch = VoiceArbiter.shared().dictationEpoch(arbiterOwnerId);
        if (dictationEpoch < 0) return false;
        pausedForAutoSend = false;
        consecutiveSilence = 0;
        transientRetryCount = 0;
        latestPartial = "";
        generation++;
        transition(State.LISTENING, continuousMode ? "连续收音中… 说完一句自动衔接下一句" : "正在聆听…");
        beginRecognitionCycle();
        return true;
    }

    private boolean isInCallAudioMode() {
        if (audioManager == null) return false;
        int mode = audioManager.getMode();
        return mode == AudioManager.MODE_IN_CALL
                || mode == AudioManager.MODE_IN_COMMUNICATION
                || mode == AudioManager.MODE_RINGTONE;
    }

    /** Stops listening from an explicit user stop action. */
    void stopByUser(String statusText) {
        if (destroyed) return;
        generation++;
        pausedForAutoSend = false;
        consecutiveSilence = 0;
        main.removeCallbacks(restartTask);
        teardownRecognizer();
        stopTtsInternal();
        abandonAudioFocus();
        VoiceArbiter.shared().release(VoiceArbiter.Mode.DICTATION, arbiterOwnerId);
        listener.onPartialTranscript("");
        listener.onLevelChanged(0f);
        transition(State.IDLE, statusText == null ? "已停止收音" : statusText);
    }

    /** Pauses immediately on Activity onStop / backgrounding. Never auto-resumes. */
    void pauseForBackground() {
        if (destroyed) return;
        if (state == State.LISTENING || state == State.SPEAKING || ownsDictation()) {
            generation++;
            pausedForAutoSend = false;
            main.removeCallbacks(restartTask);
            teardownRecognizer();
            stopTtsInternal();
            abandonAudioFocus();
            VoiceArbiter.shared().release(VoiceArbiter.Mode.DICTATION, arbiterOwnerId);
            listener.onPartialTranscript("");
            listener.onLevelChanged(0f);
            transition(State.PAUSED, "切到后台已自动释放麦克风，回到前台后轻点「开始说话」继续");
        }
    }

    /** Invalidate in-flight synthesis immediately on voice or consent changes. */
    static void stopDragonNarration() {
        VoiceArbiter.shared().stopPlayback();
    }

    static boolean dragonAudible() { return audible != null; }

    boolean replyAudible() {
        return state == State.SPEAKING && (!rolePlayback || (narrator != null && audible == narrator));
    }

    private void setAudible(DragonNarrator source) {
        if (audible == source) return;
        audible = source;
        CompanionSession session = CompanionSession.current();
        if (session != null) main.post(session::publish);
    }

    /** Only fixed phrases may be sent without enabling cloud task narration. */
    void previewCompanion() {
        CompanionSession session = CompanionSession.current();
        if (session == null || session.target == null) return;
        String role = session.target.role;
        DragonVoice.Profile profile = DragonVoice.forRole(appContext, role);
        if (profile == null) {
            replyNotice("请先设置伙伴声线");
            return;
        }
        String key = session.target.key;
        long epoch = session.selectionEpoch();
        BooleanSupplier allowed = () -> !session.calling() && !session.connecting
                && session.currentSelection(epoch, key) && session.signedIn()
                && profile.matches(DragonVoice.forRole(appContext, role));
        if (!allowed.getAsBoolean()) {
            replyNotice("请确认已登录，结束通话后再试听");
            return;
        }
        play(profile.fishSpeaker == null ? "嗨，我在这儿！你看，是这样。" :
                "嗨，我是大肥鱼。今天咱们一起解决哪个问题？", profile, allowed);
    }

    void speakReply(String text, String roleId, BooleanSupplier current) {
        if (destroyed || text == null || text.trim().isEmpty() || !current.getAsBoolean()) return;
        DragonVoice.Profile profile = DragonVoice.forRole(appContext, roleId);
        if (profile != null && !DragonVoice.canNarrate(appContext)) {
            replyNotice("请先在「小家 → 个人设置 → 伙伴声音」允许联网播报");
            return;
        }
        String clean = profile == null ? sanitizeForSpeech(text) : TaskReplySpeech.forCloud(text);
        if (clean.isEmpty()) {
            replyNotice("回复含敏感内容或没有可朗读的正文，已保留文字");
            return;
        }
        play(clean, profile, () -> DragonVoice.canNarrate(appContext) && current.getAsBoolean());
    }

    private boolean canPlay() {
        android.os.PowerManager power = appContext.getSystemService(android.os.PowerManager.class);
        android.app.KeyguardManager lock = appContext.getSystemService(android.app.KeyguardManager.class);
        return power != null && power.isInteractive() && lock != null && !lock.isDeviceLocked()
                && audioManager != null && audioManager.getMode() == AudioManager.MODE_NORMAL;
    }

    private void play(String clean, DragonVoice.Profile profile, BooleanSupplier allowed) {
        if (destroyed) return;
        if (!canPlay()) {
            replyNotice("锁屏或通话中，暂不播报");
            return;
        }
        stopSpeaking();
        final long epoch = ++playbackEpoch;
        if (!VoiceArbiter.shared().acquirePlayback(arbiterOwnerId, () -> finishPlayback(epoch, "已停止播报"))) {
            replyNotice("其他语音入口正在使用中，暂不播报");
            return;
        }
        generation++;
        main.removeCallbacks(restartTask);
        teardownRecognizer();
        listener.onPartialTranscript("");
        listener.onLevelChanged(0f);
        rolePlayback = profile != null;
        transition(State.SPEAKING, profile == null ? "正在播报回复，可随时打断" : "伙伴正在准备播报，可随时打断");
        if (epoch != playbackEpoch || destroyed) return;
        try {
            if (!requestAudioFocus(epoch)) {
                finishPlayback(epoch, "其他音频正在使用中，暂不播报");
                return;
            }
            if (profile == null) {
                ensureTtsAndSpeak(clean);
                return;
            }
            narrator = new DragonNarrator(appContext, profile, clean,
                    () -> epoch == playbackEpoch && !destroyed && canPlay() && allowed.getAsBoolean(),
                    ok -> {
                        if (epoch == playbackEpoch && narrator != null)
                            finishPlayback(epoch, ok ? "播报完成" : narrator.failureHint());
                    });
            narrator.onAudioStart(() -> {
                if (epoch != playbackEpoch || destroyed || narrator == null) return;
                setAudible(narrator);
                replyNotice("伙伴正在播报，可随时打断");
            });
            narrator.start();
        } catch (RuntimeException unavailable) {
            finishPlayback(epoch, "语音播报暂不可用，已保留文字");
        }
    }

    void replyNotice(String message) {
        if (!destroyed) listener.onStateChanged(state, message);
    }

    private void finishPlayback(long epoch, String message) {
        if (destroyed || state != State.SPEAKING || epoch != playbackEpoch) return;
        stopTtsInternal();
        abandonAudioFocus();
        transition(State.IDLE, message);
    }

    void stopSpeaking() {
        finishPlayback(playbackEpoch, "已停止播报");
    }

    void destroy() {
        if (destroyed) return;
        destroyed = true;
        generation++;
        main.removeCallbacks(restartTask);
        teardownRecognizer();
        stopTtsInternal();
        abandonAudioFocus();
        VoiceArbiter.shared().release(VoiceArbiter.Mode.DICTATION, arbiterOwnerId);
        unregisterReceivers();
        if (tts != null) {
            try {
                tts.stop();
                tts.shutdown();
            } catch (Exception ignored) {
            }
            tts = null;
            ttsReady = false;
        }
    }

    private void pauseByInterruption(String reason) {
        if (destroyed || (state != State.LISTENING && state != State.SPEAKING && !ownsDictation())) return;
        generation++;
        pausedForAutoSend = false;
        main.removeCallbacks(restartTask);
        teardownRecognizer();
        stopTtsInternal();
        abandonAudioFocus();
        VoiceArbiter.shared().release(VoiceArbiter.Mode.DICTATION, arbiterOwnerId);
        listener.onPartialTranscript("");
        listener.onLevelChanged(0f);
        transition(State.PAUSED, reason);
    }

    private void beginRecognitionCycle() {
        if (destroyed || state != State.LISTENING || pausedForAutoSend) return;
        if (VoiceArbiter.shared().webCaptureOutstanding()) {
            pauseByInterruption("正在结束网页收音，请稍后再点一次");
            return;
        }
        if (isInCallAudioMode()) {
            pauseByInterruption("检测到通话进行中，已暂停收音（挂断后轻点恢复）");
            return;
        }
        main.removeCallbacks(restartTask);
        teardownRecognizer();
        latestPartial = "";

        final int cycleGen = generation;
        try {
            recognizer = createRecognizer();
            if (recognizer == null) {
                transition(State.UNAVAILABLE, "当前设备未提供可用的系统语音识别器");
                return;
            }
            recognizer.setRecognitionListener(new RecognitionListener() {
                @Override
                public void onReadyForSpeech(Bundle params) {
                    if (destroyed || cycleGen != generation || state != State.LISTENING) return;
                    transientRetryCount = 0;
                    listener.onStateChanged(State.LISTENING,
                            preferOnDevice
                                    ? "本机离线连续收音中… 请直接说话"
                                    : (continuousMode ? "连续收音中… 请直接说话" : "请说话…"));
                }

                @Override public void onBeginningOfSpeech() {}

                @Override
                public void onRmsChanged(float rmsdB) {
                    if (destroyed || cycleGen != generation || state != State.LISTENING) return;
                    float normalized = Math.max(0f, Math.min(1f, (rmsdB + 2f) / 12f));
                    listener.onLevelChanged(normalized);
                }

                @Override public void onBufferReceived(byte[] buffer) {}

                @Override
                public void onEndOfSpeech() {
                    if (destroyed || cycleGen != generation) return;
                    listener.onLevelChanged(0.08f);
                }

                @Override
                public void onPartialResults(Bundle partialResults) {
                    if (destroyed || cycleGen != generation || state != State.LISTENING) return;
                    String text = bestResult(partialResults);
                    if (!text.isEmpty()) {
                        latestPartial = text;
                        listener.onPartialTranscript(text);
                    }
                }

                @Override
                public void onResults(Bundle results) {
                    if (destroyed || cycleGen != generation || state != State.LISTENING) return;
                    teardownRecognizer();
                    String fallbackPartial = latestPartial;
                    latestPartial = "";
                    listener.onPartialTranscript("");
                    listener.onLevelChanged(0f);

                    String text = bestResult(results);
                    if (text.isEmpty() && !fallbackPartial.isEmpty()) {
                        recoverPartial(fallbackPartial);
                        return;
                    }
                    if (!text.isEmpty()) {
                        consecutiveSilence = 0;
                        transientRetryCount = 0;
                        listener.onFinalUtterance(text);
                    }
                    if (state != State.LISTENING || pausedForAutoSend) return;
                    if (continuousMode) {
                        scheduleRestart(CONTINUOUS_RESTART_DELAY_MS);
                    } else {
                        transition(State.IDLE, "识别完成，可继续说话或发送", !text.isEmpty());
                    }
                }

                @Override
                public void onError(int error) {
                    if (destroyed || cycleGen != generation || state != State.LISTENING) return;
                    teardownRecognizer();
                    String rescued = latestPartial;
                    latestPartial = "";
                    listener.onPartialTranscript("");
                    listener.onLevelChanged(0f);

                    // Never silently discard already-recognized partial speech on end/timeout/error.
                    if (!rescued.isEmpty()) {
                        recoverPartial(rescued);
                        return;
                    }

                    // Network/server failure -> automatically fall back to on-device recognizer if available (Android 13+).
                    boolean isNetworkErr = error == SpeechRecognizer.ERROR_NETWORK
                            || error == SpeechRecognizer.ERROR_NETWORK_TIMEOUT
                            || error == SpeechRecognizer.ERROR_SERVER
                            || error == 11 /* ERROR_SERVER_DISCONNECTED */;
                    if (isNetworkErr && !preferOnDevice && Build.VERSION.SDK_INT >= 33
                            && SpeechRecognizer.isOnDeviceRecognitionAvailable(appContext)) {
                        preferOnDevice = true;
                        transientRetryCount = 0;
                        listener.onStateChanged(State.LISTENING, "云端识别超时，已自动切换本机离线识别…");
                        scheduleRestart(250L);
                        return;
                    }

                    // Transient recognizer busy / HAL audio reset -> retry cleanly once before pausing.
                    if ((error == SpeechRecognizer.ERROR_RECOGNIZER_BUSY || error == SpeechRecognizer.ERROR_AUDIO)
                            && !isInCallAudioMode() && transientRetryCount < 1) {
                        transientRetryCount++;
                        listener.onStateChanged(State.LISTENING, "正在重新连接麦克风…");
                        scheduleRestart(650L);
                        return;
                    }

                    if (error == SpeechRecognizer.ERROR_NO_MATCH
                            || error == SpeechRecognizer.ERROR_SPEECH_TIMEOUT) {
                        consecutiveSilence++;
                        if (continuousMode && consecutiveSilence < MAX_CONSECUTIVE_SILENCE && !pausedForAutoSend) {
                            listener.onStateChanged(State.LISTENING,
                                    "等待说话中…（连续监听 " + consecutiveSilence + "/" + MAX_CONSECUTIVE_SILENCE + "）");
                            scheduleRestart(SILENCE_RETRY_DELAY_MS);
                            return;
                        }
                        transition(State.PAUSED, "连续静默已暂停收音，轻点「开始说话」继续");
                        return;
                    }
                    transition(State.PAUSED, errorMessage(error));
                }

                @Override public void onEvent(int eventType, Bundle params) {}
            });

            Intent intent = new Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH);
            intent.putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM);
            intent.putExtra(RecognizerIntent.EXTRA_LANGUAGE, Locale.CHINA.toLanguageTag());
            intent.putExtra(RecognizerIntent.EXTRA_LANGUAGE_PREFERENCE, Locale.CHINA.toLanguageTag());
            intent.putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true);
            intent.putExtra(RecognizerIntent.EXTRA_MAX_RESULTS, 1);
            intent.putExtra(RecognizerIntent.EXTRA_SPEECH_INPUT_COMPLETE_SILENCE_LENGTH_MILLIS, 1800L);
            intent.putExtra(RecognizerIntent.EXTRA_SPEECH_INPUT_POSSIBLY_COMPLETE_SILENCE_LENGTH_MILLIS, 1400L);
            if (preferOnDevice) {
                intent.putExtra(RecognizerIntent.EXTRA_PREFER_OFFLINE, true);
            }
            recognizer.startListening(intent);
        } catch (RuntimeException e) {
            teardownRecognizer();
            transition(State.PAUSED, "语音识别启动失败，请改用文字或重试");
        }
    }

    private void recoverPartial(String text) {
        if (!ownsDictation()) return;
        listener.onRecoveredUtterance(text);
        stopByUser("未收到完整识别结果，请核对草稿后手动发送");
    }

    private SpeechRecognizer createRecognizer() {
        if (preferOnDevice && Build.VERSION.SDK_INT >= 33 && SpeechRecognizer.isOnDeviceRecognitionAvailable(appContext)) {
            return SpeechRecognizer.createOnDeviceSpeechRecognizer(appContext);
        }
        if (SpeechRecognizer.isRecognitionAvailable(appContext)) {
            return SpeechRecognizer.createSpeechRecognizer(appContext);
        }
        if (Build.VERSION.SDK_INT >= 33 && SpeechRecognizer.isOnDeviceRecognitionAvailable(appContext)) {
            preferOnDevice = true;
            return SpeechRecognizer.createOnDeviceSpeechRecognizer(appContext);
        }
        return null;
    }

    private void scheduleRestart(long delayMs) {
        main.removeCallbacks(restartTask);
        main.postDelayed(restartTask, delayMs);
    }

    private void teardownRecognizer() {
        if (recognizer != null) {
            // Invalidate this cycle before cancel() can synchronously report an error.
            generation++;
            try {
                recognizer.cancel();
                recognizer.destroy();
            } catch (Exception ignored) {
            }
            recognizer = null;
        }
    }

    private boolean requestAudioFocus(long epoch) {
        if (audioManager == null) return true;
        abandonAudioFocus();
        AudioAttributes attrs = new AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_ASSISTANT)
                .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                .build();
        focusRequest = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT_EXCLUSIVE)
                .setAudioAttributes(attrs)
                .setOnAudioFocusChangeListener(change -> focusChanged(epoch, change), main)
                .build();
        return audioManager.requestAudioFocus(focusRequest) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED;
    }

    private void abandonAudioFocus() {
        if (audioManager != null && focusRequest != null) {
            try {
                audioManager.abandonAudioFocusRequest(focusRequest);
            } catch (Exception ignored) {
            }
            focusRequest = null;
        }
    }

    private void speakLocal(String text) {
        utteranceId = "kw-reply-" + UUID.randomUUID();
        if (tts.speak(text, TextToSpeech.QUEUE_FLUSH, null, utteranceId) == TextToSpeech.ERROR)
            finishPlayback(playbackEpoch, "系统语音播报不可用");
    }

    private void ensureTtsAndSpeak(String text) {
        if (ttsReady && tts != null) {
            speakLocal(text);
            return;
        }
        pendingTtsText = text;
        if (tts == null) {
            tts = new TextToSpeech(appContext, status -> main.post(() -> {
                if (destroyed) return;
                if (status == TextToSpeech.SUCCESS && tts != null) {
                    int lang = tts.setLanguage(Locale.CHINA);
                    if (lang == TextToSpeech.LANG_MISSING_DATA || lang == TextToSpeech.LANG_NOT_SUPPORTED) {
                        tts.setLanguage(Locale.getDefault());
                    }
                    tts.setOnUtteranceProgressListener(new UtteranceProgressListener() {
                        @Override public void onStart(String utteranceId) {}
                        @Override public void onDone(String id) {
                            main.post(() -> {
                                if (id != null && id.equals(utteranceId)) finishPlayback(playbackEpoch, "播报完成");
                            });
                        }
                        @Override public void onError(String id) {
                            main.post(() -> {
                                if (id != null && id.equals(utteranceId)) finishPlayback(playbackEpoch, "语音播报中断");
                            });
                        }
                    });
                    ttsReady = true;
                    String queued = pendingTtsText;
                    pendingTtsText = null;
                    if (queued != null && state == State.SPEAKING) {
                        speakLocal(queued);
                    }
                } else {
                    if (pendingTtsText != null) finishPlayback(playbackEpoch, "系统语音播报不可用");
                }
            }));
        }
    }

    private void stopTtsInternal() {
        playbackEpoch++;
        VoiceArbiter.shared().release(VoiceArbiter.Mode.REPLY_PLAYBACK, arbiterOwnerId);
        utteranceId = null;
        pendingTtsText = null;
        if (narrator != null) {
            if (narrator == audible) setAudible(null);
            narrator.stop();
            narrator = null;
        }
        if (tts != null) {
            try {
                tts.stop();
            } catch (Exception ignored) {
            }
        }
    }

    private void registerReceivers() {
        if (receiversRegistered) return;
        IntentFilter filter = new IntentFilter();
        filter.addAction(AudioManager.ACTION_AUDIO_BECOMING_NOISY);
        filter.addAction(Intent.ACTION_SCREEN_OFF);
        if (Build.VERSION.SDK_INT >= 33) {
            appContext.registerReceiver(systemReceiver, filter, Context.RECEIVER_NOT_EXPORTED);
        } else {
            appContext.registerReceiver(systemReceiver, filter);
        }
        if (Build.VERSION.SDK_INT >= 31 && audioManager != null && modeChangedListener == null) {
            AudioManager.OnModeChangedListener ml = mode -> {
                if (!destroyed && (mode == AudioManager.MODE_IN_CALL
                        || mode == AudioManager.MODE_IN_COMMUNICATION
                        || mode == AudioManager.MODE_RINGTONE)) {
                    main.post(() -> pauseByInterruption("检测到通话进行中，已暂停收音（挂断后需手动恢复）"));
                }
            };
            try {
                audioManager.addOnModeChangedListener(appContext.getMainExecutor(), ml);
                modeChangedListener = ml;
            } catch (RuntimeException ignored) {
            }
        }
        receiversRegistered = true;
    }

    private void unregisterReceivers() {
        if (!receiversRegistered) return;
        try {
            appContext.unregisterReceiver(systemReceiver);
        } catch (IllegalArgumentException ignored) {
        }
        if (Build.VERSION.SDK_INT >= 31 && audioManager != null && modeChangedListener instanceof AudioManager.OnModeChangedListener) {
            try {
                audioManager.removeOnModeChangedListener((AudioManager.OnModeChangedListener) modeChangedListener);
            } catch (RuntimeException ignored) {
            }
            modeChangedListener = null;
        }
        receiversRegistered = false;
    }

    private void transition(State next, String message) {
        transition(next, message, false);
    }

    private void transition(State next, String message, boolean completedSingle) {
        if (next != State.LISTENING && !completedSingle) dictationEpoch = -1;
        state = next;
        if (next == State.IDLE || next == State.PAUSED || next == State.UNAVAILABLE) {
            VoiceArbiter.shared().release(VoiceArbiter.Mode.DICTATION, arbiterOwnerId);
        }
        listener.onStateChanged(next, message == null ? "" : message);
    }

    private static String bestResult(Bundle bundle) {
        if (bundle == null) return "";
        ArrayList<String> matches = bundle.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION);
        if (matches == null || matches.isEmpty()) return "";
        String first = matches.get(0);
        return first == null ? "" : first.trim();
    }

    private static String sanitizeForSpeech(String raw) {
        String stripped = raw
                .replaceAll("```[\\s\\S]*?```", " 代码片段已略 ")
                .replaceAll("`([^`]+)`", "$1")
                .replaceAll("\\s+", " ")
                .trim();
        if (stripped.length() > 180) {
            return stripped.substring(0, 179) + "…";
        }
        return stripped;
    }

    private static String errorMessage(int error) {
        switch (error) {
            case SpeechRecognizer.ERROR_INSUFFICIENT_PERMISSIONS:
                return "麦克风权限被拒绝，请在系统设置中重新授予";
            case SpeechRecognizer.ERROR_AUDIO:
                return "麦克风音频采集异常，请确认未被其他应用占用";
            case SpeechRecognizer.ERROR_NETWORK:
            case SpeechRecognizer.ERROR_NETWORK_TIMEOUT:
                return "语音识别服务网络超时，可重试或使用离线输入法听写";
            case SpeechRecognizer.ERROR_RECOGNIZER_BUSY:
                return "语音识别服务正忙，请稍后重试";
            default:
                return "语音识别已暂停（错误码 " + error + "），轻点「开始说话」重试";
        }
    }
}
