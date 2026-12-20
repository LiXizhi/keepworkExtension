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
import android.graphics.PixelFormat;
import android.graphics.SurfaceTexture;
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
    private boolean waitingForVoiceFrame;
    private Consumer<byte[]> waiting;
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
    // The character only needs the state of the request, never its pixels or text.
    boolean reviewing() { return pending != null && visible && allowed(); }
    boolean contentVisible() { return visible; }
    long contentEpoch() { return contentEpoch; }
    boolean canReport(long epoch) { return visible && allowed() && epoch == contentEpoch; }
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
            Intent grant = intent.getParcelableExtra("grant");
            if (session == null || grant == null || !session.signedIn() || !unlocked()
                    || !session.currentSelection(ownerEpoch, owner))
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
            session.publish();
            Toast.makeText(this, "已共享手机屏幕，可用悬浮窗提问", Toast.LENGTH_SHORT).show();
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

    private final Runnable timeout = () -> cancel(pending);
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
        pending = null;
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
        done.accept(!answer.isEmpty() && visible && allowed() ? answer : "");
        if (current == this) session.publish();
    }

    void ask(CompanionTextClient request, String token, String instructions, JSONArray history,
             String question, Consumer<String> done) {
        ask(request, token, instructions, history, question, done, false, null, false);
    }

    void askVoice(CompanionTextClient request, String token, String instructions,
                  String question, Proof proof, Consumer<String> done) {
        ask(request, token, instructions + "只报告回答所需的事实，优先用一句话，保留相关文字和数字，不加开场白。",
                new JSONArray(), question, done, true, proof, false);
    }

    // Hold a per-turn digest only. The second frame is for equality on this
    // device and never enters the network queue. Both draws use identical codecs.
    static final class Proof {
        private byte[] first;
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
        void clear() { PhoneScreenFrames.erase(first); first = null; }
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
        callback = done;
        main.post(() -> { if (pending == request) session.publish(); });
        main.postDelayed(timeout, 25_000L);
        waiting = jpeg -> {
            waiting = null;
            waitingForVoiceFrame = false;
            main.removeCallbacks(frameDeadline);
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
                        if (owned != null) reply = request.askScreen(token, instructions, history, question, owned,
                                () -> pending == request && SystemClock.elapsedRealtime() < upload.deadline
                                        && visible && allowed());
                    } catch (IOException | RuntimeException ignored) { /* Never log screen or request data. */ }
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
            if (!encoding) sampleQuestionNow();
            return;
        }
        byte[] recent = sampling ? frames.take(SystemClock.elapsedRealtime()) : null;
        if (recent != null) waiting.accept(recent);
        else if (!frames.capturing()) capture();
    }

    // No additional repeating sampler. Move the one scheduled tick to now and
    // re-arm the ordinary cadence from there. A draining encoder wakes us once.
    private void sampleQuestionNow() {
        if (!waitingForVoiceFrame || !sampling || waiting == null || !allowed()) return;
        main.removeCallbacks(tick);
        main.post(tick);
    }

    private void capture() {
        if (encoding) {
            // A timed-out encoder is still draining. Do not enqueue a second image.
            if (waiting != null) cancel(pending);
            return;
        }
        long serial = frames.begin(SystemClock.elapsedRealtime());
        if (serial == 0) return;
        main.removeCallbacks(frameDeadline);
        main.postDelayed(frameDeadline, PhoneScreenFrames.LIFETIME_MS);
        try {
            reader = ImageReader.newInstance(width, height, PixelFormat.RGBA_8888, 2);
            reader.setOnImageAvailableListener(source -> {
                if (source != reader || !frames.owns(serial)) return;
                try {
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
                        session.net.execute(() -> encodeQueued(serial, quick));
                    } catch (RuntimeException rejected) {
                        encoding = false;
                        discardSample();
                    }
                } catch (RuntimeException unavailable) { discardSample(); }
            }, main);
            display.setSurface(reader.getSurface());
        } catch (RuntimeException unavailable) { discardSample(); }
    }

    private void encodeQueued(long serial, boolean quick) {
        byte[] bytes = null;
        try (EncoderInput input = queued.getAndSet(null)) {
            if (input != null) bytes = encode(input.image, quick);
        } catch (RuntimeException ignored) { /* The surface can be withdrawn. */ }
        encoded.set(bytes);
        if (current != this) {
            PhoneScreenFrames.erase(encoded.getAndSet(null));
            return;
        }
        main.post(() -> {
            encoding = false;
            long now = SystemClock.elapsedRealtime();
            if (!frames.complete(serial, now, encoded.getAndSet(null))) {
                sampleQuestionNow();
                return;
            }
            if (!visible || !allowed()) { invalidateFrame(); return; }
            if (waiting != null) waiting.accept(frames.take(now));
        });
    }

    private static final class JpegBuffer extends ByteArrayOutputStream {
        void erase() { PhoneScreenFrames.erase(buf); }
    }

    private static byte[] encode(Image frame, boolean quick) {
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
            if (quick && Math.max(w, h) > 896 && !fineDetail(bitmap)) {
                // Keep dense text at capture resolution. Sparse screens need fewer
                // bytes on a weak uplink. Never re-use or send both encodings.
                float scale = 896f / Math.max(w, h);
                Bitmap small = Bitmap.createScaledBitmap(bitmap, Math.max(1, Math.round(w * scale)),
                        Math.max(1, Math.round(h * scale)), true);
                try {
                    if (small.compress(Bitmap.CompressFormat.JPEG, 66, bytes)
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
