package com.keepwork.mobile;

import java.io.IOException;
import java.net.CookieHandler;
import java.net.HttpURLConnection;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicReference;
import java.util.function.BooleanSupplier;

/** A single anonymous OPTIONS request. The real POST never waits for this worker. */
final class ScreenPreflight {
    interface Open { HttpURLConnection open() throws IOException; }
    private final AtomicBoolean started = new AtomicBoolean();
    private final AtomicReference<HttpURLConnection> active = new AtomicReference<>();
    private volatile boolean cancelled;

    boolean run(Open factory, BooleanSupplier allowed) {
        if (!started.compareAndSet(false, true) || cancelled) return false;
        HttpURLConnection c = null;
        try {
            if (!allowed.getAsBoolean() || CookieHandler.getDefault() != null) return false;
            c = factory.open();
            active.set(c);
            if (cancelled || !allowed.getAsBoolean()
                    || !"https://api.keepwork.com/core/v0/gpt/chat".equals(c.getURL().toExternalForm())
                    || c.getRequestProperty("Authorization") != null || c.getRequestProperty("Cookie") != null
                    || c.getRequestProperty("Proxy-Authorization") != null) return false;
            c.setDoOutput(false);
            c.setRequestMethod("OPTIONS");
            c.setInstanceFollowRedirects(false);
            c.setUseCaches(false);
            c.setConnectTimeout(4500);
            c.setReadTimeout(3000);
            c.setRequestProperty("Origin", "null");
            c.setRequestProperty("Access-Control-Request-Method", "POST");
            c.setRequestProperty("Access-Control-Request-Headers", "authorization,content-type");
            if (cancelled || !allowed.getAsBoolean()) return false;
            return c.getResponseCode() == 204 && !cancelled && allowed.getAsBoolean();
        } catch (IOException | RuntimeException | LinkageError ignored) {
            return false;
        } finally {
            if (c != null && active.compareAndSet(c, null)) close(c);
        }
    }

    private static void close(HttpURLConnection c) {
        try { c.disconnect(); } catch (RuntimeException ignored) {}
    }

    void cancel() {
        cancelled = true;
        HttpURLConnection c = active.getAndSet(null);
        if (c != null) new Thread(() -> close(c), "kw-preflight-close").start();
    }
}
