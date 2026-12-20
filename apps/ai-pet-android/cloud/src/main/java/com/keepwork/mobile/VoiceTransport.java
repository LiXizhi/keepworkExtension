package com.keepwork.mobile;

import java.io.Closeable;
import java.io.IOException;
import java.net.Inet4Address;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.net.URI;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.CancellationException;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.ExecutorCompletionService;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.FutureTask;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;
import java.util.function.BiConsumer;
import java.util.function.Consumer;
import java.util.function.LongSupplier;
import javax.net.ssl.SSLParameters;
import javax.net.ssl.SSLSocket;
import javax.net.ssl.SSLSocketFactory;

/** One cancellable connection to a WSS origin. No ticket, HTTP or application data. */
final class VoiceTransport implements Closeable {
    private static final int MAX_TCP = 4;
    private static final long STAGGER_MS = 80;
    private static final long HEDGE_MS = 350;
    private static final long SLOW_BACKUP_MS = 1000;
    static final int PENDING_MS = 6000;
    private static final int MAX_IDLE_MS = 15000, MAX_TOTAL_MS = 20000;
    private static final long NO_TLS = Long.MIN_VALUE;

    static class Network {
        // A bound Android network can span calls. Unbound dialers are new for
        // every attempt, so feedback cannot cross unknown networks.
        final AtomicReference<SlowPair> slow = new AtomicReference<>();

        void remember(SlowPair pair, long now, boolean restoring) {
            long left = pair.remaining(now);
            if (left <= 0) return;
            if (restoring) {
                if (!slow.compareAndSet(null, pair)) return;
            } else slow.set(pair);
            expireAfter(pair, left);
        }

        // Only Android's shared bound dialer outlives a single attempt.
        void expireAfter(SlowPair pair, long delayMs) {}

        InetAddress[] resolve(String host) throws IOException { return InetAddress.getAllByName(host); }
        Socket socket() throws IOException { return new Socket(); }

        Socket secure(Socket tcp, String host, int port) throws IOException {
            SSLSocketFactory factory = (SSLSocketFactory) SSLSocketFactory.getDefault();
            SSLSocket ssl = (SSLSocket) factory.createSocket(tcp, host, port, true);
            ssl.setSoTimeout(8000);
            SSLParameters params = ssl.getSSLParameters();
            params.setEndpointIdentificationAlgorithm("HTTPS");
            ssl.setSSLParameters(params);
            ssl.startHandshake();
            return ssl;
        }
    }

    // Retain only the last unsuccessful route choice, never credentials,
    // paths or socket objects. Do not change DNS or the first TCP attempt.
    static final class SlowPair {
        private final String host;
        private final int port;
        private final InetAddress first, second;
        private final long observedAt;

        SlowPair(String host, int port, InetAddress first, InetAddress second, long observedAt) {
            this.host = host;
            this.port = port;
            this.first = first;
            this.second = second;
            this.observedAt = observedAt;
        }

        long remaining(long now) { return now < observedAt ? 0 : 30000 - (now - observedAt); }

        boolean matches(String name, int service, InetAddress a, InetAddress b, long now) {
            return remaining(now) > 0 && port == service
                    && host.equalsIgnoreCase(name) && !a.equals(b) && first.equals(a) && second.equals(b);
        }
    }

    private final String host;
    private final int port;
    private final BiConsumer<String, Long> stage;
    private final LongSupplier clock;
    private final Network network;
    private final FutureTask<Socket> result = new FutureTask<>(this::open);
    private final List<Socket> sockets = new ArrayList<>();
    private final long createdAt;
    private long dnsAt, tcpAt, heldTlsStart = NO_TLS;
    private volatile long tlsAt = NO_TLS;
    private volatile boolean closed;
    private volatile boolean tlsRejected;

    VoiceTransport(URI uri, Consumer<String> stage, Network network) throws IOException {
        this(uri, (label, when) -> stage.accept(label), network, () -> TimeUnit.NANOSECONDS.toMillis(System.nanoTime()));
    }

    VoiceTransport(URI uri, BiConsumer<String, Long> stage, Network network, LongSupplier clock) throws IOException {
        if (!"wss".equalsIgnoreCase(uri.getScheme()) || uri.getHost() == null)
            throw new IOException("无效的语音服务地址");
        host = uri.getHost();
        port = port(uri);
        this.stage = stage;
        this.network = network;
        this.clock = clock;
        createdAt = clock.getAsLong();
    }

    private static int port(URI uri) { return uri.getPort() > 0 ? uri.getPort() : 443; }

    private boolean sameOrigin(URI uri) {
        return "wss".equalsIgnoreCase(uri.getScheme())
                && host.equalsIgnoreCase(uri.getHost()) && port == port(uri);
    }

    boolean rejected(URI uri) { return tlsRejected && sameOrigin(uri); }

    boolean handshakeComplete() { return tlsAt != NO_TLS; }

    String expiryReason() {
        if (tlsRejected) return "warm-rejected";
        return result.isDone() && !handshakeComplete() ? "warm-failed" : "warm-expired";
    }

    // Publish only a complete winning route. A zero timestamp is legitimate
    // when the connection was prepared before the click.
    void reportTimes(BiConsumer<String, Long> to) {
        if (!handshakeComplete()) return;
        to.accept("ws-dns", dnsAt);
        to.accept("ws-tcp", tcpAt);
        if (heldTlsStart != NO_TLS) to.accept("ws-tls-start", heldTlsStart);
        to.accept("ws-tls", tlsAt);
    }

    // The idle window starts with the winning handshake. Include device sleep
    // in both deadlines and recheck them after waiting for the ticket.
    long remainingMs(boolean unclaimed) {
        long ready = tlsAt;
        long now = clock.getAsLong();
        long total = MAX_TOTAL_MS - (now - createdAt);
        if (ready == NO_TLS) return unclaimed ? PENDING_MS - (now - createdAt) : total;
        if (unclaimed && ready - createdAt >= PENDING_MS) return 0;
        return Math.min(total, MAX_IDLE_MS - (now - ready));
    }

    boolean reusable(URI uri) {
        return !closed && !tlsRejected && sameOrigin(uri) && remainingMs(false) > 0
                && (!result.isDone() || handshakeComplete());
    }

    void preconnect() {
        Thread t = new Thread(result, "kw-voice-preconnect");
        t.setDaemon(true);
        t.start();
    }

    Socket connect() throws IOException {
        // FutureTask.run is a no-op if preconnect already started.
        result.run();
        try {
            return result.get();
        } catch (InterruptedException interrupted) {
            Thread.currentThread().interrupt();
            throw new IOException(interrupted);
        } catch (ExecutionException | CancellationException failed) {
            throw new IOException("语音连接失败", failed);
        }
    }

    private static final class Candidate {
        final InetAddress address;
        final long startedNs = System.nanoTime();
        Socket socket;
        long tcpAt, tlsAt;
        volatile long heldTlsStart = NO_TLS;

        Candidate(InetAddress address, Socket socket) {
            this.address = address;
            this.socket = socket;
        }
    }

    private Socket open() throws IOException, InterruptedException, ExecutionException {
        ExecutorService pool = Executors.newFixedThreadPool(MAX_TCP);
        try {
            InetAddress[] addresses = network.resolve(host);
            if (closed || addresses.length == 0) throw new IOException("无法解析语音服务地址");
            dnsAt = clock.getAsLong();
            stage.accept("ws-dns", dnsAt);
            Set<InetAddress> attempted = new HashSet<>();
            Standby standby = new Standby();
            Candidate tcp = race(addresses, attempted, pool, standby);
            Candidate winner = verify(tcp, addresses, attempted, pool, standby);
            keepOnly(winner.socket);
            if (closed) throw new IOException("已取消连接");
            // The first TCP socket may lose the TLS race. Publish the actual
            // completion times of the selected path only.
            tcpAt = winner.tcpAt;
            heldTlsStart = winner.heldTlsStart;
            stage.accept("ws-tcp", tcpAt);
            if (heldTlsStart != NO_TLS) stage.accept("ws-tls-start", heldTlsStart);
            stage.accept("ws-tls", winner.tlsAt);
            tlsAt = winner.tlsAt;
            return winner.socket;
        } finally {
            pool.shutdownNow();
            if (!handshakeComplete()) keepOnly(null);
        }
    }

    private Candidate dial(Candidate attempt, int timeout) throws IOException {
        attempt.socket.setTcpNoDelay(true);
        attempt.socket.connect(new InetSocketAddress(attempt.address, port), timeout);
        attempt.tcpAt = clock.getAsLong();
        return attempt;
    }

    private Socket createSocket(boolean optional) throws IOException {
        try { return track(network.socket()); }
        catch (IOException unavailable) {
            // An extra active-network binding may fail while the primary
            // connection is still healthy. Never undo the primary for that.
            if (!optional || closed) throw unavailable;
            return null;
        }
    }

    // Reuse one dial already in flight, without starting a new attempt or
    // waiting for it. Only the coordinator inspects these futures.
    private final class Standby {
        private Future<Candidate> dial;
        private Socket socket;
        private Candidate used;
        private SlowPair skipped;
        private long decisionAt;

        private Candidate connected(Future<Candidate> result) throws InterruptedException {
            if (!result.isDone()) return null;
            try { return result.get(); }
            catch (ExecutionException | CancellationException failedTcp) { return null; }
        }

        void retain(Map<Future<Candidate>, Candidate> pending) throws InterruptedException {
            for (Map.Entry<Future<Candidate>, Candidate> entry : pending.entrySet()) {
                Future<Candidate> next = entry.getKey();
                if (!next.isDone()) {
                    if (dial == null) dial = next;
                } else if (connected(next) != null) {
                    dial = next;
                    break;
                }
            }
            for (Map.Entry<Future<Candidate>, Candidate> entry : pending.entrySet()) {
                if (entry.getKey() == dial) socket = entry.getValue().socket;
                else discard(entry.getValue().socket);
            }
        }

        Candidate takeReady(Candidate first) throws InterruptedException {
            if (dial == null) return null;
            Candidate ready = connected(dial);
            if (ready == null || socket.isClosed()) {
                discard(socket);
                return null;
            }
            decisionAt = clock.getAsLong();
            SlowPair previous = network.slow.get();
            if (previous != null && previous.matches(host, port, first.address, ready.address, decisionAt)
                    && network.slow.compareAndSet(previous, null)) {
                skipped = previous;
                discard(socket);
                return null;
            }
            used = ready;
            return ready;
        }

        void finished(Candidate first, Candidate winner) {
            if (closed || tlsRejected) return;
            if (skipped != null && winner != first && winner.tlsAt - decisionAt < SLOW_BACKUP_MS) {
                // The fresh dial was useful. Keep the original expiry, never
                // extend it. A slow fallback instead forgets this preference.
                network.remember(skipped, clock.getAsLong(), true);
            } else if (used != null && first == winner && !first.address.equals(used.address)) {
                long start = used.heldTlsStart;
                if (start != NO_TLS && winner.tlsAt - start >= SLOW_BACKUP_MS)
                    network.remember(new SlowPair(host, port, first.address, used.address, winner.tlsAt),
                            clock.getAsLong(), false);
            }
        }
    }

    // Alternate address families, moving on immediately after a TCP failure.
    private Candidate race(InetAddress[] addresses, Set<InetAddress> attempted, ExecutorService pool, Standby standby)
            throws IOException, InterruptedException, ExecutionException {
        ArrayDeque<InetAddress> primary = new ArrayDeque<>(), other = new ArrayDeque<>();
        for (InetAddress address : addresses)
            (address.getClass() == addresses[0].getClass() ? primary : other).add(address);
        ArrayDeque<InetAddress> order = new ArrayDeque<>();
        while (!primary.isEmpty() || !other.isEmpty()) {
            if (!primary.isEmpty()) order.add(primary.remove());
            if (!other.isEmpty()) order.add(other.remove());
        }
        ExecutorCompletionService<Candidate> completed = new ExecutorCompletionService<>(pool);
        Map<Future<Candidate>, Candidate> pending = new LinkedHashMap<>();
        boolean canHedge = true;
        while (!closed) {
            if (!order.isEmpty() && pending.size() < MAX_TCP) {
                InetAddress remote = order.remove();
                Socket tcp = createSocket(!pending.isEmpty());
                if (tcp == null) {
                    canHedge = false;
                    continue;
                }
                int timeout = order.isEmpty() ? 8000 : 1500;
                Candidate attempt = new Candidate(remote, tcp);
                attempted.add(remote);
                pending.put(completed.submit(() -> dial(attempt, timeout)), attempt);
            }
            Future<Candidate> done;
            if (!order.isEmpty() && pending.size() < MAX_TCP) {
                done = completed.poll(STAGGER_MS, TimeUnit.MILLISECONDS);
            } else if (canHedge && order.isEmpty() && pending.size() < MAX_TCP) {
                // A large DNS answer can still leave a single working path.
                // Prefer the oldest pending IPv4, and count its elapsed wait
                // even when other candidates have failed in the meantime.
                Candidate backup = pending.values().iterator().next();
                for (Candidate attempt : pending.values()) {
                    if (attempt.address instanceof Inet4Address) {
                        backup = attempt;
                        break;
                    }
                }
                long remaining = TimeUnit.MILLISECONDS.toNanos(HEDGE_MS) - (System.nanoTime() - backup.startedNs);
                done = completed.poll(Math.max(0, remaining), TimeUnit.NANOSECONDS);
                if (done == null) {
                    order.add(backup.address);
                    canHedge = false;
                }
            } else {
                done = completed.take();
            }
            if (done == null) continue;
            Candidate finished = pending.remove(done);
            try {
                Candidate first = done.get();
                standby.retain(pending);
                return first;
            }
            catch (ExecutionException failed) {
                discard(finished.socket);
                if (pending.isEmpty() && order.isEmpty()) throw failed;
            }
        }
        throw new IOException("已取消连接");
    }

    private Candidate handshake(Candidate attempt) throws IOException {
        if (closed) throw new IOException("已取消连接");
        Socket secure = network.secure(attempt.socket, host, port);
        attempt.tlsAt = clock.getAsLong();
        synchronized (this) {
            // A competing path or close() may already have removed the TCP
            // socket while the TLS wrapper was completing on another thread.
            if (!sockets.remove(attempt.socket)) {
                secure.close();
                throw new IOException("已取消连接");
            }
            attempt.socket = track(secure);
        }
        return attempt;
    }

    private void startBackup(ExecutorCompletionService<Candidate> secured, InetAddress remote)
            throws IOException {
        Socket tcp = createSocket(true);
        if (tcp == null) return;
        secured.submit(() -> {
            Candidate second;
            try { second = dial(new Candidate(remote, tcp), 1500); }
            catch (IOException failedTcp) { discard(tcp); return null; }
            return handshake(second);
        });
    }

    private Candidate verify(Candidate first, InetAddress[] addresses, Set<InetAddress> attempted,
                             ExecutorService pool, Standby standby)
            throws IOException, InterruptedException, ExecutionException {
        ExecutorCompletionService<Candidate> secured = new ExecutorCompletionService<>(pool);
        Future<Candidate> primary = secured.submit(() -> handshake(first));
        Future<Candidate> done = secured.poll(HEDGE_MS, TimeUnit.MILLISECONDS);
        InetAddress alternate = first.address;
        if (done == null) {
            Candidate connected = standby.takeReady(first);
            if (connected != null) {
                if (!primary.isDone() && !closed) secured.submit(() -> {
                    connected.heldTlsStart = clock.getAsLong();
                    return handshake(connected);
                });
            } else {
                // Never wait for a stalled dial. Preserve the existing fallback
                // when there is no connected alternative at the hedge deadline.
                for (InetAddress address : addresses) {
                    if (address.getClass() == first.address.getClass() && !attempted.contains(address)) {
                        alternate = address;
                        break;
                    }
                }
                if (!primary.isDone() && !closed) startBackup(secured, alternate);
            }
            done = secured.take();
        }
        try {
            Candidate selected = done.get();
            // Only a failed TCP dial returns null. The unused TLS attempt can
            // still race the stalled handshake on the known reachable address.
            if (selected == null && !alternate.equals(first.address) && !closed && !primary.isDone()) {
                startBackup(secured, first.address);
                selected = secured.take().get();
            }
            if (selected == null) selected = secured.take().get();
            standby.finished(first, selected);
            return selected;
        } catch (ExecutionException failed) {
            // Never treat a failed TLS handshake as an address selection hint.
            tlsRejected = !closed;
            throw failed;
        }
    }

    private synchronized Socket track(Socket socket) throws IOException {
        if (closed) {
            socket.close();
            throw new IOException("已取消连接");
        }
        sockets.add(socket);
        return socket;
    }

    private synchronized void discard(Socket socket) {
        if (sockets.remove(socket)) {
            try { socket.close(); } catch (IOException ignored) {}
        }
    }

    private synchronized void keepOnly(Socket winner) {
        for (Socket socket : sockets) {
            if (socket != winner || closed) {
                try { socket.close(); } catch (IOException ignored) {}
            }
        }
        sockets.clear();
        if (winner != null && !closed) sockets.add(winner);
    }

    @Override public synchronized void close() {
        closed = true;
        result.cancel(true);
        keepOnly(null);
    }
}
