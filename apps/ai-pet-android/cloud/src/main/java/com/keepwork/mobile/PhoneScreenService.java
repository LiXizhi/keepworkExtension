package com.keepwork.mobile;

import android.app.Activity;
import android.app.KeyguardManager;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.ServiceInfo;
import android.content.res.Configuration;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.PixelFormat;
import android.graphics.SurfaceTexture;
import android.graphics.Typeface;
import android.hardware.display.DisplayManager;
import android.hardware.display.VirtualDisplay;
import android.media.Image;
import android.media.ImageReader;
import android.media.projection.MediaProjection;
import android.media.projection.MediaProjectionManager;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.PowerManager;
import android.os.SystemClock;
import android.util.DisplayMetrics;
import android.view.Surface;
import android.widget.Toast;
import org.json.JSONArray;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.nio.ByteBuffer;
import java.util.UUID;
import java.util.concurrent.atomic.AtomicReference;
import java.util.function.BiConsumer;
import java.util.function.Consumer;

/**
 * One user-approved projection per conversation. No image reader between samples.
 * Projection and request lifetimes are serialized on main. JPEG and HTTP run off main.
 */
public final class PhoneScreenService extends Service {
    private static final String CHANNEL = "baifan_phone_screen", STOP = "com.keepwork.mobile.screen.STOP";
    private static final int NOTIFICATION = 4202;
    private static volatile PhoneScreenService current;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final String id = UUID.randomUUID().toString();
    private CompanionSession session;
    private String owner;
    private long ownerEpoch, expires;
    private final PhoneScreenFrames frames = new PhoneScreenFrames();
    private boolean sampling;
    private boolean awaitingVoiceTool;
    private boolean waitingForVoiceFrame;
    private BiConsumer<byte[], VideoSample> waiting;
    // Only an explicit video question or a confirmed static button lookup.
    // Neither periodic samples nor the verification frame carry a question.
    private String sampleQuestion;
    private MediaProjection projection;
    private VirtualDisplay display;
    private int width, height;
    private boolean registered;
    private volatile boolean visible = true;
    private volatile long contentEpoch;
    private ImageReader reader;
    private SurfaceTexture visibilityTexture;
    private Surface visibilitySurface;
    private final Runnable detachVisibility = this::releaseVisibilitySurface;
    // At most one encoder per grant, including a worker still queued after a timeout.
    private boolean encoding;
    private final AtomicReference<EncoderInput> queued = new AtomicReference<>();
    // A pending main-thread callback must not keep a JPEG alive after release removes it.
    private final AtomicReference<byte[]> encoded = new AtomicReference<>();

    private static final class EncoderInput implements AutoCloseable {
        final ImageReader source;
        final Image image;
        EncoderInput(ImageReader source, Image image) {
            this.source = source;
            this.image = image;
        }
        @Override public void close() {
            try { image.close(); } finally { source.close(); }
        }
    }
    private volatile boolean uploadWorkerQueued;
    private PhoneScreenFrames.Upload queuedUpload;
    private volatile CompanionTextClient pending;
    private Consumer<String> callback;

    static PhoneScreenService active() { return current; }
    boolean awaitingVideoFrame() {
        return waitingForVoiceFrame && sampleQuestion != null && pending != null && pending.videoFrame();
    }
    // The character only needs the state of the request, never its pixels or text.
    private boolean localProof;
    boolean reviewing() { return pending != null && !localProof && visible && allowed(); }
    boolean contentVisible() { return visible; }
    boolean awaitingVoiceTool() { return awaitingVoiceTool; }

    void voiceToolReady() {
        if (!awaitingVoiceTool || !allowed()) return;
        awaitingVoiceTool = false;
        session.publish();
        Toast.makeText(this, "语音看屏已就绪，请在共享的应用里提问", Toast.LENGTH_SHORT).show();
    }
    long contentEpoch() { return contentEpoch; }
    boolean canReport(long epoch) { return visible && allowed() && epoch == contentEpoch; }
    boolean canReportVoice(long epoch, String call, CompanionSession.VoiceLogin login,
                           RelayStore.HostProfile callHost) {
        return this == current && visible && epoch == contentEpoch
                && session.currentVoiceSelection(ownerEpoch, owner, call, login, callHost)
                && SystemClock.elapsedRealtime() < expires && unlocked();
    }
    static void stopSharing() { if (current != null) current.end(); }

    private final BroadcastReceiver lock = new BroadcastReceiver() {
        @Override public void onReceive(Context c, Intent intent) { end(); }
    };
    private final MediaProjection.Callback events = new MediaProjection.Callback() {
        @Override public void onStop() { end(); }
        @Override public void onCapturedContentResize(int w, int h) { resize(w, h); }
        @Override public void onCapturedContentVisibilityChanged(boolean shown) {
            if (current != PhoneScreenService.this || visible == shown) return;
            visible = shown;
            if (!shown) {
                invalidateFrame();
            } else if (visibilitySurface != null || waitingForVoiceFrame) {
                // This was a sampling tick spent waiting for Android to report visibility.
                main.removeCallbacks(visibilityDeadline);
                releaseVisibilitySurface();
                main.removeCallbacks(tick);
                if (sampling) main.post(tick);
            }
            session.publish();
        }
    };

    private void foreground() {
        getSystemService(NotificationManager.class).createNotificationChannel(
                new NotificationChannel(CHANNEL, "手机屏幕共享", NotificationManager.IMPORTANCE_LOW));
        PendingIntent stop = PendingIntent.getService(this, 4,
                new Intent(this, PhoneScreenService.class).setAction(STOP)
                        .setData(android.net.Uri.fromParts("kw-screen", id, null)),
                PendingIntent.FLAG_IMMUTABLE);
        Notification.Builder b = new Notification.Builder(this, CHANNEL)
                .setSmallIcon(android.R.drawable.ic_menu_view)
                .setContentTitle(BuildConfig.BRAND_DISPLAY_NAME + " · 正在共享手机屏幕")
                .setContentText("提问时会发送当前画面，点此停止共享")
                .setContentIntent(stop).setOngoing(true)
                .addAction(new Notification.Action.Builder(0, "停止共享", stop).build());
        if (Build.VERSION.SDK_INT >= 31) b.setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_IMMEDIATE);
        if (Build.VERSION.SDK_INT >= 29)
            startForeground(NOTIFICATION, b.build(), ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION);
        else startForeground(NOTIFICATION, b.build());
    }

    @Override public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent == null || STOP.equals(intent.getAction())) {
            if (current == null || (intent != null && intent.getData() != null
                    && id.equals(intent.getData().getSchemeSpecificPart()))) end();
            return START_NOT_STICKY;
        }
        if (current != null) return START_NOT_STICKY;
        try {
            foreground();
            session = CompanionSession.current();
            owner = intent.getStringExtra("owner");
            ownerEpoch = intent.getLongExtra("epoch", -1);
            String call = intent.getStringExtra("voice");
            Intent grant = intent.getParcelableExtra("grant");
            if (session == null || grant == null || !unlocked()
                    || !session.acceptsScreenRequest(ownerEpoch, owner, call))
                throw new IllegalStateException();
            IntentFilter off = new IntentFilter(Intent.ACTION_SCREEN_OFF);
            if (Build.VERSION.SDK_INT >= 33) registerReceiver(lock, off, Context.RECEIVER_NOT_EXPORTED);
            else registerReceiver(lock, off);
            registered = true;
            projection = getSystemService(MediaProjectionManager.class).getMediaProjection(Activity.RESULT_OK, grant);
            projection.registerCallback(events, main);
            DisplayMetrics metrics = getResources().getDisplayMetrics();
            resize(metrics.widthPixels, metrics.heightPixels);
            display = projection.createVirtualDisplay("PhoneScreen", width, height, metrics.densityDpi,
                    DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR, null, null, main);
            if (display == null) throw new IllegalStateException();
            expires = SystemClock.elapsedRealtime() + 600_000L;
            current = this;
            main.postDelayed(this::end, 600_000L);
            awaitingVoiceTool = !call.isEmpty();
            if (awaitingVoiceTool) {
                if (!VoiceSessionService.attachScreen(call, this)) throw new IllegalStateException();
                main.postDelayed(() -> {
                    if (current == this && awaitingVoiceTool)
                        Toast.makeText(this, "语音服务尚未确认看屏。若无法识别，请挂断后先共享再开麦。",
                                Toast.LENGTH_LONG).show();
                }, 8000L);
            } else {
                Toast.makeText(this, "已共享手机屏幕，可用悬浮窗提问", Toast.LENGTH_SHORT).show();
            }
            session.screenGranted();
            session.publish();
            if (!call.isEmpty()) session.net.execute(VideoSample::warm);
        } catch (RuntimeException denied) {
            end();
            Toast.makeText(this, "无法共享屏幕，请在应用内重新授权", Toast.LENGTH_LONG).show();
        }
        return START_NOT_STICKY;
    }

    @Override public IBinder onBind(Intent intent) { return null; }
    @Override public void onDestroy() { release(); super.onDestroy(); }

    @Override public void onConfigurationChanged(Configuration config) {
        super.onConfigurationChanged(config);
        if (Build.VERSION.SDK_INT < 34) {
            DisplayMetrics metrics = getResources().getDisplayMetrics();
            resize(metrics.widthPixels, metrics.heightPixels);
        }
    }

    private void resize(int w, int h) {
        if (w < 1 || h < 1) return;
        float scale = Math.min(1f, 1280f / Math.max(w, h));
        int x = Math.max(1, Math.round(w * scale)), y = Math.max(1, Math.round(h * scale));
        if (x == width && y == height) return;
        width = x;
        height = y;
        if (display != null) {
            invalidateFrame();
            try { display.resize(width, height, getResources().getConfiguration().densityDpi); }
            catch (RuntimeException unavailable) { end(); }
        }
    }

    private boolean unlocked() {
        KeyguardManager keyguard = getSystemService(KeyguardManager.class);
        PowerManager power = getSystemService(PowerManager.class);
        return power != null && power.isInteractive() && keyguard != null && !keyguard.isKeyguardLocked();
    }

    boolean allowed() {
        return this == current && SystemClock.elapsedRealtime() < expires && unlocked()
                && session.currentSelection(ownerEpoch, owner);
    }

    private void end() { release(); stopSelf(); }

    private void release() {
        boolean notify = this == current;
        if (notify) current = null;
        if (notify) VoiceSessionService.detachScreen(this);
        awaitingVoiceTool = false;
        main.removeCallbacksAndMessages(null);
        sampling = false;
        invalidateFrame();
        if (registered) { registered = false; unregisterReceiver(lock); }
        if (display != null) {
            try { display.release(); } catch (RuntimeException ignored) {}
            display = null;
        }
        if (projection != null) {
            projection.unregisterCallback(events);
            try { projection.stop(); } catch (RuntimeException ignored) {}
            projection = null;
        }
        if (notify) {
            session.publish();
            Toast.makeText(this, "手机屏幕共享已停止", Toast.LENGTH_SHORT).show();
        }
        stopForeground(STOP_FOREGROUND_REMOVE);
    }

    // Only a ready, unmuted call samples. Idle projection and text-only chat have no sampler.
    void setSampling(boolean enabled) {
        if (sampling == enabled || current != this) return;
        sampling = enabled;
        if (enabled) main.post(tick);
        else {
            main.removeCallbacks(tick);
            invalidateFrame();
        }
    }

    private final Runnable tick = new Runnable() {
        @Override public void run() {
            if (!sampling || current != PhoneScreenService.this) return;
            if (!allowed()) { end(); return; }
            // Taking a sample is independent of waiting for a previous cloud answer.
            if (!encoding && !uploadWorkerQueued && !frames.capturing()) {
                if (visible) capture();
                else requestVisibilityUpdate();
            }
            if (sampling) main.postDelayed(this, PhoneScreenFrames.PERIOD_MS);
        }
    };

    private final Runnable timeout = () -> {
        CompanionTextClient request = pending;
        if (BuildConfig.DEBUG && request != null && request.videoFrame())
            android.util.Log.d("PetScreen", "video-timeout-" + (waitingForVoiceFrame ? "frame"
                    : uploadWorkerQueued ? "queue" : request.progress()));
        cancel(request);
    };
    private final Runnable visibilityDeadline = () -> {
        if (waitingForVoiceFrame && !visible) cancel(pending);
    };
    private final Runnable frameDeadline = this::discardSample;
    private final Runnable uploadDeadline = () -> {
        if (queuedUpload != null && queuedUpload.discard()) cancel(pending);
    };

    // Some Android task projections stop dispatching visibility changes while
    // the virtual display has no surface. Briefly attach an unconsumed sink to the
    // same grant. Never read pixels or mark the app visible ourselves.
    private void requestVisibilityUpdate() {
        if (display == null || visibilitySurface != null || (pending != null && !waitingForVoiceFrame)) return;
        try {
            visibilityTexture = new SurfaceTexture(false);
            visibilityTexture.setDefaultBufferSize(1, 1);
            visibilitySurface = new Surface(visibilityTexture);
            main.postDelayed(detachVisibility, 750L);
            display.setSurface(visibilitySurface);
        } catch (RuntimeException unavailable) {
            releaseVisibilitySurface();
        }
    }

    private void releaseVisibilitySurface() {
        main.removeCallbacks(detachVisibility);
        if (visibilitySurface != null) {
            try { display.setSurface(null); } catch (RuntimeException ignored) {}
            visibilitySurface.release();
            visibilitySurface = null;
        }
        if (visibilityTexture != null) {
            visibilityTexture.release();
            visibilityTexture = null;
        }
    }

    private void invalidateFrame() {
        ++contentEpoch;
        VoiceSessionService.screenInvalidated(this);
        releaseVisibilitySurface();
        discardSample();
        cancel(pending);
    }

    // A failed or expired background sample cannot cancel a submitted question.
    private void discardSample() {
        main.removeCallbacks(frameDeadline);
        frames.clear();
        // Revocation and the worker race for ownership. Only the winner can access the image.
        EncoderInput unused = queued.getAndSet(null);
        if (unused != null) unused.close();
        PhoneScreenFrames.erase(encoded.getAndSet(null));
        if (reader != null) {
            try { display.setSurface(null); } catch (RuntimeException ignored) {}
            reader.close();
            reader = null;
        }
        if (waiting != null) cancel(pending);
    }

    void cancel(CompanionTextClient request) {
        if (request == null || request != pending) return;
        request.cancel();
        finish(request, "");
    }

    private void finish(CompanionTextClient request, String answer) {
        if (request != pending) return;
        boolean publish = !localProof;
        localProof = false;
        pending = null;
        sampleQuestion = null;
        waitingForVoiceFrame = false;
        main.removeCallbacks(timeout);
        main.removeCallbacks(visibilityDeadline);
        main.removeCallbacks(uploadDeadline);
        if (queuedUpload != null) {
            queuedUpload.discard();
            queuedUpload = null;
        }
        if (waiting != null) {
            waiting = null;
            discardSample();
        }
        Consumer<String> done = callback;
        callback = null;
        // Local comparison returns only a boolean synchronously to publish(),
        // which checks the target and the content epoch again before use.
        boolean accepted = !answer.isEmpty() && visible && (!publish || allowed());
        // Arm before the callback: a local answer can synchronously publish
        // its playback state, which also satisfies the pending redraw.
        boolean defer = accepted && publish && request.videoFrame() && current == this;
        if (defer) session.scheduleVideoRefresh(120L);
        done.accept(accepted ? answer : "");
        if (!defer && publish && current == this) session.publish();
    }

    void ask(CompanionTextClient request, String token, String instructions, JSONArray history,
             String question, Consumer<String> done) {
        ask(request, token, instructions, history, question, done, false, null, false);
    }

    void askVoice(CompanionTextClient request, String token, String instructions,
                  String question, Proof proof, Consumer<String> done) {
        String prompt = request.videoFrame() ? instructions
                : instructions + "只报告回答所需的事实，优先用一句话，保留相关文字和数字，不加开场白。";
        ask(request, token, prompt, new JSONArray(), question, done, true, proof, false);
    }

    // Hold a per-turn digest only. The second frame is for equality on this
    // device and never enters the network queue. Both draws use identical codecs.
    static final class Proof {
        private byte[] first;
        boolean checkButton, foundButton;
        boolean check(byte[] jpeg, boolean verify) {
            try {
                byte[] value = java.security.MessageDigest.getInstance("SHA-256").digest(jpeg);
                if (!verify) { first = value; return true; }
                boolean same = first != null && java.util.Arrays.equals(first, value);
                PhoneScreenFrames.erase(value);
                return same;
            } catch (java.security.NoSuchAlgorithmException unsupported) {
                return false;
            }
        }
        void clear() {
            PhoneScreenFrames.erase(first);
            first = null;
            checkButton = foundButton = false;
        }
    }

    void confirm(CompanionTextClient request, Proof proof, Consumer<Boolean> done) {
        if (!sampling || !visible || proof == null) { done.accept(false); return; }
        ask(request, null, "", null, "", result -> done.accept("same".equals(result)), true, proof, true);
    }

    private void ask(CompanionTextClient request, String token, String instructions, JSONArray history,
                     String question, Consumer<String> done, boolean voice, Proof proof, boolean local) {
        boolean nextSample = voice && sampling;
        if (pending != null || uploadWorkerQueued || (!visible && !nextSample) || !allowed()) {
            done.accept("");
            return;
        }
        // A valid cache entry can still show the previous page. Retire both it and any
        // pre-question encoder, then advance the next tick to the current question.
        if (nextSample) discardSample();
        waitingForVoiceFrame = nextSample;
        pending = request;
        sampleQuestion = nextSample && !local && (request.videoFrame() || (proof != null && proof.checkButton))
                ? question : null;
        localProof = local;
        callback = done;
        // A private frame comparison should not restart the reading animation
        // or rebuild the overlay ahead of the frame callback.
        if (!local) {
            // Let the video surface receive its single frame before a potentially
            // expensive overlay refresh. Fast completions publish in finish().
            if (request.videoFrame()) session.scheduleVideoRefresh(450L);
            else main.post(() -> { if (pending == request) session.publish(); });
        }
        main.postDelayed(timeout, request.videoFrame() ? 8_500L : 25_000L);
        waiting = (jpeg, video) -> {
            waiting = null;
            waitingForVoiceFrame = false;
            main.removeCallbacks(frameDeadline);
            if (video != null && !video.fact.isEmpty() && video.owner == request
                    && request.videoFrame() && !local && pending == request) {
                // The encoder consumed a live serial. finish() checks the
                // current visibility and grant before publishing the answer.
                PhoneScreenFrames.erase(jpeg);
                if (SystemClock.elapsedRealtime() < frames.expiresAt()) {
                    if (BuildConfig.DEBUG) android.util.Log.d("PetScreen", video.personCrop
                            ? "video-pose-local" : video.windowCrop ? "video-scene-local"
                            : video.labelRead ? "video-label-local" : "video-button-local");
                    finish(request, video.fact);
                } else cancel(request);
                return;
            }
            if (jpeg == null || !visible || !allowed()) {
                PhoneScreenFrames.erase(jpeg);
                cancel(request);
                return;
            }
            if (local) {
                boolean same = proof != null && proof.check(jpeg, true);
                PhoneScreenFrames.erase(jpeg);
                finish(request, same ? "same" : "");
                return;
            }
            if (proof != null && !proof.check(jpeg, false)) {
                PhoneScreenFrames.erase(jpeg);
                cancel(request);
                return;
            }
            // Keep the ordinary full-frame digest. No upload is needed for a
            // unique control, but ScreenRead must still confirm a second frame.
            if (video != null && video.owner == request && !request.videoFrame()
                    && proof != null && proof.checkButton && !video.staticColor.isEmpty()) {
                PhoneScreenFrames.erase(jpeg);
                if (SystemClock.elapsedRealtime() >= frames.expiresAt()) { cancel(request); return; }
                proof.foundButton = true;
                finish(request, video.staticColor);
                return;
            }
            boolean crop = video != null && video.labelCrop && request.videoFrame() && video.owner == request;
            if (BuildConfig.DEBUG && crop) android.util.Log.d("PetScreen", "video-button-crop");
            boolean window = video != null && video.windowCrop && request.videoFrame() && video.owner == request;
            boolean band = video != null && video.personCrop && request.videoFrame() && video.owner == request;
            String candidate = band && question.equals(video.question) ? video.poseCandidate : "";
            String veto = band && question.equals(video.question) ? video.poseVeto : "";
            boolean verify = !candidate.isEmpty();
            String observation = voice && request.videoFrame() && !verify
                    ? VideoCommentary.observationQuestion(question) : "";
            String prompt = verify ? VideoQuestion.FIGURE_CHECK
                    : crop ? instructions + "图片已裁至所问位置，只读裁剪图中央按钮上的英文。"
                    : window ? instructions + VideoQuestion.regionHint(question)
                    : band ? instructions + "图片已裁至所问区域，检查整张裁图，无需再次分上下半幅。"
                            + "如果该处没有明确的人物或目标不唯一，只答看不清。"
                    : instructions;
            PhoneScreenFrames.Upload upload = new PhoneScreenFrames.Upload(jpeg, frames.expiresAt());
            queuedUpload = upload;
            main.postDelayed(uploadDeadline, Math.max(0L, upload.deadline - SystemClock.elapsedRealtime()));
            uploadWorkerQueued = true;
            try {
                session.net.execute(() -> {
                    byte[] owned = upload.claim(SystemClock.elapsedRealtime());
                    uploadWorkerQueued = false;
                    String reply = "";
                    try {
                        if (owned != null) {
                            java.util.function.BooleanSupplier active = () -> pending == request
                                    && SystemClock.elapsedRealtime() < upload.deadline && visible && allowed();
                            if (verify) {
                                // Resolve evidence in this one request, before tools or speech see it.
                                String evidence = request.verifyScreen(token, prompt, history,
                                        "核对裁图中的角色数量、全身可见性、腿部和支撑情况。", owned, active);
                                reply = VideoQuestion.verifiedPose(question, candidate, evidence);
                                if (BuildConfig.DEBUG) android.util.Log.d("PetScreen", reply.isEmpty()
                                        ? "video-pose-unconfirmed" : "video-pose-confirmed");
                                if (reply.isEmpty()) reply = "看不清";
                            } else {
                                reply = request.askScreen(token, prompt, history,
                                        observation.isEmpty() ? question : observation, owned, active);
                                if (BuildConfig.DEBUG && !observation.isEmpty())
                                    android.util.Log.d("PetScreen","video-observation-" + VideoCommentary.observationTag(reply));
                                if (!veto.isEmpty() && !VideoQuestion.poseAgrees(question, veto, reply)) {
                                    if (BuildConfig.DEBUG) android.util.Log.d("PetScreen","video-pose-disagreement");
                                    reply = "看不清";
                                }
                            }
                        }
                    } catch (IOException | RuntimeException ignored) {
                        if (BuildConfig.DEBUG && verify) android.util.Log.d("PetScreen","video-pose-check-failed");
                        if (BuildConfig.DEBUG && !observation.isEmpty())
                            android.util.Log.d("PetScreen","video-observation-failed");
                    }
                    finally { PhoneScreenFrames.erase(owned); }
                    String result = reply;
                    main.post(() -> finish(request, result));
                });
            } catch (RuntimeException rejected) {
                uploadWorkerQueued = false;
                cancel(request);
            }
        };
        if (nextSample) {
            // The selected app can already be in front while Android still reports it
            // hidden. Re-check visibility on the same grant for at most one tick.
            // The unconsumed sink only requests the callback. It cannot supply pixels.
            if (!visible) {
                releaseVisibilitySurface();
                main.postDelayed(visibilityDeadline, PhoneScreenFrames.PERIOD_MS);
            }
            // Bound the wait even if a previous worker stalls. capture() resets this
            // deadline to the lifetime of the newly acquired frame.
            main.postDelayed(frameDeadline, PhoneScreenFrames.LIFETIME_MS);
            if (!encoding) {
                // ask() already checked this grant on the same main-thread
                // stack. The image callback performs its own check as usual.
                main.removeCallbacks(tick);
                if (visible) capture();
                else requestVisibilityUpdate();
                if (sampling) main.postDelayed(tick, PhoneScreenFrames.PERIOD_MS);
            }
            return;
        }
        byte[] recent = sampling ? frames.take(SystemClock.elapsedRealtime()) : null;
        if (recent != null) waiting.accept(recent, null);
        else if (!frames.capturing()) capture();
    }

    // No additional repeating sampler. Move the one scheduled tick to now and
    // re-arm the ordinary cadence from there. A draining encoder wakes us once.
    private void sampleQuestionNow() {
        if (!waitingForVoiceFrame || !sampling || waiting == null) return;
        main.removeCallbacks(tick);
        // Called on the main thread. Attach the fresh surface before the
        // next UI render, keeping the single existing sample timer.
        tick.run();
    }

    private void capture() {
        if (encoding) {
            // A timed-out encoder is still draining. Do not enqueue a second image.
            if (waiting != null) cancel(pending);
            return;
        }
        long serial = frames.begin(SystemClock.elapsedRealtime());
        final long started = SystemClock.elapsedRealtime();
        if (serial == 0) return;
        main.removeCallbacks(frameDeadline);
        main.postDelayed(frameDeadline, PhoneScreenFrames.LIFETIME_MS);
        try {
            reader = ImageReader.newInstance(width, height, PixelFormat.RGBA_8888, 2);
            final long allocated = BuildConfig.DEBUG ? SystemClock.elapsedRealtime() : 0;
            // On the same main looper, split synchronous display setup from
            // waiting for a frame and dispatch. No extra surface or frame.
            final long[] attach = BuildConfig.DEBUG && waitingForVoiceFrame && sampleQuestion != null
                    ? new long[2] : null;
            reader.setOnImageAvailableListener(source -> {
                if (source != reader || !frames.owns(serial)) return;
                try {
                    final long delivered = BuildConfig.DEBUG ? SystemClock.elapsedRealtime() : 0;
                    if (!allowed() || !visible) { invalidateFrame(); return; }
                    display.setSurface(null);
                    Image image = source.acquireLatestImage();
                    if (image == null) { discardSample(); return; }
                    reader = null;
                    queued.set(new EncoderInput(source, image));
                    encoding = true;
                    try {
                        // Capture only the serial, never the raw buffers, in the executor queue.
                        final boolean quick = waitingForVoiceFrame;
                        VideoSample video = quick && sampleQuestion != null
                                ? new VideoSample(pending, sampleQuestion, started) : null;
                        if (BuildConfig.DEBUG && video != null) android.util.Log.d("PetScreen",
                                "video-input alloc=" + (allocated-started) + " surface=" + (delivered-allocated)
                                        + " check=" + (video.received-delivered));
                        if (BuildConfig.DEBUG && video != null && attach != null && attach[1] >= attach[0])
                            android.util.Log.d("PetScreen","video-surface setup=" + (attach[0]-allocated)
                                    + " attach=" + (attach[1]-attach[0]) + " callback=" + (delivered-attach[1]));
                        session.net.execute(() -> encodeQueued(serial, quick, video));
                    } catch (RuntimeException rejected) {
                        encoding = false;
                        discardSample();
                    }
                } catch (RuntimeException unavailable) { discardSample(); }
            }, main);
            Surface surface = reader.getSurface();
            if (attach != null) attach[0] = SystemClock.elapsedRealtime();
            display.setSurface(surface);
            if (attach != null) attach[1] = SystemClock.elapsedRealtime();
        } catch (RuntimeException unavailable) { discardSample(); }
    }

    // One encoder job, never a cache of an answer from a previous page.
    private static final class VideoSample {
        private static final java.util.concurrent.atomic.AtomicBoolean warmed =
                new java.util.concurrent.atomic.AtomicBoolean();

        // Initialize local pixel loops and font templates off the critical
        // path. No projection access, question, voice or network request.
        static void warm() {
            if (!warmed.compareAndSet(false, true)) return;
            try {
                int side = 256;
                int[] blank = new int[side*side];
                java.util.Arrays.fill(blank, 0xff000000);
                VideoPose.read(blank, side, 0, 0, side, side);
                VideoButton.warm(blank, side);
                VideoLabel.warm(VideoSample::drawLetter);
            } catch (RuntimeException unavailable) {
                warmed.set(false);
            }
        }

        final CompanionTextClient owner;
        final String question;
        final long started, received;
        String fact = "", staticColor = "", poseCandidate = "", poseVeto = "";
        boolean labelCrop, labelRead, windowCrop, personCrop;
        int buttonWidth, buttonHeight;
        VideoSample(CompanionTextClient owner, String question, long started) {
            this.owner = owner;
            this.question = question;
            this.started = started;
            this.received = SystemClock.elapsedRealtime();
        }

        // Synthetic glyphs only. No captured pixels are passed to Android text rendering.
        private static void drawLetter(char letter, int style, int[] argb) {
            Bitmap tile = Bitmap.createBitmap(64, 64, Bitmap.Config.ARGB_8888);
            try {
                Canvas canvas = new Canvas(tile);
                canvas.drawColor(0xff000000);
                Paint ink = new Paint(Paint.ANTI_ALIAS_FLAG);
                ink.setColor(0xffffffff);
                ink.setTextSize(48f);
                ink.setTypeface(Typeface.create(style == 2 ? "sans-serif-black" : "sans-serif",
                        style == 1 ? Typeface.BOLD : Typeface.NORMAL));
                canvas.drawText(String.valueOf(letter), 8f, 52f, ink);
                tile.getPixels(argb, 0, 64, 0, 0, 64, 64);
            } finally { tile.recycle(); }
        }

        Bitmap prepare(Bitmap source) {
            int w = source.getWidth(), h = source.getHeight();
            int[] pixels = new int[w * h];
            try {
                source.getPixels(pixels, 0, w, 0, 0, w, h);
                if (!owner.videoFrame()) {
                    // Static lookup uses the entire screen with its margins.
                    // Do not set fact: that path intentionally skips JPEG encoding.
                    staticColor = VideoButton.screenColor(question,pixels,w,h);
                    return source;
                }
                VideoBounds bounds = VideoBounds.inspect(pixels, w, h);
                boolean full = bounds.width == w && bounds.height == h;
                boolean label = VideoButton.labelEligible(question);
                if (label || VideoButton.eligible(question)) {
                    // Region coordinates must exclude any verified letterbox margins.
                    int[] visible = full ? pixels : new int[bounds.width * bounds.height];
                    try {
                        if (!full) {
                            for (int row = 0; row < bounds.height; row++)
                                System.arraycopy(pixels, (bounds.y + row) * w + bounds.x,
                                        visible, row * bounds.width, bounds.width);
                        }
                        if (label) {
                            int[] button = new int[4];
                            int[] box = VideoButton.labelCrop(question, visible, bounds.width, bounds.height, button);
                            if (box != null) {
                                buttonWidth = button[2];
                                buttonHeight = button[3];
                                String word = VideoLabel.read(visible, bounds.width, button[0], button[1],
                                        button[2], button[3], VideoSample::drawLetter,
                                        BuildConfig.DEBUG ? reason -> android.util.Log.d("PetScreen",
                                                "video-label-first-" + reason.name().toLowerCase(java.util.Locale.ROOT)) : null);
                                if (!word.isEmpty() && !VideoQuestion.answer(question, word).isEmpty()) {
                                    fact = word;
                                    labelRead = true;
                                    return source;
                                }
                                labelCrop = true;
                                return Bitmap.createBitmap(source, bounds.x + box[0], bounds.y + box[1], box[2], box[3]);
                            }
                        } else {
                            fact = VideoButton.color(question, visible, bounds.width, bounds.height);
                            if (!fact.isEmpty()) return source;
                        }
                    }
                    finally { if (!full) java.util.Arrays.fill(visible, 0); }
                }
                int sceneSide = VideoQuestion.sceneSide(question);
                if (sceneSide != 0) {
                    VideoBounds scene = bounds.sceneWindow(bounds.y > 0 ? bounds : VideoBounds.figure(pixels,w,h),sceneSide);
                    windowCrop = scene != bounds;
                    if (BuildConfig.DEBUG && windowCrop) android.util.Log.d("PetScreen","video-scene-band");
                    if (windowCrop) {
                        String subject = VideoQuestion.figureSubject(question);
                        if (!subject.isEmpty() && VideoPose.hasSubject(pixels,w,scene.x,scene.y,
                                scene.width,scene.height,sceneSide)) {
                            fact = VideoQuestion.answer(question, subject);
                            if (!fact.isEmpty()) return source;
                        }
                    }
                    return full && scene == bounds ? source
                            : Bitmap.createBitmap(source,scene.x,scene.y,scene.width,scene.height);
                }
                int side = VideoQuestion.windowSide(question);
                int direction = side == 0 ? VideoQuestion.motionSide(question) : side;
                VideoBounds band = bounds.window(direction);
                windowCrop = band != bounds && side != 0;
                personCrop = band != bounds && side == 0;
                if (personCrop && VideoQuestion.lineFigure(question)) {
                    // A validated top/bottom margin already passed both
                    // edge checks. The drawing scan only adds fallback cases.
                    VideoBounds player = bounds.y > 0 ? bounds : VideoBounds.figure(pixels,w,h,BuildConfig.DEBUG
                            ? reason -> android.util.Log.d("PetScreen", "video-pose-bars-" + reason)
                            : null);
                    VideoBounds local = player.window(direction);
                    if (BuildConfig.DEBUG) android.util.Log.d("PetScreen", "video-pose-area src=" + w + "x" + h
                            + " band=" + band.height + " local=" + local.y + "+" + local.height);
                    String pose = VideoPose.read(pixels,w,local.x,local.y,local.width,local.height,
                            BuildConfig.DEBUG ? reason -> android.util.Log.d("PetScreen",
                                    "video-pose-miss-" + reason.name().toLowerCase(java.util.Locale.ROOT)) : null,
                            possible -> poseCandidate = possible,
                            BuildConfig.DEBUG ? reason -> android.util.Log.d("PetScreen",
                                    "video-pose-guard-" + reason.name().toLowerCase(java.util.Locale.ROOT)) : null,
                            measured -> poseVeto = measured);
                    if (!pose.isEmpty() && !VideoQuestion.answer(question,pose).isEmpty()) {
                        fact = pose;
                        return source;
                    }
                    band = band.forDrawing(player,direction);
                    if (!poseCandidate.isEmpty() || !poseVeto.isEmpty()) {
                        if (band.coversBand(local)) {
                            band = local;
                            if (BuildConfig.DEBUG) android.util.Log.d("PetScreen",poseCandidate.isEmpty()
                                    ? "video-pose-cross-check" : "video-pose-check");
                        } else poseCandidate = poseVeto = "";
                    }
                    if (BuildConfig.DEBUG) android.util.Log.d("PetScreen", "video-pose-upload height=" + band.height);
                }
                return full && band == bounds ? source
                        : Bitmap.createBitmap(source, band.x, band.y, band.width, band.height);
            } finally {
                java.util.Arrays.fill(pixels, 0);
            }
        }
    }

    private void encodeQueued(long serial, boolean quick, VideoSample video) {
        byte[] bytes = null;
        try (EncoderInput input = queued.getAndSet(null)) {
            if (input != null) bytes = encode(input.image, quick, video);
        } catch (RuntimeException ignored) {
            if (video != null) video.fact = "";
        }
        encoded.set(bytes);
        long encodedAt = SystemClock.elapsedRealtime();
        if (current != this) {
            PhoneScreenFrames.erase(encoded.getAndSet(null));
            return;
        }
        main.post(() -> {
            encoding = false;
            long now = SystemClock.elapsedRealtime();
            if (BuildConfig.DEBUG && video != null && frames.owns(serial) && video.owner == pending)
                android.util.Log.d("PetScreen", "video-frame acquire=" + (video.received - video.started)
                        + " encode=" + (encodedAt - video.received) + " dispatch=" + (now - encodedAt)
                        + " label=" + video.buttonWidth + "x" + video.buttonHeight
                        + " band=" + (video.personCrop || video.windowCrop ? 1 : 0));
            if (video != null && !video.fact.isEmpty()) {
                PhoneScreenFrames.erase(encoded.getAndSet(null));
                if (!frames.owns(serial)) {
                    sampleQuestionNow();
                    return;
                }
                boolean fresh = frames.completeLocal(serial, now);
                if (waiting != null && video.owner == pending) waiting.accept(null, fresh ? video : null);
                return;
            }
            if (!frames.complete(serial, now, encoded.getAndSet(null))) {
                sampleQuestionNow();
                return;
            }
            // The waiting callback checks visibility and authorization
            // synchronously before comparing or transferring any frame.
            if (waiting != null) {
                byte[] jpeg = frames.take(now);
                waiting.accept(jpeg, jpeg != null && video != null && video.owner == pending ? video : null);
            } else if (!visible || !allowed()) invalidateFrame();
        });
    }

    private static final class JpegBuffer extends ByteArrayOutputStream {
        void erase() { PhoneScreenFrames.erase(buf); }
    }

    private static byte[] encode(Image frame, boolean quick, VideoSample video) {
        Image.Plane plane = frame.getPlanes()[0];
        int w = frame.getWidth(), h = frame.getHeight(), stride = plane.getRowStride();
        if (plane.getPixelStride() != 4 || stride < w * 4) return null;
        ByteBuffer source = plane.getBuffer();
        ByteBuffer pixels = stride == w * 4 ? null : ByteBuffer.allocate(w * h * 4);
        Bitmap bitmap = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888);
        JpegBuffer bytes = new JpegBuffer();
        try {
            if (pixels == null) {
                bitmap.copyPixelsFromBuffer(source);
            } else {
                for (int y = 0; y < h; y++) {
                    source.limit(y * stride + w * 4);
                    source.position(y * stride);
                    pixels.put(source);
                }
                pixels.rewind();
                bitmap.copyPixelsFromBuffer(pixels);
            }
            // A protected or hidden surface may be blank. Never substitute an earlier screenshot.
            // Ignore near-black quantization noise and isolated bright specks.
            int hits = 0;
            for (int y = h / 8; y < h * 7 / 8 && hits < 2; y += 12)
                for (int x = w / 8; x < w * 7 / 8; x += 12) {
                    int rgb = bitmap.getPixel(x, y);
                    if (Math.max((rgb >> 16) & 255, Math.max((rgb >> 8) & 255, rgb & 255)) > 4 && ++hits >= 2) break;
                }
            if (hits < 2) return null;
            if (video != null) {
                Bitmap picture = video.prepare(bitmap);
                if (!video.fact.isEmpty()) return null;
                if (picture != bitmap) {
                    bitmap.recycle();
                    bitmap = picture;
                    w = picture.getWidth();
                    h = picture.getHeight();
                }
            }
            boolean broad = video != null && (video.windowCrop || VideoQuestion.overview(video.question)
                    || VideoQuestion.motion(video.question));
            // A person in a narrow region can occupy very few pixels. Preserve
            // outlines and hands in that one crop without sending a second frame.
            boolean person = video != null && video.personCrop;
            int limit = person ? 640 : broad ? (video.windowCrop ? 512 : 448) : 896;
            if (quick && Math.max(w, h) > limit && (broad || !fineDetail(bitmap))) {
                // Keep dense text at capture resolution. Sparse screens need fewer
                // bytes on a weak uplink. Never re-use or send both encodings.
                float scale = (float) limit / Math.max(w, h);
                Bitmap small = Bitmap.createScaledBitmap(bitmap, Math.max(1, Math.round(w * scale)),
                        Math.max(1, Math.round(h * scale)), true);
                try {
                    if (small.compress(Bitmap.CompressFormat.JPEG, person ? 76 : 66, bytes)
                            && bytes.size() <= CompanionTextClient.MAX_JPEG) return bytes.toByteArray();
                } finally {
                    if (small != bitmap) small.recycle();
                }
            }
            for (int quality : new int[]{78, 55, 35}) {
                bytes.reset();
                if (bitmap.compress(Bitmap.CompressFormat.JPEG, quality, bytes)
                        && bytes.size() <= CompanionTextClient.MAX_JPEG) return bytes.toByteArray();
            }
            return null;
        } finally {
            if (pixels != null) PhoneScreenFrames.erase(pixels.array());
            bytes.erase();
            bitmap.recycle();
        }
    }

    // Preserve original resolution for small print, thin icons and dense controls.
    // Adjacent high-contrast reversals catch thin strokes independently of script.
    private static boolean fineDetail(Bitmap bitmap) {
        int[] line = new int[bitmap.getWidth()];
        try {
            for (int y = 2; y < bitmap.getHeight(); y += 5) {
                bitmap.getPixels(line, 0, line.length, 0, y, line.length, 1);
                int thin = 0;
                for (int x = 3; x + 3 < line.length; x++) {
                    int mid = (line[x] >> 8) & 255;
                    int left = ((line[x-3] >> 8) & 255) - mid, right = ((line[x+3] >> 8) & 255) - mid;
                    if ((Math.min(left, right) > 48 || Math.max(left, right) < -48) && ++thin >= 12)
                        return true;
                }
            }
            return false;
        } finally {
            java.util.Arrays.fill(line, 0);
        }
    }
}
