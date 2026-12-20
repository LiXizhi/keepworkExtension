package com.keepwork.mobile;

import java.io.IOException;
import java.net.HttpURLConnection;
import java.net.URL;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicBoolean;

public final class ScreenPreflightTest {
    static void ok(boolean b) { if (!b) throw new AssertionError(); }
    static final class TestConnection extends HttpURLConnection {
        boolean closed;
        int calls, code = 204;
        final CountDownLatch opened = new CountDownLatch(1);
        final CountDownLatch release = new CountDownLatch(1);
        boolean block;
        TestConnection() throws IOException {
            super(new URL("https://api.keepwork.com/core/v0/gpt/chat"));
            setRequestMethod("POST");
            setDoOutput(true);
        }
        public void connect() { throw new AssertionError(); }
        public boolean usingProxy() { return false; }
        public void disconnect() { closed = true; release.countDown(); }
        public int getResponseCode() throws IOException {
            ok("OPTIONS".equals(getRequestMethod()) && !getDoOutput());
            ok(!getInstanceFollowRedirects() && !getUseCaches());
            ok(getConnectTimeout()>0 && getReadTimeout()>0);
            ok("null".equals(getRequestProperty("Origin")));
            ok("POST".equals(getRequestProperty("Access-Control-Request-Method")));
            ok("authorization,content-type".equals(getRequestProperty("Access-Control-Request-Headers")));
            ok(getRequestProperty("Authorization")==null && getRequestProperty("Cookie")==null);
            calls++; opened.countDown();
            if (block) try { ok(release.await(2,TimeUnit.SECONDS)); }
            catch (InterruptedException e) { throw new IOException(e); }
            return code;
        }
    }
    public static void main(String[] args) throws Exception {
        AtomicInteger opened = new AtomicInteger();
        TestConnection c = new TestConnection();
        ScreenPreflight p = new ScreenPreflight();
        ok(p.run(() -> {opened.incrementAndGet(); return c;}, () -> true));
        ok(c.closed && c.calls==1);
        ok(!p.run(() -> {opened.incrementAndGet(); return c;}, () -> true));
        ok(opened.get()==1);
        ScreenPreflight revoked = new ScreenPreflight();
        revoked.cancel();
        ok(!revoked.run(() -> {throw new AssertionError();}, () -> true));
        ok(!new ScreenPreflight().run(() -> {throw new AssertionError();}, () -> false));
        AtomicBoolean active = new AtomicBoolean(true);
        TestConnection late = new TestConnection();
        ok(!new ScreenPreflight().run(() -> {active.set(false); return late;}, active::get));
        ok(late.closed && late.calls==0);
        TestConnection moved = new TestConnection();
        moved.code = 307;
        ok(!new ScreenPreflight().run(() -> moved, () -> true));
        ok(moved.closed && moved.calls==1);
        for (String key : new String[] {"Authorization", "Cookie", "Proxy-Authorization"}) {
            TestConnection privateRequest = new TestConnection();
            privateRequest.setRequestProperty(key, "private");
            ok(!new ScreenPreflight().run(() -> privateRequest, () -> true));
            ok(privateRequest.closed && privateRequest.calls==0);
        }
        ok(!new ScreenPreflight().run(() -> {throw new IOException();}, () -> true));
        ScreenPreflight slow = new ScreenPreflight();
        TestConnection pending = new TestConnection(); pending.block=true;
        java.util.concurrent.FutureTask<Boolean> result = new java.util.concurrent.FutureTask<>(
                () -> slow.run(() -> pending, () -> true));
        new Thread(result).start();
        ok(pending.opened.await(2,TimeUnit.SECONDS));
        slow.cancel();
        ok(!result.get(2,TimeUnit.SECONDS) && pending.closed);
        System.out.println("PASS anonymous screen OPTIONS, one attempt, no body, redirects, credentials, cancellation and revocation");
    }
}
