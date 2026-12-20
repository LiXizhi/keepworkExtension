package com.keepwork.mobile;

import java.io.DataInputStream;
import java.io.IOException;
import java.io.OutputStream;
import java.net.InetAddress;
import java.net.Socket;
import java.net.SocketAddress;
import java.net.SocketTimeoutException;
import java.net.URI;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.Arrays;
import java.util.Base64;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;
import javax.net.ssl.SSLServerSocket;
import javax.net.ssl.SSLServerSocketFactory;
import javax.net.ssl.SSLSocket;

/** Transport integration only. The gateway, ticket, readiness and sound source are test inputs. */
public final class VoiceLoopbackTest {
    private static final int TIMEOUT = 5000;
    private static final String PATH = "/voice/v1/realtime";
    private static final String QUERY = "?ticket=fixture&task_id=local&session_init=client";
    private static final String CREATE = "{\"type\":\"session.create\"}";
    private enum Scenario { STALLED_TLS, STANDBY_TLS, CANCEL, BAD_ACCEPT, COLD, WARM, HANDOFF, BOUND_CLICK }
    private enum Fallback { HANDOFF_EOF, NETWORK_CHANGE, BOUND_CLICK_CHANGED, WAITING_FOR_TICKET_EOF, EXPIRED_AT_TICKET, EXPIRED_AT_UPGRADE }

    private static void check(boolean ok, String message) {
        if (!ok) throw new AssertionError(message);
    }

    private static final class Events implements DoubaoRealtimeClient.Listener {
        final BlockingQueue<String> events = new LinkedBlockingQueue<>();
        public void onOpen() { events.add("open"); }
        public void onTextMessage(String text) { events.add(text); }
        public void onClosed(int status, String reason) { events.add("closed"); }
        public void onError(String message) { events.add("error"); }

        void expect(String event) throws InterruptedException {
            String received = events.poll(TIMEOUT, TimeUnit.MILLISECONDS);
            check(event.equals(received), "expected " + event + ", received " + received);
        }
    }

    // A timed read also fails on premature EOF. available() alone cannot see buffered TLS records.
    private static void expectIdle(SSLSocket peer) throws Exception {
        peer.setSoTimeout(100);
        try {
            int unexpected = peer.getInputStream().read();
            throw new AssertionError(unexpected < 0 ? "peer closed early" : "unexpected application byte");
        } catch (SocketTimeoutException expected) {
            // No plaintext after TLS until the explicit connect.
        } finally {
            peer.setSoTimeout(TIMEOUT);
        }
    }

    private static void upgrade(DataInputStream in, OutputStream out, int port, boolean valid) throws Exception {
        StringBuilder header = new StringBuilder();
        while (header.length() < 4096) {
            header.append((char) in.readUnsignedByte());
            int n = header.length();
            if (n >= 4 && header.substring(n - 4).equals("\r\n\r\n")) break;
        }
        String request = header.toString();
        check(request.endsWith("\r\n\r\n"), "unterminated upgrade");
        check(request.startsWith("GET " + PATH + QUERY + " HTTP/1.1\r\n"), "wrong upgrade path");
        check(request.contains("\r\nHost: 127.0.0.1:" + port + "\r\n"), "wrong origin");
        check(request.contains("\r\nUpgrade: websocket\r\n"), "missing upgrade");
        String key = null;
        for (String line : request.split("\r\n")) {
            if (line.startsWith("Sec-WebSocket-Key: ")) key = line.substring("Sec-WebSocket-Key: ".length());
        }
        check(key != null && Base64.getDecoder().decode(key).length == 16, "invalid nonce");
        byte[] digest = MessageDigest.getInstance("SHA-1").digest(
                (key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").getBytes(StandardCharsets.US_ASCII));
        if (!valid) digest[0] ^= 1;
        String response = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
                + "Sec-WebSocket-Accept: " + Base64.getEncoder().encodeToString(digest) + "\r\n\r\n";
        out.write(response.getBytes(StandardCharsets.US_ASCII));
        out.flush();
    }

    private static void event(OutputStream out, Events events, String type) throws Exception {
        String message = "{\"type\":\"" + type + "\"}";
        byte[] payload = message.getBytes(StandardCharsets.UTF_8);
        check(payload.length < 126, "fixture requires a short text frame");
        out.write(0x81);
        out.write(payload.length);
        out.write(payload);
        out.flush();
        events.expect(message);
    }

    private static void expectFrame(DataInputStream in, int opcode, byte[] expected) throws Exception {
        check(in.readUnsignedByte() == (0x80 | opcode), "unexpected frame or opcode");
        int header = in.readUnsignedByte();
        check((header & 0x80) != 0, "unmasked client frame");
        int length = header & 0x7f;
        if (length == 126) length = in.readUnsignedShort();
        check(length == expected.length, "wrong payload length");
        byte[] mask = new byte[4], payload = new byte[length];
        in.readFully(mask);
        in.readFully(payload);
        for (int i = 0; i < length; i++) payload[i] ^= mask[i % 4];
        check(Arrays.equals(payload, expected), "control mismatch or non-silent PCM");
    }

    // Force two simultaneous dials to the same loopback listener. The first
    // finishes TCP just before the second. TLS and all I/O are real.
    private static final class TwoDials extends VoiceTransport.Network {
        private final CountDownLatch first = new CountDownLatch(1), second = new CountDownLatch(1);
        private final CountDownLatch securing = new CountDownLatch(1);
        private int sockets;

        @Override InetAddress[] resolve(String host) throws IOException {
            InetAddress local = InetAddress.getByName("127.0.0.1");
            return new InetAddress[]{local, local};
        }
        private void await(CountDownLatch ready) throws IOException {
            try { check(ready.await(TIMEOUT, TimeUnit.MILLISECONDS), "missing concurrent dial"); }
            catch (InterruptedException interrupted) { throw new IOException(interrupted); }
        }
        @Override Socket socket() {
            int index = ++sockets;
            check(index <= 2, "redial instead of keeping the connected TCP");
            return new Socket() {
                @Override public void connect(SocketAddress remote, int timeout) throws IOException {
                    if (index == 2) TwoDials.this.await(first);
                    super.connect(remote, timeout);
                    if (index == 1) {
                        first.countDown();
                        TwoDials.this.await(second);
                    } else {
                        second.countDown();
                        TwoDials.this.await(securing);
                    }
                }
            };
        }
        @Override Socket secure(Socket tcp, String host, int port) throws IOException {
            securing.countDown();
            return super.secure(tcp, host, port);
        }
    }

    private static void run(SSLServerSocket server, Scenario scenario) throws Exception {
        long start = System.nanoTime();
        long handshakeMs = -1;
        List<String> stages = new CopyOnWriteArrayList<>();
        DoubaoRealtimeClient client = new DoubaoRealtimeClient((label, when) -> stages.add(label), System::currentTimeMillis);
        Events events = new Events();
        String url = BuildConfig.REALTIME_WS_URL + QUERY;
        VoiceTransport pending = scenario == Scenario.HANDOFF
                ? new VoiceTransport(URI.create(BuildConfig.REALTIME_WS_URL), name -> {}, new VoiceTransport.Network())
                : null;
        server.setSoTimeout(TIMEOUT);
        try {
            boolean cold = scenario == Scenario.COLD || scenario == Scenario.STALLED_TLS;
            if (cold) client.connect(url, events);
            else if (pending != null) pending.preconnect();
            else if (scenario == Scenario.STANDBY_TLS) client.preconnect(null, () -> true, new TwoDials());
            else if (scenario == Scenario.BOUND_CLICK) client.preconnect(null, () -> true, new VoiceTransport.Network());
            else client.preconnect(null, () -> true);
            // Hold the first TLS handshake until the bounded backup wins.
            // The losing route must be closed without ever upgrading.
            boolean stalls = scenario == Scenario.STALLED_TLS || scenario == Scenario.STANDBY_TLS;
            try (SSLSocket stalled = stalls ? (SSLSocket) server.accept() : null;
                 SSLSocket peer = (SSLSocket) server.accept()) {
                peer.setSoTimeout(TIMEOUT);
                peer.startHandshake();
                handshakeMs = TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - start);
                if (stalled != null) {
                    check(handshakeMs >= 350, "unexpected early backup");
                    stalled.setSoTimeout(TIMEOUT);
                    try {
                        stalled.startHandshake();
                        throw new AssertionError("losing route finished TLS");
                    } catch (javax.net.ssl.SSLException | java.net.SocketException expected) {
                        // A timeout here would indicate the client kept a loser open.
                    }
                }
                DataInputStream in = new DataInputStream(peer.getInputStream());
                OutputStream out = peer.getOutputStream();
                check(!client.isOpen(), "TCP or TLS treated as verified upgrade");
                if (!cold) {
                    expectIdle(peer);
                    if (pending != null) {
                        client.preconnect(pending, () -> true);
                        expectIdle(peer); // handoff must not send an upgrade or a ticket
                    }
                    if (scenario == Scenario.CANCEL) client.close();
                    // Also exercise a late ticket after cancellation.
                    client.connect(url, events);
                }
                if (scenario == Scenario.CANCEL) {
                    check(in.read() == -1 && events.events.isEmpty(), "cancelled preconnect upgraded");
                } else {
                    client.connect(url, events); // duplicate dispatch must not cause a second upgrade
                    upgrade(in, out, server.getLocalPort(), scenario != Scenario.BAD_ACCEPT);
                    if (scenario == Scenario.BAD_ACCEPT) {
                        events.expect("error");
                        check(!client.isOpen(), "bad handshake admitted playback");
                        check(in.read() == -1 && events.events.isEmpty(), "failed upgrade admitted data");
                    } else {
                        events.expect("open");
                        check(client.isOpen(), "missing verified upgrade for playback");
                        VoiceAudio<String,String> audio = new VoiceAudio<>(mic -> {}, player -> {});
                        VoiceAudio.Device<String> input = audio.newRecorder();
                        VoiceAudio.Device<String> output = audio.newPlayer();
                        boolean lateMic = scenario == Scenario.HANDOFF;
                        boolean latePlayer = scenario == Scenario.WARM;
                        VoiceUplink queue = new VoiceUplink();
                        if (!lateMic) {
                            input.prepare(() -> "recorder");
                            check(queue.offer(new byte[1280], 1280), "could not queue silence");
                        }
                        if (!latePlayer) output.prepare(() -> "player");
                        check(!audio.ready(false, !lateMic), "missing handshake gate");
                        check(queue.poll() == null, "premature drain");
                        event(out, events, "gateway.ready");
                        check(client.sendText(CREATE), "session control write failed");
                        expectFrame(in, 1, CREATE.getBytes(StandardCharsets.UTF_8));
                        event(out, events, lateMic ? "session.updated" : "session.created");
                        audio.sessionReady = true;
                        if (lateMic || latePlayer) {
                            check(!audio.ready(false, !lateMic), "admitted missing device");
                            expectIdle(peer);
                            if (lateMic) {
                                input.prepare(() -> "recorder");
                                check(!audio.ready(false, false), "allocation started capture");
                                check(queue.offer(new byte[1280], 1280), "missing late frame");
                            } else {
                                output.prepare(() -> "player");
                            }
                        }
                        check(audio.ready(false, true), "did not admit ready stream");
                        queue.ready();
                        byte[] pcm = queue.poll();
                        check(!client.sendBinary(pcm, () -> false), "stale stream sent");
                        check(client.sendBinary(pcm, () -> audio.ready(false, true)), "audio write failed");
                        expectFrame(in, 2, new byte[1280]);
                        check(queue.poll() == null, "duplicate queued frame");
                        queue.close();
                        audio.close();
                        check(!audio.ready(false, true), "released device still admitted");
                        client.close();
                        check(in.read() == -1, "extra frame after first PCM");
                    }
                }
            }
        } finally {
            client.close();
            if (pending != null) pending.close();
        }
        check(Collections.frequency(stages, "ws-tls") == (scenario == Scenario.CANCEL ? 0 : 1)
                        && !stages.contains("ws-replace"),
                "did not reuse the same TLS connection");
        check(Collections.frequency(stages, "ws-warm-hit") == (scenario == Scenario.HANDOFF ? 1 : 0),
                "wrong handoff count");
        check(Collections.frequency(stages, "ws-tls-start") == (scenario == Scenario.STANDBY_TLS ? 1 : 0),
                "wrong standby count");
        int previous = -1;
        for (String label : new String[]{"ws-upgrade-start","ws-upgrade-written","ws-upgrade-status"}) {
            check(Collections.frequency(stages, label) == (scenario == Scenario.CANCEL ? 0 : 1),
                    "missing or duplicate upgrade stage " + label);
            if (scenario != Scenario.CANCEL) {
                check(stages.indexOf(label) > previous, "out of order " + label);
                previous = stages.indexOf(label);
            }
        }
        check(!client.isOpen(), "closed transport still open");
        boolean opened = scenario != Scenario.CANCEL && scenario != Scenario.BAD_ACCEPT;
        check(Collections.frequency(stages, "ws-upgrade-done") == (opened ? 1 : 0),
                "invalid upgrade completion count");
        server.setSoTimeout(100);
        try (Socket ignored = server.accept()) {
            throw new AssertionError("extra TLS connection in " + scenario + ", first handshake at " + handshakeMs + " ms");
        } catch (SocketTimeoutException expected) {
            // No extra dial after the expected connections.
        }
    }

    private static void fallback(SSLServerSocket server, Fallback scenario) throws Exception {
        List<String> stages = new CopyOnWriteArrayList<>();
        java.util.concurrent.atomic.AtomicLong clock = new java.util.concurrent.atomic.AtomicLong();
        DoubaoRealtimeClient client = new DoubaoRealtimeClient((label, when) -> stages.add(label), clock::get);
        Events events = new Events();
        VoiceTransport pending = scenario == Fallback.WAITING_FOR_TICKET_EOF || scenario == Fallback.BOUND_CLICK_CHANGED ? null
                : new VoiceTransport(URI.create(BuildConfig.REALTIME_WS_URL), (name, when) -> {},
                        new VoiceTransport.Network(), clock::get);
        server.setSoTimeout(TIMEOUT);
        try {
            if (scenario == Fallback.BOUND_CLICK_CHANGED) client.preconnect(null, () -> false, new VoiceTransport.Network());
            else if (pending == null) client.preconnect(null, () -> true);
            else pending.preconnect();
            try (SSLSocket old = (SSLSocket) server.accept()) {
                old.setSoTimeout(TIMEOUT);
                old.startHandshake();
                expectIdle(old);
                if (pending != null) {
                    pending.connect(); // TLS ready at elapsed 0, before ticket delivery.
                    client.preconnect(pending, () -> {
                        if (scenario == Fallback.EXPIRED_AT_UPGRADE) clock.addAndGet(7500);
                        return scenario != Fallback.NETWORK_CHANGE;
                    });
                }
                if (scenario == Fallback.EXPIRED_AT_TICKET) clock.set(15000);
                if (scenario == Fallback.HANDOFF_EOF || scenario == Fallback.WAITING_FOR_TICKET_EOF)
                    old.shutdownOutput();  // close_notify before the Upgrade
                client.connect(BuildConfig.REALTIME_WS_URL + QUERY, events);
                check(old.getInputStream().read() == -1, "upgrade on stale or mismatched route " + scenario);
            }
            try (SSLSocket peer = (SSLSocket) server.accept()) {
                peer.setSoTimeout(TIMEOUT);
                peer.startHandshake();
                upgrade(new DataInputStream(peer.getInputStream()), peer.getOutputStream(), server.getLocalPort(), true);
                events.expect("open");
                expectIdle(peer); // No second Upgrade or data before gateway readiness.
                check(!stages.contains("ws-warm-hit"), "replacement counted as hit");
                for (String label : new String[]{"ws-replace","ws-dns","ws-tcp","ws-tls","ws-upgrade-start",
                        "ws-upgrade-written","ws-upgrade-status","ws-upgrade-done"})
                    check(Collections.frequency(stages, label) == 1, "missing or duplicate " + label);
            }
        } finally {
            client.close();
            if (pending != null) pending.close();
        }
    }

    private static void changeDuringLookup(SSLServerSocket server, boolean rejected) throws Exception {
        CountDownLatch waiting = new CountDownLatch(1);
        java.util.concurrent.atomic.AtomicBoolean same = new java.util.concurrent.atomic.AtomicBoolean(true);
        List<String> stages = new CopyOnWriteArrayList<>();
        DoubaoRealtimeClient client = new DoubaoRealtimeClient((name, when) -> stages.add(name), System::currentTimeMillis);
        Events events = new Events();
        VoiceTransport.Network bound = new VoiceTransport.Network() {
            @Override InetAddress[] resolve(String host) throws IOException {
                try { check(waiting.await(TIMEOUT, TimeUnit.MILLISECONDS), "ticket never arrived"); }
                catch (InterruptedException interrupted) { throw new IOException(interrupted); }
                same.set(false);
                if (!rejected) throw new IOException("old network gone");
                return super.resolve(host);
            }
            @Override Socket secure(Socket socket, String host, int port) throws IOException {
                throw new javax.net.ssl.SSLHandshakeException("untrusted");
            }
        };
        try {
            client.preconnect(null, () -> {
                boolean valid = same.get();
                waiting.countDown();
                return valid;
            }, bound);
            client.connect(BuildConfig.REALTIME_WS_URL + QUERY, events);
            server.setSoTimeout(TIMEOUT);
            try (SSLSocket peer = (SSLSocket) server.accept()) {
                peer.setSoTimeout(TIMEOUT);
                if (rejected) {
                    events.expect("error");
                    check(stages.isEmpty(), "retried rejected TLS after switch " + stages);
                } else {
                    peer.startHandshake();
                    upgrade(new DataInputStream(peer.getInputStream()), peer.getOutputStream(), server.getLocalPort(), true);
                    events.expect("open");
                    check(Collections.frequency(stages,"ws-replace") == 1
                            && Collections.frequency(stages,"ws-upgrade-start") == 1
                            && !stages.contains("ws-warm-hit"), "missing or duplicate replacement");
                }
            }
        } finally { client.close(); }
    }

    public static void main(String[] args) throws Exception {
        InetAddress loopback = InetAddress.getByName("127.0.0.1");
        try (SSLServerSocket server = (SSLServerSocket) SSLServerSocketFactory.getDefault()
                .createServerSocket(0, 4, loopback)) {
            String uri = "wss://127.0.0.1:" + server.getLocalPort() + PATH;
            System.setProperty("loopback.voice.url", uri);
            check(uri.equals(BuildConfig.REALTIME_WS_URL), "run only via check-voice-loopback.sh");
            for (Scenario scenario : Scenario.values()) run(server, scenario);
            for (Fallback scenario : Fallback.values()) fallback(server, scenario);
            changeDuringLookup(server, false);
            changeDuringLookup(server, true);
        }
        System.out.println("Loopback TLS/WSS passed: retained TCP, stalled TLS, cancellation, invalid accept, stale/changed/expired route, cold/warm/handoff zero PCM. "
                + "Local JVM only, no device or cloud latency measured.");
    }
}
