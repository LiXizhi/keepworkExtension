package com.keepwork.mobile;

import android.content.Context;
import android.os.Build;
import android.os.ext.SdkExtensions;
import java.io.IOException;
import java.io.InterruptedIOException;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.BooleanSupplier;
import java.util.function.Consumer;
import java.util.function.Supplier;
import javax.net.ssl.HttpsURLConnection;

/** Select a transport before writing a ticket request. Never retry a POST. */
final class VoiceTicketHttp {
    private VoiceTicketHttp() {}

    private static boolean supported() {
        return Build.VERSION.SDK_INT >= 34 && SdkExtensions.getExtensionVersion(Build.VERSION_CODES.S) >= 7;
    }

    static String warmHost(String base, String api) throws IOException {
        URL target = new URL(base);
        URL expected = new URL(api);
        if (!"https".equalsIgnoreCase(target.getProtocol()) || target.getHost().isEmpty()
                || target.getUserInfo() != null || target.getQuery() != null || target.getRef() != null
                || !target.getAuthority().equalsIgnoreCase(expected.getAuthority())
                || !"https".equalsIgnoreCase(expected.getProtocol())) return null;
        return target.getHost();
    }

    // No speculative request to the API origin. A foreground request can use
    // HTTPS immediately if a background thread is still creating the engine.
    static void prepareEngine(Context app) {
        if (supported()) Platform.prepare(app);
    }

    static final class EngineSlot<T> {
        private final AtomicBoolean building = new AtomicBoolean();
        private volatile T ready;

        T getOrCreate(Supplier<T> factory) {
            if (ready != null || !building.compareAndSet(false, true)) return ready;
            try {
                if (ready == null) ready = factory.get();
                return ready;
            } finally {
                building.set(false);
            }
        }
    }

    static int submit(HttpURLConnection connection, byte[] payload, BooleanSupplier allowed,
                      Consumer<String> stage) throws IOException {
        connection.setFixedLengthStreamingMode(payload.length);
        if (!allowed.getAsBoolean()) throw new InterruptedIOException("语音连接已取消或超时");
        stage.accept("ticket-post");
        try (OutputStream output = connection.getOutputStream()) {
            stage.accept("ticket-stream");
            output.write(payload);
        }
        // The server may now have issued a ticket. Always resolve the result
        // so the service can release late grants. Never replay the POST.
        stage.accept("ticket-written");
        int status = connection.getResponseCode();
        stage.accept("ticket-response");
        return status;
    }

    static HttpURLConnection open(Context app, URL url) throws IOException {
        return open(app, url, ignored -> {});
    }

    static HttpURLConnection open(Context app, URL url, Consumer<String> stage) throws IOException {
        if (!"https".equalsIgnoreCase(url.getProtocol()) || url.getHost().isEmpty()
                || url.getUserInfo() != null) throw new IOException("语音凭证地址无效");
        HttpURLConnection connection = null;
        if (app != null && supported()) {
            connection = Platform.open(app, url);
        }
        stage.accept(connection == null ? "ticket-https" : "ticket-engine");
        if (connection == null) connection = (HttpsURLConnection) url.openConnection();
        return configure(connection);
    }

    static HttpURLConnection configure(HttpURLConnection connection) throws IOException {
        connection.setInstanceFollowRedirects(false);
        connection.setRequestMethod("POST");
        // A short per-address timeout also cuts off the working address on
        // packet loss. Bound the whole startup separately in the service.
        connection.setConnectTimeout(3000);
        connection.setReadTimeout(20000);
        connection.setDoOutput(true);
        connection.setRequestProperty("Content-Type", "application/json; charset=utf-8");
        connection.setRequestProperty("Cache-Control", "no-store");
        return connection;
    }

    // Keep extension-only classes out of the legacy Android verification path.
    @android.annotation.TargetApi(34)
    private static final class Platform {
        private static final EngineSlot<android.net.http.HttpEngine> slot = new EngineSlot<>();

        static void prepare(Context app) { get(app); }

        private static android.net.http.HttpEngine get(Context app) {
            return slot.getOrCreate(() -> {
                try {
                    return new android.net.http.HttpEngine.Builder(app.getApplicationContext())
                            .setEnableQuic(false)
                            .setEnableHttpCache(android.net.http.HttpEngine.Builder.HTTP_CACHE_DISABLED, 0)
                            .build();
                } catch (RuntimeException | LinkageError unavailable) {
                    // No connection or request has been created yet.
                    return null;
                }
            });
        }

        static HttpURLConnection open(Context app, URL url) throws IOException {
            android.net.http.HttpEngine engine = get(app);
            if (engine == null) return null;
            // HttpEngine uses HttpURLConnection even for HTTPS URLs.
            return (HttpURLConnection) engine.openConnection(url);
        }
    }
}
