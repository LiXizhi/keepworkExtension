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
    private boolean receiversRegistered;
    private Object modeChangedListener; // AudioManager.OnModeChangedListener on API 31+

    private State state = State.IDLE;
    private boolean continuousMode = true;
    private boolean pausedForAutoSend;
    private boolean preferOnDevice;
    private int consecutiveSilence;
    private int transientRetryCount;
    private int generation;
    private String latestPartial = "";
    private boolean destroyed;

    private final Runnable restartTask = this::beginRecognitionCycle;

    // AudioFocus is requested ONLY for local TTS playback, never during SpeechRecognizer capture.
    // External RecognitionService processes (e.g. GoogleTTSRecognitionService) request their own
    // transient focus when opening the microphone; holding EXCLUSIVE focus ourselves causes an
    // immediate self-inflicted AUDIOFOCUS_LOSS_TRANSIENT loop.
    private final AudioManager.OnAudioFocusChangeListener focusListener = focusChange -> {
        if (destroyed || state != State.SPEAKING) return;
        if (focusChange == AudioManager.AUDIOFOCUS_LOSS
                || focusChange == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT) {
            main.post(() -> {
                if (state == State.SPEAKING) {
                    stopTtsInternal();
                    abandonAudioFocus();
                    transition(State.IDLE, "语音播报已被其他音频打断");
                }
            });
        }
    };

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
        if (appContext.checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            transition(State.PAUSED, "需要麦克风权限才能使用连续语音输入");
            return false;
        }
        if (!isSpeechServiceAvailable()) {
            transition(State.UNAVAILABLE, "当前设备未安装系统语音识别服务，可直接编辑下方草稿或使用输入法听写");
            return false;
        }
        stopTtsInternal();
        abandonAudioFocus();
        if (isInCallAudioMode()) {
            transition(State.PAUSED, "当前正在通话中，挂断后轻点「继续说话」");
            return false;
        }
        VoiceArbiter.Result arbitration = VoiceArbiter.shared().acquireDictation(
                arbiterOwnerId,
                false,
                () -> main.post(() -> stopByUser("已切换至实时语音通话，连续听写已释放麦克风"))
        );
        if (arbitration == VoiceArbiter.Result.BLOCKED_BY_REALTIME_CALL) {
            transition(State.PAUSED, "实时语音通话进行中，请先挂断通话后再开启连续听写");
            return false;
        }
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
        abandonAudioFocus();
        VoiceArbiter.shared().release(VoiceArbiter.Mode.DICTATION, arbiterOwnerId);
        listener.onPartialTranscript("");
        listener.onLevelChanged(0f);
        transition(State.IDLE, statusText == null ? "已停止收音" : statusText);
    }

    /** Pauses immediately on Activity onStop / backgrounding. Never auto-resumes. */
    void pauseForBackground() {
        if (destroyed) return;
        if (state == State.LISTENING || state == State.SPEAKING) {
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

    /** Speaks a short summary reply via system TTS while pausing capture to prevent echo. */
    void speakReply(String text) {
        if (destroyed || text == null || text.trim().isEmpty()) return;
        String clean = sanitizeForSpeech(text);
        if (clean.isEmpty()) return;
        generation++;
        main.removeCallbacks(restartTask);
        teardownRecognizer();
        stopTtsInternal();
        abandonAudioFocus();
        listener.onPartialTranscript("");
        listener.onLevelChanged(0f);
        transition(State.SPEAKING, "正在播报回复…（轻点「开始说话」可随时打断）");
        requestAudioFocus();
        ensureTtsAndSpeak(clean);
    }

    void stopSpeaking() {
        if (destroyed) return;
        stopTtsInternal();
        if (state == State.SPEAKING) {
            transition(State.IDLE, "已停止播报");
        }
    }

    void destroy() {
        if (destroyed) return;
        destroyed = true;
        generation++;
        main.removeCallbacks(restartTask);
        teardownRecognizer();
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
        if (destroyed || (state != State.LISTENING && state != State.SPEAKING)) return;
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
                    if (text.isEmpty()) text = fallbackPartial;
                    if (!text.isEmpty()) {
                        consecutiveSilence = 0;
                        transientRetryCount = 0;
                        listener.onFinalUtterance(text);
                    }
                    if (state != State.LISTENING || pausedForAutoSend) return;
                    if (continuousMode) {
                        scheduleRestart(CONTINUOUS_RESTART_DELAY_MS);
                    } else {
                        transition(State.IDLE, "识别完成，可继续说话或发送");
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
                        consecutiveSilence = 0;
                        transientRetryCount = 0;
                        listener.onFinalUtterance(rescued);
                        if (state != State.LISTENING || pausedForAutoSend) return;
                        if (continuousMode) {
                            scheduleRestart(CONTINUOUS_RESTART_DELAY_MS);
                        } else {
                            transition(State.IDLE, "识别完成，可继续说话或发送");
                        }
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
            try {
                recognizer.cancel();
                recognizer.destroy();
            } catch (Exception ignored) {
            }
            recognizer = null;
        }
    }

    private boolean requestAudioFocus() {
        if (audioManager == null) return true;
        abandonAudioFocus();
        AudioAttributes attrs = new AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_ASSISTANT)
                .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                .build();
        focusRequest = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT_EXCLUSIVE)
                .setAudioAttributes(attrs)
                .setOnAudioFocusChangeListener(focusListener, main)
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

    private void ensureTtsAndSpeak(String text) {
        if (ttsReady && tts != null) {
            tts.speak(text, TextToSpeech.QUEUE_FLUSH, null, "kw-reply-" + UUID.randomUUID());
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
                        @Override public void onDone(String utteranceId) {
                            main.post(() -> {
                                abandonAudioFocus();
                                if (!destroyed && state == State.SPEAKING) {
                                    transition(State.IDLE, "播报完成，轻点「开始说话」继续对话");
                                }
                            });
                        }
                        @Override public void onError(String utteranceId) {
                            main.post(() -> {
                                abandonAudioFocus();
                                if (!destroyed && state == State.SPEAKING) {
                                    transition(State.IDLE, "语音播报中断");
                                }
                            });
                        }
                    });
                    ttsReady = true;
                    String queued = pendingTtsText;
                    pendingTtsText = null;
                    if (queued != null && state == State.SPEAKING) {
                        tts.speak(queued, TextToSpeech.QUEUE_FLUSH, null, "kw-reply-" + UUID.randomUUID());
                    }
                } else {
                    pendingTtsText = null;
                    if (state == State.SPEAKING) transition(State.IDLE, "系统语音播报不可用");
                }
            }));
        }
    }

    private void stopTtsInternal() {
        pendingTtsText = null;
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
        state = next;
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
