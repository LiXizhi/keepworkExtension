package com.keepwork.mobile;

import java.io.IOException;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.net.SocketAddress;
import java.net.URI;
import java.util.Arrays;
import java.util.List;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicLong;
import javax.net.ssl.SSLHandshakeException;

public final class VoiceTransportTest {
    private static final URI ENDPOINT = URI.create("wss://voice.example/path");
    private static final InetAddress V6 = address(16, 1), V6_OTHER = address(16, 2), V4 = address(4, 1);
    private static final InetAddress UNREACHABLE_V4 = address(4, 2), STALLED_V6 = address(16, 3);
    private static final InetAddress OTHER_V4 = address(4, 3);

    private static InetAddress address(int size, int id) {
        byte[] bytes = new byte[size];
        bytes[size - 1] = (byte)id;
        try { return InetAddress.getByAddress(bytes); }
        catch (Exception e) { throw new AssertionError(e); }
    }

    private static void check(boolean ok, String message) {
        if (!ok) throw new AssertionError(message);
    }

    private static class Network extends VoiceTransport.Network {
        final List<InetAddress> attempts = new CopyOnWriteArrayList<>();
        final List<Socket> sockets = new CopyOnWriteArrayList<>();
        final List<String> stages = new CopyOnWriteArrayList<>();
        final CountDownLatch started = new CountDownLatch(1), secured = new CountDownLatch(1);
        final InetAddress[] addresses;
        int handshakes;
        volatile boolean noDelay;
        boolean stallFirst;

        Network(InetAddress... addresses) { this.addresses = addresses; }

        @Override InetAddress[] resolve(String host) { return addresses; }

        @Override Socket socket() throws IOException {
            boolean stalled = stallFirst && sockets.isEmpty();
            Socket socket = new Socket() {
                final CountDownLatch closed = new CountDownLatch(1);
                @Override public void setTcpNoDelay(boolean value) { noDelay = value; }

                @Override public void connect(SocketAddress remote, int timeout) throws IOException {
                    InetAddress a = ((InetSocketAddress)remote).getAddress();
                    attempts.add(a);
                    started.countDown();
                    if (stalled) waitUntilClosed(this);
                    if (a.equals(V4) || a.equals(OTHER_V4)) return;
                    if (a.equals(V6) || a.equals(STALLED_V6)) {
                        try { closed.await(timeout, TimeUnit.MILLISECONDS); }
                        catch (InterruptedException interrupted) { Thread.currentThread().interrupt(); }
                    }
                    throw new IOException("unreachable");
                }

                @Override public void close() throws IOException { super.close(); closed.countDown(); }
            };
            sockets.add(socket);
            return socket;
        }

        @Override Socket secure(Socket tcp, String host, int port) throws IOException {
            check("voice.example".equals(host) && port == 443, "TLS must bind to the DNS name");
            handshakes++;
            secured.countDown();
            return tcp;
        }

        VoiceTransport transport() throws IOException {
            return new VoiceTransport(ENDPOINT, stages::add, this);
        }

        void allClosed() {
            for (Socket socket : sockets) check(socket.isClosed(), "leaked TCP candidate");
        }
    }

    private static void waitUntilClosed(Socket socket) throws IOException {
        // A competing attempt must cancel the losing transport; a real TCP
        // read need not respond to Thread.interrupt().
        long limit = System.nanoTime() + TimeUnit.SECONDS.toNanos(3);
        while (!socket.isClosed() && System.nanoTime() < limit) {
            try { Thread.sleep(3); } catch (InterruptedException ignored) {}
        }
        check(socket.isClosed(), "pending socket was left open");
        throw new IOException("closed");
    }

    private static void stalledHandshakes() throws Exception {
        AtomicLong now = new AtomicLong(0);
        List<Long> marks = new CopyOnWriteArrayList<>();
        CountDownLatch cleaned = new CountDownLatch(1);
        AtomicInteger tlsCount = new AtomicInteger();
        Network slow = new Network(V4) {
            @Override Socket secure(Socket tcp, String host, int port) throws IOException {
                check("voice.example".equals(host) && port == 443, "different TLS origin");
                if (tlsCount.incrementAndGet() == 1) {
                    now.set(400);
                    try { waitUntilClosed(tcp); } finally { cleaned.countDown(); }
                }
                now.set(550);
                return tcp;
            }
        };
        try (VoiceTransport t = new VoiceTransport(ENDPOINT, (k, timestamp) -> {
            slow.stages.add(k);
            marks.add(timestamp);
        }, slow, now::get)) {
            long start = System.nanoTime();
            Socket chosen = t.connect();
            long elapsed = TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - start);
            check(elapsed >= 200 && elapsed < 1500, "no delayed TLS hedge, ms=" + elapsed);
            check(tlsCount.get() == 2 && slow.sockets.size() == 2, "TLS did not race once");
            check(chosen == slow.sockets.get(1) && !chosen.isClosed(), "wrong hedge winner");
            check(cleaned.await(1, TimeUnit.SECONDS), "losing handshake still pending");
            check(slow.stages.equals(Arrays.asList("ws-dns", "ws-tcp", "ws-tls"))
                    && marks.equals(Arrays.asList(0L, 400L, 550L)), "reported wrong candidate timing " + marks);
            List<String> labels = new CopyOnWriteArrayList<>();
            List<Long> replay = new CopyOnWriteArrayList<>();
            t.reportTimes((k, timestamp) -> { labels.add(k); replay.add(timestamp); });
            check(labels.equals(slow.stages) && replay.equals(marks), "lost zero or stale timing");
            check(!t.rejected(ENDPOINT), "loser close poisoned winner");
        }
        slow.allClosed();

        CountDownLatch both = new CountDownLatch(2);
        Network cancel = new Network(V4, V4) {
            @Override Socket secure(Socket tcp, String host, int port) throws IOException {
                both.countDown();
                waitUntilClosed(tcp);
                throw new AssertionError();
            }
        };
        try (VoiceTransport t = cancel.transport()) {
            t.preconnect();
            check(both.await(2, TimeUnit.SECONDS), "missing TLS hedge");
        }
        cancel.allClosed();
        check(cancel.stages.equals(Arrays.asList("ws-dns")), "reported completion for cancelled TLS");
    }

    private static void stalledTcp() throws Exception {
        Network slow = new Network(V4);
        slow.stallFirst = true;
        try (VoiceTransport t = slow.transport()) {
            t.preconnect();
            check(slow.secured.await(1500, TimeUnit.MILLISECONDS), "stalled TCP blocked handshake");
            check(t.connect() == slow.sockets.get(1) && slow.handshakes == 1, "wrong TCP winner");
            check(slow.sockets.get(0).isClosed(), "stalled socket leaked");
        }
        slow.allClosed();

        // An immediately rejected IPv6 attempt must not consume the one
        // extra TCP candidate intended for a still-pending IPv4 SYN.
        Network dual = new Network(V4, V6_OTHER);
        dual.stallFirst = true;
        AtomicLong elapsedClock = new AtomicLong();
        try (VoiceTransport t = new VoiceTransport(ENDPOINT, (k, when) -> dual.stages.add(k), dual, elapsedClock::get)) {
            t.preconnect();
            check(dual.secured.await(1500, TimeUnit.MILLISECONDS), "hedged an already failed address");
            check(t.connect() == dual.sockets.get(2) && dual.attempts.equals(Arrays.asList(V4, V6_OTHER, V4)),
                    "must hedge a pending address");
        }
        dual.allClosed();
    }

    private static void sparseRoutes() throws Exception {
        // The DNS answer count is not the number of usable routes. Keep the
        // one delayed SYN on an address still pending, even with more records.
        for (InetAddress[] routes : new InetAddress[][]{
                {V4, V6_OTHER, UNREACHABLE_V4}, {V4, V6, STALLED_V6}}) {
            Network sparse = new Network(routes);
            sparse.stallFirst = true;
            try (VoiceTransport t = sparse.transport()) {
                t.preconnect();
                check(sparse.secured.await(1, TimeUnit.SECONDS), "sole viable TCP path was not hedged");
                check(t.connect() == sparse.sockets.get(3) && sparse.handshakes == 1, "wrong TCP backup");
                check(sparse.attempts.equals(Arrays.asList(V4, routes[1], routes[2], V4)),
                        "skipped a fresh address or retried a rejected one " + sparse.attempts);
            }
            sparse.allClosed();
        }

        // An occupied pool must never start a fifth concurrent connect.
        Network full = new Network(V4, V6, STALLED_V6, V6);
        full.stallFirst = true;
        try (VoiceTransport t = full.transport()) {
            t.preconnect();
            check(full.started.await(1, TimeUnit.SECONDS), "no connect");
            check(!full.secured.await(650, TimeUnit.MILLISECONDS), "extra TCP attempt exceeded cap");
            check(full.attempts.size() == 4 && full.sockets.size() == 4, "wrong number of live sockets");
        }
        full.allClosed();
        check(full.handshakes == 0, "TLS after cancellation of all routes");
    }

    private static void tlsBackupRoute() throws Exception {
        // A rejected address cannot recover the slow handshake on the only
        // connected IP. Prefer an unused same-family address, if one exists.
        for (boolean extra : new boolean[]{false, true}) {
            InetAddress[] routes = extra ? new InetAddress[]{UNREACHABLE_V4, V4, OTHER_V4}
                    : new InetAddress[]{UNREACHABLE_V4, V4};
            Network slow = new Network(routes) {
                @Override Socket secure(Socket tcp, String host, int port) throws IOException {
                    if (tcp == sockets.get(1)) waitUntilClosed(tcp);
                    return super.secure(tcp, host, port);
                }
            };
            try (VoiceTransport t = slow.transport()) {
                t.preconnect();
                check(slow.secured.await(1, TimeUnit.SECONDS), "TLS hedge picked a rejected route");
                check(t.connect() == slow.sockets.get(2), "wrong TLS winner");
                check(slow.attempts.equals(Arrays.asList(UNREACHABLE_V4, V4, extra ? OTHER_V4 : V4)),
                        "wrong alternative address " + slow.attempts);
            }
            slow.allClosed();
        }
    }

    private static void unreachableTlsBackup() throws Exception {
        // A won TCP, but its TLS is stuck. B was untried and fails at TCP.
        // Only a fresh connection to A can still use the second handshake.
        for (boolean reject : new boolean[]{false, true}) {
            AtomicInteger tlsCount = new AtomicInteger();
            CountDownLatch backup = new CountDownLatch(1);
            Network network = new Network(V4, UNREACHABLE_V4) {
                @Override Socket secure(Socket tcp, String host, int port) throws IOException {
                    check("voice.example".equals(host) && port == 443, "changed TLS origin");
                    tlsCount.incrementAndGet();
                    if (tcp == sockets.get(0)) waitUntilClosed(tcp);
                    backup.countDown();
                    if (reject) throw new SSLHandshakeException("untrusted");
                    return tcp;
                }
            };
            try (VoiceTransport t = network.transport()) {
                long started = System.nanoTime();
                t.preconnect();
                check(backup.await(1, TimeUnit.SECONDS),
                        "failed backup TCP left TLS stalled on " + network.attempts);
                if (reject) {
                    try { t.connect(); throw new AssertionError("ignored backup TLS rejection"); }
                    catch (IOException expected) { check(t.rejected(ENDPOINT), "TLS rejection lost"); }
                    network.allClosed();
                } else {
                    Socket chosen = t.connect();
                    check(System.nanoTime() - started < TimeUnit.SECONDS.toNanos(1),
                            "winner blocked behind stalled handshake");
                    check(chosen == network.sockets.get(2) && !chosen.isClosed(), "wrong TLS winner");
                    check(network.sockets.get(0).isClosed() && network.sockets.get(1).isClosed(),
                            "failed or stalled socket still open");
                }
                check(tlsCount.get() == 2 && network.attempts.equals(Arrays.asList(V4, UNREACHABLE_V4, V4)),
                        "unexpected fallback attempts " + network.attempts);
            }
            network.allClosed();
        }
    }

    private enum Backup { CONNECTED, FAILED, STUCK, REJECTED, FAST_PRIMARY, CANCEL,
                          NEAR_MISS, LONG_WAIT, FAST_REDIAL, SLOW_REDIAL }

    // The second TCP attempt is in flight when the first one connects. It
    // finishes just after TLS starts on the first socket. No real network.
    private static void simultaneousDials() throws Exception {
        VoiceTransport.SlowPair previous = new VoiceTransport.SlowPair("VOICE.example", 443, V6, V4, 0);
        VoiceTransport.Network bound = new VoiceTransport.Network();
        bound.remember(previous, 30000, true);
        check(bound.slow.get() == null, "restored expired preference after a delayed dial");
        VoiceTransport.SlowPair newer = new VoiceTransport.SlowPair("voice.example", 443, V4, V6, 100);
        bound.remember(newer, 100, false);
        bound.remember(previous, 101, true);
        check(bound.slow.get() == newer, "overwrote a newer observation");
        check(previous.matches("voice.example", 443, V6, V4, 29999), "ended feedback early");
        check(!previous.matches("voice.example", 443, V6, V4, 30000)
                && !previous.matches("voice.example", 8443, V6, V4, 1)
                && !previous.matches("other.example", 443, V6, V4, 1)
                && !previous.matches("voice.example", 443, V4, V6, 1)
                && !previous.matches("voice.example", 443, V6, OTHER_V4, 1)
                && !previous.matches("voice.example", 443, V6, V6, 1), "feedback escaped scope");
        for (Backup scenario : Backup.values()) {
            boolean latePrimary = scenario == Backup.NEAR_MISS || scenario == Backup.LONG_WAIT;
            CountDownLatch standbyTls = new CountDownLatch(1);
            CountDownLatch secondStarted = new CountDownLatch(1), firstTls = new CountDownLatch(1);
            CountDownLatch secondConnected = new CountDownLatch(1);
            AtomicInteger tls = new AtomicInteger();
            AtomicLong now = new AtomicLong(), tlsStartedNs = new AtomicLong();
            Network routes = new Network(V6, V4) {
                @Override Socket socket() {
                    int index = sockets.size();
                    Socket socket = new Socket() {
                        @Override public void setTcpNoDelay(boolean value) {}
                        @Override public void connect(SocketAddress remote, int timeout) throws IOException {
                            attempts.add(((InetSocketAddress)remote).getAddress());
                            try {
                                if (index == 0) check(secondStarted.await(1, TimeUnit.SECONDS), "missing second dial");
                                if (index == 1) {
                                    secondStarted.countDown();
                                    check(firstTls.await(1, TimeUnit.SECONDS), "first TLS not started");
                                    if (scenario == Backup.FAILED) throw new IOException("unreachable");
                                    if (scenario == Backup.STUCK) waitUntilClosed(this);
                                    now.set(120);
                                    secondConnected.countDown();
                                }
                            } catch (InterruptedException interrupted) { throw new IOException(interrupted); }
                        }
                    };
                    sockets.add(socket);
                    return socket;
                }
                @Override Socket secure(Socket tcp, String host, int port) throws IOException {
                    check("voice.example".equals(host) && port == 443, "changed origin");
                    tls.incrementAndGet();
                    if (tcp == sockets.get(0)) {
                        tlsStartedNs.set(System.nanoTime());
                        firstTls.countDown();
                        if (scenario == Backup.FAST_PRIMARY) return tcp;
                        if (latePrimary) {
                            try { check(standbyTls.await(1, TimeUnit.SECONDS), "no standby TLS"); }
                            catch (InterruptedException e) { throw new IOException(e); }
                            now.addAndGet(scenario == Backup.LONG_WAIT ? 1000 : 999);
                            return tcp;
                        }
                        waitUntilClosed(tcp);
                    }
                    check(System.nanoTime() - tlsStartedNs.get() >= TimeUnit.MILLISECONDS.toNanos(320), "premature hedge");
                    if (scenario == Backup.REJECTED) throw new SSLHandshakeException("untrusted");
                    if (latePrimary) {
                        standbyTls.countDown();
                        waitUntilClosed(tcp);
                    }
                    now.set(scenario == Backup.SLOW_REDIAL ? 1120 : 610);
                    return tcp;
                }
            };
            check(routes.slow.get() == null, "feedback leaked into another network");
            if (scenario == Backup.FAST_REDIAL || scenario == Backup.SLOW_REDIAL) routes.slow.set(previous);
            // For a retained winner, separate the TCP timestamp from the
            // later TLS attempt. Advancing the clock must not move ws-tcp.
            try (VoiceTransport transport = new VoiceTransport(ENDPOINT, (k,t) -> {}, routes, () ->
                    scenario == Backup.CONNECTED && now.compareAndSet(120, 470) ? 120 : now.get())) {
                transport.preconnect();
                if (scenario == Backup.CANCEL) {
                    check(secondConnected.await(1, TimeUnit.SECONDS), "backup never connected");
                    transport.close();
                    check(!transport.rejected(ENDPOINT) && tls.get() == 1, "late TLS after close");
                } else if (scenario == Backup.REJECTED) {
                    try { transport.connect(); throw new AssertionError("TLS rejection ignored"); }
                    catch (IOException e) { check(transport.rejected(ENDPOINT), "TLS rejection lost"); }
                    check(routes.sockets.size() == 2 && tls.get() == 2, "unexpected redial on rejection");
                } else {
                    Socket winner = transport.connect();
                    int index = scenario == Backup.FAST_PRIMARY || latePrimary ? 0 : scenario == Backup.CONNECTED ? 1 : 2;
                    check(winner == routes.sockets.get(index) && !winner.isClosed(),
                            scenario + " lost the usable TCP connection " + routes.attempts);
                    check(tls.get() == (scenario == Backup.FAST_PRIMARY ? 1 : 2) && routes.sockets.size() == Math.max(2, index + 1),
                            "unexpected candidate count " + scenario);
                    for (Socket s : routes.sockets) check(s == winner || s.isClosed(), "loser still open");
                    if (scenario == Backup.CONNECTED) {
                        List<String> times = new CopyOnWriteArrayList<>();
                        transport.reportTimes((name, ms) -> times.add(name + "=" + ms));
                        check(times.equals(Arrays.asList("ws-dns=0","ws-tcp=120","ws-tls-start=470","ws-tls=610")),
                                "incorrect timing " + times);
                    }
                }
            }
            if (scenario == Backup.LONG_WAIT) {
                check(routes.slow.get().matches("voice.example", 443, V6, V4, 1120), "slow pair not recorded");
            } else if (scenario == Backup.FAST_REDIAL) {
                check(routes.slow.get() == previous, "feedback expiry moved on reuse");
            } else check(routes.slow.get() == null, "unexpected route penalty " + scenario);
            routes.allClosed();
        }
    }

    private static void hedgeFailures() throws Exception {
        CountDownLatch secondHandshake = new CountDownLatch(1);
        Network rejected = new Network(V4, V4) {
            @Override Socket secure(Socket tcp, String host, int port) throws IOException {
                if (tcp == sockets.get(0)) {
                    try { check(secondHandshake.await(2, TimeUnit.SECONDS), "no backup"); }
                    catch (InterruptedException e) { throw new IOException(e); }
                    throw new SSLHandshakeException("untrusted");
                }
                secondHandshake.countDown();
                waitUntilClosed(tcp);
                throw new AssertionError();
            }
        };
        try (VoiceTransport t = rejected.transport()) {
            try { t.connect(); throw new AssertionError("ignored certificate failure"); }
            catch (IOException expected) { check(t.rejected(ENDPOINT), "TLS error misclassified"); }
            t.reportTimes((k, timestamp) -> { throw new AssertionError("reported invalid handshake"); });
            check(rejected.stages.equals(Arrays.asList("ws-dns")), "invalid TLS reported success");
            rejected.allClosed();
        }

        CountDownLatch losingHandshake = new CountDownLatch(1), wrapperClosed = new CountDownLatch(1);
        Network late = new Network(V4) {
            @Override Socket secure(Socket tcp, String host, int port) throws IOException {
                if (tcp == sockets.get(0)) {
                    try { check(losingHandshake.await(2, TimeUnit.SECONDS), "missing other handshake"); }
                    catch (InterruptedException e) { throw new IOException(e); }
                    return tcp;
                }
                losingHandshake.countDown();
                try { waitUntilClosed(tcp); } catch (IOException expected) { /* race already settled */ }
                return new Socket() {
                    @Override public void close() throws IOException { super.close(); wrapperClosed.countDown(); }
                };
            }
        };
        try (VoiceTransport t = late.transport()) {
            Socket chosen = t.connect();
            check(chosen == late.sockets.get(0), "lost successful first handshake");
            check(wrapperClosed.await(1, TimeUnit.SECONDS), "late TLS wrapper leaked");
            check(!chosen.isClosed() && !t.rejected(ENDPOINT), "late TLS changed winning state");
        }
        late.allClosed();

        CountDownLatch creationFailed = new CountDownLatch(1);
        Network changed = new Network(V4) {
            @Override Socket socket() throws IOException {
                if (sockets.isEmpty()) return super.socket();
                creationFailed.countDown();
                throw new IOException("cannot bind extra socket");
            }
            @Override Socket secure(Socket tcp, String host, int port) throws IOException {
                try { check(creationFailed.await(2, TimeUnit.SECONDS), "no backup attempted"); }
                catch (InterruptedException failed) { throw new IOException(failed); }
                return tcp;
            }
        };
        try (VoiceTransport t = changed.transport()) {
            check(t.connect() == changed.sockets.get(0), "optional socket failure cancelled healthy TLS");
            check(!t.rejected(ENDPOINT), "failed socket binding marked as TLS rejection");
        }
        changed.allClosed();
    }

    public static void main(String[] args) throws Exception {
        // Simulate a failed control write followed by a queued audio send,
        // before the main thread has processed the disconnection.
        DoubaoRealtimeClient client = new DoubaoRealtimeClient();
        java.lang.reflect.Field output = DoubaoRealtimeClient.class.getDeclaredField("out");
        output.setAccessible(true);
        java.io.ByteArrayOutputStream wire = new java.io.ByteArrayOutputStream();
        output.set(client, wire);
        check(!client.sendText("revoked", () -> false) && wire.size() == 0,
                "screen observation written after revocation");
        check(client.sendText("current", () -> true) && wire.size() > 0,
                "revocation broke later authorized writes");
        output.set(client, new java.io.OutputStream() {
            @Override public void write(int b) throws IOException {
                if ((b & 0x0f) == 1) throw new IOException("control write failed");
                throw new AssertionError("wrote audio after failed control frame");
            }
        });
        check(!client.sendText("control"), "missed control failure");
        check(!client.sendBinary(new byte[1280], () -> true), "sent on a broken stream");
        client.close();

        java.net.HttpURLConnection request = new java.net.HttpURLConnection(new java.net.URL("https://test.invalid")) {
            @Override public void disconnect() {}
            @Override public boolean usingProxy() { return false; }
            @Override public void connect() { throw new AssertionError("unexpected network"); }
        };
        VoiceTicketHttp.configure(request);
        check(request.getConnectTimeout() >= 1500 && request.getConnectTimeout() <= 3000,
                "working route needs a TCP retransmission budget");
        check(!request.getInstanceFollowRedirects() && "POST".equals(request.getRequestMethod()),
                "no ticket forwarding");
        for (String url : new String[]{"http://test.invalid", "https://user@test.invalid"}) {
            try { VoiceTicketHttp.open(null, new java.net.URL(url)); throw new AssertionError("unsafe URL"); }
            catch (IOException expected) {}
        }

        Network dual = new Network(V6, V6_OTHER, V4);
        AtomicLong elapsedClock = new AtomicLong();
        try (VoiceTransport t = new VoiceTransport(ENDPOINT, (k, when) -> dual.stages.add(k), dual, elapsedClock::get)) {
            long start = System.nanoTime();
            t.preconnect();
            check(dual.secured.await(1200, TimeUnit.MILLISECONDS), "failed to race IPv4 against black-holed IPv6");
            long elapsed = TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - start);
            check(elapsed >= 60 && elapsed < 190, "dual-stack stagger, ms=" + elapsed);
            check(dual.noDelay, "TCP_NODELAY missing");
            check(t.reusable(URI.create("wss://VOICE.example:443/other?session=1")), "origin mismatch");
            check(!t.reusable(URI.create("wss://other.example/path")), "cross-host reuse");
            check(!t.reusable(URI.create("wss://voice.example:8443/path")), "cross-port reuse");
            check(!t.reusable(URI.create("ws://voice.example/path")), "insecure reuse");
            Socket result = t.connect();
            elapsedClock.set(20000);
            check(!t.reusable(ENDPOINT), "stale warm socket");
            check(dual.attempts.equals(Arrays.asList(V6, V4)), "address families did not alternate");
            check(dual.sockets.get(0).isClosed() && !result.isClosed(), "did not retain only winner");
            check(dual.handshakes == 1 && dual.stages.equals(Arrays.asList("ws-dns", "ws-tcp", "ws-tls")),
                    "duplicate handshake or unknown stage");
        }
        dual.allClosed();

        Network single = new Network(V4);
        try (VoiceTransport t = single.transport()) {
            check(!t.connect().isClosed() && single.handshakes == 1, "IPv4-only failed");
        }
        single.allClosed();
        stalledTcp();
        stalledHandshakes();
        sparseRoutes();
        tlsBackupRoute();
        unreachableTlsBackup();
        simultaneousDials();
        hedgeFailures();

        Network broken = new Network(V6_OTHER, V6_OTHER);
        try (VoiceTransport t = broken.transport()) {
            try { t.connect(); throw new AssertionError("accepted failed TCP connections"); }
            catch (IOException expected) { check(broken.attempts.size() == 2, "skipped fallback"); }
            check(!t.reusable(ENDPOINT), "failed warmup considered reusable");
        }
        broken.allClosed();

        Network tlsFailure = new Network(V4, V4) {
            @Override Socket secure(Socket tcp, String host, int port) throws IOException {
                throw new IOException("TLS rejected");
            }
        };
        try (VoiceTransport t = tlsFailure.transport()) {
            try { t.connect(); throw new AssertionError("accepted TLS failure"); }
            catch (IOException expected) {
                check(tlsFailure.attempts.size() == 1, "retried another IP after TLS rejection");
                check(!t.reusable(ENDPOINT), "failed TLS reused");
                check(t.rejected(ENDPOINT) && !t.rejected(URI.create("wss://other.example:443/x")),
                        "reject only the failing origin");
            }
            tlsFailure.allClosed();
        }

        CountDownLatch handshaking = new CountDownLatch(1);
        Network pending = new Network(V4) {
            @Override Socket secure(Socket tcp, String host, int port) throws IOException {
                handshaking.countDown();
                try { Thread.sleep(5000); }
                catch (InterruptedException cancelled) { throw new IOException(cancelled); }
                throw new AssertionError("TLS was not cancelled");
            }
        };
        VoiceTransport warmup = pending.transport();
        warmup.preconnect();
        check(handshaking.await(1, TimeUnit.SECONDS), "missing speculative handshake");
        warmup.close();
        pending.allClosed();
        check(!warmup.reusable(ENDPOINT), "cancelled TLS usable");

        Network cancelled = new Network(V6, V4);
        VoiceTransport t = cancelled.transport();
        t.preconnect();
        check(cancelled.started.await(1, TimeUnit.SECONDS), "missing TCP attempt");
        t.close();
        try { t.connect(); throw new AssertionError("connected after cancellation"); }
        catch (IOException expected) { check(cancelled.handshakes == 0, "TLS after cancellation"); }
        cancelled.allClosed();
        System.out.println("Voice transport checks passed");
    }
}
