package com.keepwork.mobile;

import java.io.IOException;
import java.net.InetAddress;
import java.net.Socket;
import java.net.SocketAddress;
import java.net.URI;
import java.net.URL;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.FutureTask;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicLong;

public final class VoiceWarmupTest {
    static void check(boolean ok, String why) {
        if (!ok) throw new AssertionError(why);
    }

    static class Stub extends VoiceTransport.Network {
        final CountDownLatch started = new CountDownLatch(1), finish = new CountDownLatch(1);
        final Socket raw = new Socket() {
            @Override public void connect(SocketAddress remote, int timeout) { started.countDown(); }
            @Override public void setTcpNoDelay(boolean value) {}
        };
        @Override public InetAddress[] resolve(String host) { return new InetAddress[]{InetAddress.getLoopbackAddress()}; }
        @Override public Socket socket() { return raw; }
        @Override public Socket secure(Socket tcp, String host, int port) throws IOException {
            try { check(finish.await(2, TimeUnit.SECONDS), "timed out"); }
            catch (InterruptedException e) { throw new IOException(e); }
            return tcp;
        }
    }

    private static void redialTransitions() {
        VoicePreconnect.Redial redial = new VoicePreconnect.Redial();
        java.util.function.BooleanSupplier unexpected = () -> {
            throw new AssertionError("checked visibility outside the end of a call");
        };
        check(!redial.shouldHint("chat", false, unexpected), "initial render");
        for (String end : new String[]{"hangup", "automatic"}) {
            for (String phase : new String[]{"starting", "listening", "muted", "paused", "resumed"})
                check(!redial.shouldHint("chat", true, unexpected), phase);
            check(redial.shouldHint("chat", false, () -> true), "missed " + end);
            check(!redial.shouldHint("chat", false, unexpected), "redraw repeated " + end);
        }
        redial.shouldHint("old", true, unexpected);
        check(!redial.shouldHint("new", false, unexpected), "changed target");
        redial.shouldHint("chat", true, unexpected);
        check(!redial.shouldHint("chat", false, () -> false), "hidden or unavailable");
        check(!redial.shouldHint("chat", false, unexpected), "replayed when visible again");
        redial.shouldHint("chat", true, unexpected);
        redial.clear();
        check(!redial.shouldHint("chat", false, unexpected), "detached surface reused old call");
    }

    private static void ticketPreparation() throws Exception {
        VoicePreconnect.Hints hints = new VoicePreconnect.Hints();
        check(hints.allow(0, false) && !hints.allow(1, false), "duplicate TLS redial");
        check(hints.allow(2, true) && hints.lookup(2, 7), "redial blocked ticket warmup");
        check(!hints.allow(501, true) && hints.allow(502, true), "unexpected debounce");
        check(!hints.lookup(30001, 7) && hints.lookup(30002, 7), "DNS cooldown");
        check(hints.lookup(30003, 9) && !hints.lookup(30004, 0), "network change");
        check("example.invalid".equals(VoiceTicketHttp.warmHost(
                "https://example.invalid/core/v0", "https://example.invalid/core")), "DNS target only");
        for (String bad : new String[]{"http://example.invalid","https://user@example.invalid","https://other.invalid/",
                "https://example.invalid:8443/", "https://example.invalid/core?token=unused"}) {
            check(VoiceTicketHttp.warmHost(bad, "https://example.invalid/core") == null, "unsafe target");
        }

        VoiceTicketHttp.EngineSlot<String> slot = new VoiceTicketHttp.EngineSlot<>();
        CountDownLatch constructing = new CountDownLatch(1), release = new CountDownLatch(1);
        FutureTask<String> background = new FutureTask<>(() -> slot.getOrCreate(() -> {
            constructing.countDown();
            try { check(release.await(3, TimeUnit.SECONDS), "constructor stuck"); }
            catch (InterruptedException interrupted) { throw new AssertionError(interrupted); }
            return "platform";
        }));
        new Thread(background).start();
        try {
            check(constructing.await(1, TimeUnit.SECONDS), "warmup did not start");
            FutureTask<String> click = new FutureTask<>(() -> slot.getOrCreate(() -> {
                throw new AssertionError("duplicated engine construction");
            }));
            new Thread(click).start();
            check(click.get(1, TimeUnit.SECONDS) == null, "ticket waited on unfinished engine");
        } finally { release.countDown(); }
        check("platform".equals(background.get(1, TimeUnit.SECONDS)), "missing initialized engine");
        check("platform".equals(slot.getOrCreate(() -> "duplicate")), "engine not reused");
        VoiceTicketHttp.EngineSlot<String> failed = new VoiceTicketHttp.EngineSlot<>();
        check(failed.getOrCreate(() -> null) == null && "built".equals(failed.getOrCreate(() -> "built")),
                "failed initialization poisoned later calls");

        List<String> stages = new ArrayList<>();
        java.net.HttpURLConnection request = new java.net.HttpURLConnection(new URL("https://example.invalid/")) {
            @Override public void connect() { throw new AssertionError("unexpected network"); }
            @Override public void disconnect() {}
            @Override public boolean usingProxy() { return false; }
            @Override public java.io.OutputStream getOutputStream() {
                stages.add("output");
                return new java.io.ByteArrayOutputStream();
            }
            @Override public int getResponseCode() {
                stages.add("response");
                return 403;
            }
        };
        VoiceTicketHttp.configure(request);
        try {
            VoiceTicketHttp.submit(request, new byte[8], () -> false, stages::add);
            throw new AssertionError("cancelled ticket began");
        } catch (java.io.InterruptedIOException cancelled) {
            check(stages.isEmpty(), "wrote after cancellation");
        }
        check(VoiceTicketHttp.submit(request, new byte[8], () -> true, stages::add) == 403, "status lost");
        check(stages.equals(java.util.Arrays.asList("ticket-post","output","ticket-stream","ticket-written","response","ticket-response")),
                "unexpected ticket sequence or duplicate submission " + stages);

        java.util.concurrent.atomic.AtomicInteger attempts = new java.util.concurrent.atomic.AtomicInteger();
        java.net.HttpURLConnection interrupted = new java.net.HttpURLConnection(new URL("https://example.invalid/")) {
            @Override public void connect() { throw new AssertionError("unexpected network"); }
            @Override public void disconnect() {}
            @Override public boolean usingProxy() { return false; }
            @Override public java.io.OutputStream getOutputStream() {
                attempts.incrementAndGet();
                return new java.io.OutputStream() {
                    @Override public void write(int b) throws IOException { throw new IOException("lost during POST"); }
                };
            }
            @Override public int getResponseCode() { throw new AssertionError("accepted failed write"); }
        };
        stages.clear();
        try {
            VoiceTicketHttp.submit(VoiceTicketHttp.configure(interrupted), new byte[8], () -> true, stages::add);
            throw new AssertionError("ignored failed write");
        } catch (IOException expected) {
            check(attempts.get() == 1 && stages.equals(java.util.Arrays.asList("ticket-post","ticket-stream")),
                    "replayed or misreported uncertain POST");
        }
        stages.clear();
        check(VoiceTicketHttp.submit(request, new byte[8], () -> !stages.contains("output"), stages::add) == 403,
                "lost response after cancellation following submission");
        check(java.util.Collections.frequency(stages, "response") == 1, "late response not processed exactly once");
    }

    private static void slowHandshake() throws Exception {
        URI origin = URI.create("wss://voice.invalid/x");
        AtomicLong clock = new AtomicLong();
        VoicePreconnect spare = new VoicePreconnect(clock::get);
        Stub slow = new Stub();
        try (VoiceTransport connection = spare.prepare(1, origin, slow)) {
            check(slow.started.await(1, TimeUnit.SECONDS), "no speculative TCP");
            clock.set(5500);
            slow.finish.countDown();
            connection.connect();
            clock.set(6000);
            check(spare.reap(connection) == 14000, "timer ignored 20 s total limit");
            clock.set(6001);
            check(spare.take(1, origin) == connection, "discarded TLS after only 501 ms idle");
            clock.set(19999);
            check(spare.reap(connection) == 0 && connection.reusable(origin), "late timer closed claimed connection");
            clock.set(20000);
            check(!connection.reusable(origin), "waiting for ticket bypassed total limit");
        }
        Stub late = new Stub();
        try (VoiceTransport connection = spare.prepare(1, origin, late)) {
            check(late.started.await(1, TimeUnit.SECONDS), "late TCP not started");
            clock.addAndGet(6000);
            late.finish.countDown();
            connection.connect();
            check(spare.take(1, origin) == null && late.raw.isClosed(), "late TLS beat delayed timer");
        }
    }

    private static void timerAndReasons() throws Exception {
        URI origin = URI.create("wss://voice.invalid/x");
        AtomicLong clock = new AtomicLong();
        VoicePreconnect spare = new VoicePreconnect(clock::get);
        List<String> reasons = new ArrayList<>();
        Stub immediate = new Stub();
        immediate.finish.countDown();
        VoiceTransport original = spare.prepare(1, origin, immediate);
        original.connect();
        check(original.handshakeComplete(), "zero clock considered unfinished");
        clock.set(6000);
        check(spare.reap(original) == 9000 && !immediate.raw.isClosed(), "ready timer not extended");
        clock.set(14999);
        check(spare.prepare(1, origin, new Stub()) == null && spare.reap(original) == 1, "renewed idle socket");
        clock.incrementAndGet();
        check(spare.reap(original) == 0 && immediate.raw.isClosed(), "idle socket leaked");
        spare.take(1, origin, reasons::add);
        spare.take(1, origin, reasons::add);
        for (int i = 0; i < 3; i++) {
            Stub replacement = new Stub();
            replacement.finish.countDown();
            try (VoiceTransport next = spare.prepare(1, origin, replacement)) {
                next.connect();
                check(spare.reap(original) == 0 && !replacement.raw.isClosed(), "old timer killed successor");
                VoiceTransport taken = spare.take(i, origin, reasons::add);
                check(i == 1 ? taken == next : taken == null && replacement.raw.isClosed(), "network validation");
            }
        }
        Stub pending = new Stub();
        try (VoiceTransport next = spare.prepare(1, origin, pending)) {
            check(pending.started.await(1, TimeUnit.SECONDS), "pending TCP never started");
            clock.addAndGet(5999);
            check(spare.reap(next) == 1 && spare.take(1, origin, reasons::add) == next, "early expiry");
            clock.addAndGet(2);
            pending.finish.countDown();
            check(next.connect() == pending.raw && next.reusable(origin), "claimed pending TLS cancelled");
        }
        check(reasons.equals(java.util.Arrays.asList("warm-expired","warm-empty","warm-ineligible",
                "warm-ready","warm-network","warm-pending")), "unexpected handoff reasons " + reasons);
    }

    private static void failedHandoffs() throws Exception {
        URI origin = URI.create("wss://voice.invalid/x");
        AtomicLong clock = new AtomicLong();
        VoicePreconnect spare = new VoicePreconnect(clock::get);
        for (boolean tls : new boolean[]{false, true}) {
            for (boolean delayed : new boolean[]{false, true}) {
                Stub network = new Stub() {
                    @Override public InetAddress[] resolve(String host) {
                        return tls ? super.resolve(host) : new InetAddress[0];
                    }
                    @Override public Socket secure(Socket socket, String host, int port) throws IOException {
                        throw new javax.net.ssl.SSLHandshakeException("fixture");
                    }
                };
                List<String> stages = new java.util.concurrent.CopyOnWriteArrayList<>();
                VoiceTransport failed = spare.prepare(1, origin, network);
                try {
                    failed.connect();
                    throw new AssertionError("failed fixture connected");
                } catch (IOException expected) {}
                if (tls) check(spare.prepare(1, origin, new Stub()) == null, "retried rejected TLS");
                if (delayed) {
                    clock.addAndGet(6000);
                    check(spare.reap(failed) == 0, "failed socket retained");
                }
                VoiceTransport taken = spare.take(1, origin, stages::add);
                String reason = tls ? "warm-rejected" : "warm-failed";
                check(stages.equals(java.util.Collections.singletonList(reason)), "failure counted as expiry " + stages);
                if (!tls || delayed) {
                    check(taken == null, "reused dead connection");
                    continue;
                }
                check(taken == failed, "lost TLS failure before client handoff");
                CountDownLatch error = new CountDownLatch(1);
                DoubaoRealtimeClient client = new DoubaoRealtimeClient((name, time) -> stages.add(name), clock::get);
                try {
                    client.preconnect(taken, () -> true);
                    client.connect(origin.toString(), new DoubaoRealtimeClient.Listener() {
                        public void onOpen() { throw new AssertionError("rejected TLS opened"); }
                        public void onTextMessage(String text) { throw new AssertionError("unexpected data"); }
                        public void onClosed(int code, String why) {}
                        public void onError(String why) { error.countDown(); }
                    });
                    check(error.await(1, TimeUnit.SECONDS) && stages.size() == 1, "TLS retried or upgraded " + stages);
                } finally { client.close(); }
            }
        }
    }

    public static void main(String[] args) throws Exception {
        failedHandoffs();
        slowHandshake();
        timerAndReasons();
        redialTransitions();
        ticketPreparation();
        URI origin = URI.create("wss://voice.invalid/x");
        AtomicLong clock = new AtomicLong(300);
        VoicePreconnect spare = new VoicePreconnect(clock::get);
        Stub a = new Stub();
        VoiceTransport first = spare.prepare(1, origin, a);
        check(a.started.await(1, TimeUnit.SECONDS), "no speculative TCP");
        check(spare.prepare(1, origin, new Stub()) == null, "duplicate preconnect");
        List<String> stages = new ArrayList<>();
        VoiceTransport use = spare.take(1, origin);
        check(use == first && spare.take(1, origin) == null, "reuse must be one-shot");
        spare.expire(first);
        a.finish.countDown();
        check(use.connect() == a.raw && !a.raw.isClosed(), "timer closed a claimed socket");
        use.reportTimes((name, ms) -> stages.add(name));
        check(stages.equals(java.util.Arrays.asList("ws-dns", "ws-tcp", "ws-tls")), "lost timing " + stages);
        use.close();
        // A second tap can be several seconds after the first call ends.
        Stub redial = new Stub();
        redial.finish.countDown();
        VoiceTransport second = spare.prepare(1, origin, redial);
        second.connect();
        clock.addAndGet(4835);
        spare.expire(first);
        check(spare.take(1, origin) == second, "lost next call after 4835 ms");
        clock.addAndGet(14999 - 4835);
        check(second.reusable(origin), "TLS idle limit expired before the redial window");
        clock.incrementAndGet();
        check(!second.reusable(origin), "TLS idle limit exceeded while waiting for ticket");
        second.close();
        Stub pending = new Stub();
        VoiceTransport abandoned = spare.prepare(1, origin, pending);
        check(pending.started.await(1, TimeUnit.SECONDS), "redial preconnect never started");
        clock.addAndGet(5999);
        check(spare.prepare(1, origin, new Stub()) == null, "late hint replaced pending connection");
        clock.incrementAndGet();
        check(spare.take(1, origin) == null && pending.raw.isClosed(), "expired pending socket leaked");
        pending.finish.countDown();
        check(!abandoned.reusable(origin), "late handshake revived a cancelled spare");
        for (int i = 0; i < 4; i++) {
            Stub b = new Stub();
            b.finish.countDown();
            VoiceTransport candidate = spare.prepare(3, origin, b);
            candidate.connect();
            if (i == 0) clock.addAndGet(15000);
            if (i == 1) spare.expire(candidate);
            check(spare.take(i == 2 ? 4 : 3, i == 3 ? URI.create("wss://other.invalid/") : origin)
                    == null, "invalid reuse " + i);
            check(b.raw.isClosed(), "unused socket leaked");
        }
        Stub c = new Stub();
        c.finish.countDown();
        VoiceTransport ready = spare.prepare(2, origin, c);
        ready.connect();
        List<Long> marks = new ArrayList<>();
        check(spare.take(2, origin) == ready, "completed warmup");
        ready.reportTimes((k,t) -> marks.add(t));
        check(marks.size() == 3, "completed timing");
        ready.close();
        System.out.println("PASS redial, handover, expiry, network change, DNS scope, engine contention and single ticket submission");
    }
}
