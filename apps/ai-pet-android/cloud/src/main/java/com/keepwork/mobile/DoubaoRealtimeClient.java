package com.keepwork.mobile;

import android.content.Context;
import android.util.Base64;
import android.webkit.CookieManager;
import org.json.JSONObject;
import java.io.BufferedInputStream;
import java.io.ByteArrayOutputStream;
import java.io.EOFException;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.Socket;
import java.net.URI;
import java.net.URL;
import java.net.URLEncoder;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.SecureRandom;
import java.util.Locale;
import java.util.function.Consumer;
import java.util.function.BiConsumer;
import java.util.function.LongSupplier;
import java.util.function.BooleanSupplier;

/**
 * Zero-dependency realtime voice ticket issuer + RFC 6455 WSS transport for Android `:cloud`.
 * Endpoints, auth provider selection, and default voice are driven by `brand.config.json`
 * (`BuildConfig.REALTIME_*`) with zero hardcoded legacy domains.
 */
final class DoubaoRealtimeClient {
    static final String PAIR_VOICE = "请到「小家 → 个人设置 → 伙伴声音 → 配对个人语音」完成配对";
    static final String VOICE_LIMIT = "个人语音使用已达上限，请稍后重试";
    static final String VOICE_OFFLINE = "个人语音连接失败，请确认中继已启动且手机与电脑在同一网络";
    interface RealtimeAuthProvider {
        String providerId();
        String resolveToken(Context context);
        default Ticket requestStartTicket(Context app, String token, String taskId, String roomId,
                                          String voice, String instructions) throws IOException {
            return requestStartTicket(app, token, taskId, roomId, voice, instructions, () -> true, stage -> {});
        }
        default Ticket requestStartTicket(Context app, String token, String taskId, String roomId,
                                          String voice, String instructions, BooleanSupplier allowed,
                                          Consumer<String> stage) throws IOException {
            return postStartTicket(app, token, taskId, roomId, voice, instructions, allowed, stage);
        }
        default void requestStopTicket(Context app, String token, String taskId, String roomId) {
            postStopTicket(app, token, taskId, roomId);
        }
    }

    static final class Ticket {
        final String ticket;
        final String wsUrl;
        final String taskId;
        final String roomId;

        Ticket(String ticket, String wsUrl, String taskId, String roomId) {
            this.ticket = ticket;
            this.wsUrl = wsUrl;
            this.taskId = taskId;
            this.roomId = roomId;
        }
    }

    interface Listener {
        void onOpen();
        void onTextMessage(String text);
        void onClosed(int code, String reason);
        void onError(String message);
    }

    private final Object writeLock = new Object();
    private final SecureRandom rng = new SecureRandom();
    private VoiceTransport transport;
    private boolean connecting;
    private final BiConsumer<String, Long> timedStage;
    private final LongSupplier clock;
    private BooleanSupplier sameNetwork;
    private boolean tookSpare;
    private volatile boolean personalAudio;
    private volatile OutputStream out;
    private volatile boolean closed;

    DoubaoRealtimeClient() {
        this((label, time) -> {}, () -> System.nanoTime() / 1000000L);
    }

    DoubaoRealtimeClient(BiConsumer<String, Long> observer, LongSupplier now) {
        timedStage = observer;
        clock = now;
    }

    void mark(String label) { timedStage.accept(label, clock.getAsLong()); }

    // The output stream is published only after the upgrade is verified.
    boolean isOpen() { return !closed && out != null; }

    static RealtimeAuthProvider activeAuthProvider() {
        String provider = BuildConfig.REALTIME_PROVIDER == null
                ? ""
                : BuildConfig.REALTIME_PROVIDER.toLowerCase(Locale.US);
        if (provider.startsWith("baifan")) {
            return new BaifanJwtAuthProvider();
        }
        return new KeepworkCookieAuthProvider();
    }

    static final class KeepworkCookieAuthProvider implements RealtimeAuthProvider {
        @Override
        public String providerId() {
            return "keepwork-doubao-s2s3";
        }

        @Override
        public String resolveToken(Context context) {
            return readKeepworkToken(context);
        }

    }

    static final class BaifanJwtAuthProvider implements RealtimeAuthProvider {
        @Override
        public String providerId() {
            return "baifan-realtime-v1";
        }

        @Override
        public String resolveToken(Context context) {
            if (context != null) {
                try {
                    String saved = new RelayStore(context).keepworkToken();
                    if (saved != null && saved.length() >= 16) return saved;
                } catch (Exception ignored) {
                }
            }
            return "";
        }

    }

    static String readKeepworkToken(Context context) {
        if (context != null) {
            try {
                String saved = new RelayStore(context).keepworkToken();
                if (saved != null && saved.length() >= 16) return saved;
            } catch (Exception ignored) {
            }
        }
        return readKeepworkTokenFromCookies();
    }

    static String readKeepworkTokenFromCookies() {
        try {
            String cookies = CookieManager.getInstance().getCookie(BuildConfig.CHAT_URL);
            if (cookies == null || cookies.isEmpty()) return "";
            for (String part : cookies.split(";")) {
                int eq = part.indexOf('=');
                if (eq <= 0) continue;
                String name = part.substring(0, eq).trim().toLowerCase(Locale.US);
                String val = part.substring(eq + 1).trim();
                if (("token".equals(name) || "keepwork_token".equals(name) || "access_token".equals(name))
                        && val.length() >= 16) {
                    return val;
                }
            }
        } catch (Exception ignored) {
        }
        return "";
    }

    static Ticket requestStartTicket(String token, String taskId, String roomId,
                                     String voice, String instructions) throws IOException {
        return activeAuthProvider().requestStartTicket(null, token, taskId, roomId, voice, instructions);
    }

    static void requestStopTicket(String token, String taskId, String roomId) {
        activeAuthProvider().requestStopTicket(null, token, taskId, roomId);
    }

    private static Ticket postStartTicket(Context app, String token, String taskId, String roomId,
                                          String voice, String instructions, BooleanSupplier allowed,
                                          Consumer<String> stage) throws IOException {
        if (token == null || token.trim().isEmpty()) {
            throw new IOException("尚未检测到账号登录态，请先在「聊天」页登录后再开启实时语音。");
        }
        String base = BuildConfig.REALTIME_TICKET_BASE_URL;
        while (base.endsWith("/")) base = base.substring(0, base.length() - 1);
        String startPath = BuildConfig.REALTIME_START_PATH;
        if (!startPath.startsWith("/")) startPath = "/" + startPath;
        URL url = new URL(base + startPath);
        HttpURLConnection con = VoiceTicketHttp.open(app, url, stage);
        try {
            con.setRequestProperty("Authorization", "Bearer " + token.trim());
            JSONObject cfg = new JSONObject();
            if (voice != null && !voice.isEmpty()) cfg.put("voice", voice);
            if (instructions != null && !instructions.isEmpty()) cfg.put("instructions", instructions);
            JSONObject body = new JSONObject()
                    .put("mode", "s2s3")
                    .put("protocol", BuildConfig.REALTIME_PROTOCOL)
                    .put("taskId", taskId)
                    .put("roomId", roomId)
                    .put("config", cfg);
            byte[] payload = body.toString().getBytes(StandardCharsets.UTF_8);
            int code = VoiceTicketHttp.submit(con, payload, allowed, stage);
            InputStream is = (code >= 200 && code < 300) ? con.getInputStream() : con.getErrorStream();
            String raw = is == null ? "" : readAllBounded(is, 256 * 1024);
            JSONObject json = raw.isEmpty() ? new JSONObject() : new JSONObject(raw);
            if (code < 200 || code >= 300) {
                JSONObject err = json.optJSONObject("error");
                String msg = err != null ? err.optString("message", "") : json.optString("message", "");
                throw new IOException(msg.isEmpty() ? ("开启实时语音失败 HTTP " + code) : msg);
            }
            JSONObject data = json.optJSONObject("data");
            if (data == null) data = json;
            String ticket = data.optString("ticket", "").trim();
            if (ticket.isEmpty()) {
                throw new IOException("服务端未签发有效的实时语音连接凭证（Ticket）");
            }
            String wsBase = normalizeRealtimeWsUrl(data.optString("wsUrl", BuildConfig.REALTIME_WS_URL));
            String sep = wsBase.contains("?") ? "&" : "?";
            StringBuilder full = new StringBuilder(wsBase)
                    .append(sep)
                    .append("ticket=").append(URLEncoder.encode(ticket, "UTF-8"))
                    .append("&task_id=").append(URLEncoder.encode(taskId, "UTF-8"))
                    .append("&session_init=client");
            if (voice != null && !voice.isEmpty()) {
                full.append("&voice=").append(URLEncoder.encode(voice, "UTF-8"));
            }
            return new Ticket(ticket, full.toString(), taskId, roomId);
        } catch (IOException io) {
            throw io;
        } catch (Exception e) {
            throw new IOException("解析实时语音凭证失败：" + e.getMessage(), e);
        } finally {
            con.disconnect();
        }
    }

    private static void postStopTicket(Context app, String token, String taskId, String roomId) {
        if (token == null || token.trim().isEmpty()) return;
        HttpURLConnection con = null;
        try {
            String base = BuildConfig.REALTIME_TICKET_BASE_URL;
            while (base.endsWith("/")) base = base.substring(0, base.length() - 1);
            String stopPath = BuildConfig.REALTIME_STOP_PATH;
            if (!stopPath.startsWith("/")) stopPath = "/" + stopPath;
            con = VoiceTicketHttp.open(app, new URL(base + stopPath));
            con.setReadTimeout(10000);
            con.setRequestProperty("Authorization", "Bearer " + token.trim());
            byte[] payload = new JSONObject()
                    .put("roomId", roomId)
                    .put("taskId", taskId)
                    .put("mode", "s2s3")
                    .toString()
                    .getBytes(StandardCharsets.UTF_8);
            con.setFixedLengthStreamingMode(payload.length);
            try (OutputStream os = con.getOutputStream()) {
                os.write(payload);
            }
            con.getResponseCode();
        } catch (Exception ignored) {
        } finally {
            if (con != null) con.disconnect();
        }
    }

    static String normalizeRealtimeWsUrl(String raw) {
        String s = raw == null ? "" : raw.trim();
        if (s.isEmpty()) s = BuildConfig.REALTIME_WS_URL;
        if (s.startsWith("https://")) s = "wss://" + s.substring(8);
        else if (s.startsWith("http://")) s = "ws://" + s.substring(7);
        if (!s.contains("/v1/realtime") && !s.endsWith("/s2s") && !s.endsWith("/dialogue")) {
            while (s.endsWith("/")) s = s.substring(0, s.length() - 1);
            s += "/v1/realtime";
        }
        return s;
    }

    void connect(String wsUrl, Listener listener) {
        start(wsUrl, null, listener);
    }

    // Only a dedicated, pinned route can carry a device bearer. Never add it to a ticket URL.
    void connectPersonal(PersonalVoice.Route route, Listener listener) {
        start(route.url, route, listener);
    }

    private synchronized void start(String wsUrl, PersonalVoice.Route route, Listener listener) {
        if (closed || connecting) return;
        connecting = true;
        personalAudio = route != null;
        Thread t = new Thread(() -> runLoop(wsUrl, route, listener), "kw-doubao-ws");
        t.setDaemon(true);
        t.start();
    }

    // Start only the unauthenticated DNS/TCP/TLS work alongside ticket issuance.
    // The returned ticket still determines the origin and the single HTTP upgrade.
    void preconnect(VoiceTransport warm, BooleanSupplier networkCheck) {
        preconnect(warm, networkCheck, null);
    }

    synchronized void preconnect(VoiceTransport warm, BooleanSupplier networkCheck, VoiceTransport.Network bound) {
        if (closed || connecting || transport != null) {
            if (warm != null) warm.close();
            return;
        }
        if (warm != null) {
            sameNetwork = networkCheck;
            tookSpare = true;
            transport = warm;
            return;
        }
        try {
            transport = new VoiceTransport(URI.create(BuildConfig.REALTIME_WS_URL),
                    (k,t) -> {}, bound != null ? bound : new VoiceTransport.Network(), clock);
            if (bound != null) sameNetwork = networkCheck;
            transport.preconnect();
        } catch (IOException | IllegalArgumentException ignored) {
            // The issuer may supply a valid WSS URL even if the default is absent.
        }
    }

    private synchronized VoiceTransport transportFor(URI uri, PersonalVoice.Route route) throws IOException {
        if (closed) throw new IOException("已取消连接");
        if (route != null) {
            // Even an identical host/port in the warm pool has a different trust policy.
            if (transport != null) transport.close();
            sameNetwork = null;
            tookSpare = false;
            transport = new VoiceTransport(uri, (k,t) -> {}, route.network, clock);
            return transport;
        }
        if (transport == null || !transport.reusable(uri)
                || (sameNetwork != null && !sameNetwork.getAsBoolean())) {
            if (transport != null) {
                if (transport.rejected(uri)) throw new IOException("语音连接验证失败");
                transport.close();
                mark("ws-replace");
            }
            sameNetwork = null;
            tookSpare = false;
            transport = new VoiceTransport(uri, (k,t) -> {}, new VoiceTransport.Network(), clock);
        }
        return transport;
    }

    private void runLoop(String wsUrl, PersonalVoice.Route route, Listener listener) {
        try {
            URI uri = URI.create(wsUrl);
            if (!"wss".equalsIgnoreCase(uri.getScheme())) {
                listener.onError("仅允许 wss:// 加密实时语音连接");
                return;
            }
            String host = uri.getHost();
            int port = uri.getPort() > 0 ? uri.getPort() : 443;
            String path = uri.getRawPath();
            if (route != null && (route.network == null || route.token == null
                    || !route.token.matches("[A-Za-z0-9_-]{43}") || !PersonalVoice.validHost(host) || port != 19761
                    || uri.getRawUserInfo() != null || uri.getRawQuery() != null || uri.getRawFragment() != null
                    || !PersonalVoice.validRoute(path, route.fishSpeaker))) {
                listener.onError(PAIR_VOICE);
                return;
            }
            if (path == null || path.isEmpty()) path = "/";
            if (uri.getRawQuery() != null && !uri.getRawQuery().isEmpty()) {
                path = path + "?" + uri.getRawQuery();
            }

            VoiceTransport selected = transportFor(uri, route);
            // A connection made alongside ticket issuance can also sit idle.
            // Only probe sockets already established before this handoff.
            boolean wasIdle = selected.handshakeComplete();
            Socket sock;
            try { sock = selected.connect(); }
            catch (IOException failure) {
                // A bound lookup or dial can fail while waiting on a network
                // that is no longer active. Never retry a rejected handshake.
                if (closed || selected.rejected(uri) || sameNetwork == null || sameNetwork.getAsBoolean())
                    throw failure;
                sock = null;
            }
            // Servers can silently drop an idle TLS socket. Check only before
            // the first byte of the upgrade, never replay GET or a ticket.
            if (!closed && (sock == null || (wasIdle && staleBeforeUpgrade(sock))
                    || (sameNetwork != null && !sameNetwork.getAsBoolean()) || !selected.reusable(uri))) {
                selected.close();
                selected = transportFor(uri, route);
                sock = selected.connect();
            }
            if (closed) return;
            // Report only the route used for the upgrade. A replaced socket
            // must not turn a legitimate slow trial into duplicate stages.
            selected.reportTimes(timedStage);
            if (tookSpare) mark("ws-warm-hit");
            sock.setSoTimeout(30000);
            OutputStream stream = sock.getOutputStream();

            byte[] nonce = new byte[16];
            rng.nextBytes(nonce);
            String wsKey = Base64.encodeToString(nonce, Base64.NO_WRAP);
            String req = "GET " + path + " HTTP/1.1\r\n"
                    + "Host: " + host + (port == 443 ? "" : ":" + port) + "\r\n"
                    + "Upgrade: websocket\r\n"
                    + "Connection: Upgrade\r\n"
                    + (route == null ? "" : "Authorization: Bearer " + route.token + "\r\n")
                    + (route == null || route.fishSpeaker == null ? "" :
                            "X-Baifan-Fish-Voice: " + route.fishSpeaker + "\r\n")
                    + "Sec-WebSocket-Key: " + wsKey + "\r\n"
                    + "Sec-WebSocket-Version: 13\r\n\r\n";
            if (closed) return;
            mark("ws-upgrade-start");
            stream.write(req.getBytes(StandardCharsets.US_ASCII));
            stream.flush();
            mark("ws-upgrade-written");

            BufferedInputStream in = new BufferedInputStream(sock.getInputStream(), 16384);
            String statusLine = readAsciiLine(in);
            if (statusLine != null) mark("ws-upgrade-status");
            if (statusLine == null || !(route == null ? statusLine.contains(" 101 ")
                    : statusLine.startsWith("HTTP/1.1 101 "))) {
                if (route == null) listener.onError("实时语音 WebSocket 握手失败：" + statusLine);
                else if (statusLine != null && statusLine.startsWith("HTTP/1.1 401 ")) listener.onError(PAIR_VOICE);
                else if (statusLine != null && statusLine.startsWith("HTTP/1.1 429 ")) listener.onError(VOICE_LIMIT);
                else listener.onError(VOICE_OFFLINE);
                close();
                return;
            }
            String acceptHeader = "";
            String line;
            while ((line = readAsciiLine(in)) != null && !line.isEmpty()) {
                int colon = line.indexOf(':');
                if (colon > 0 && "sec-websocket-accept".equalsIgnoreCase(line.substring(0, colon).trim())) {
                    acceptHeader = line.substring(colon + 1).trim();
                }
            }
            String expectedAccept = computeAccept(wsKey);
            if (!expectedAccept.equals(acceptHeader)) {
                listener.onError("WebSocket 握手校验失败");
                close();
                return;
            }

            sock.setSoTimeout(0);
            synchronized (this) {
                if (closed) return;
                out = stream;
            }
            mark("ws-upgrade-done");
            listener.onOpen();

            ByteArrayOutputStream frag = new ByteArrayOutputStream();
            int fragOpcode = 0;
            while (!closed) {
                int b0 = in.read();
                if (b0 == -1) break;
                int b1 = in.read();
                if (b1 == -1) break;
                boolean fin = (b0 & 0x80) != 0;
                int opcode = b0 & 0x0F;
                boolean masked = (b1 & 0x80) != 0;
                long len = b1 & 0x7F;
                if (len == 126) {
                    len = ((in.read() & 0xFF) << 8) | (in.read() & 0xFF);
                } else if (len == 127) {
                    len = 0;
                    for (int i = 0; i < 8; i++) len = (len << 8) | (in.read() & 0xFFL);
                }
                if (len < 0 || len > 8 * 1024 * 1024) throw new IOException("帧大小超限");
                byte[] maskKey = null;
                if (masked) {
                    maskKey = readExact(in, 4);
                }
                byte[] payload = readExact(in, (int) len);
                if (maskKey != null) {
                    for (int i = 0; i < payload.length; i++) payload[i] ^= maskKey[i & 3];
                }

                if (opcode == 0x8) { // Close
                    int closeCode = payload.length >= 2 ? (((payload[0] & 0xFF) << 8) | (payload[1] & 0xFF)) : 1000;
                    String reason = payload.length > 2
                            ? new String(payload, 2, payload.length - 2, StandardCharsets.UTF_8) : "";
                    listener.onClosed(closeCode, reason);
                    return;
                } else if (opcode == 0x9) { // Ping -> Pong
                    if (!sendFrame(0xA, payload)) throw new IOException("实时语音心跳写入失败");
                } else if (opcode == 0xA) { // Pong
                    continue;
                } else {
                    if (opcode != 0) {
                        fragOpcode = opcode;
                        frag.reset();
                    }
                    if (frag.size() + len > 8 * 1024 * 1024) throw new IOException("消息大小超限");
                    frag.write(payload);
                    if (fin) {
                        byte[] complete = frag.toByteArray();
                        frag.reset();
                        if (fragOpcode == 0x1) {
                            listener.onTextMessage(new String(complete, StandardCharsets.UTF_8));
                        }
                    }
                }
            }
            if (!closed) {
                listener.onClosed(1006, "连接已断开");
            }
        } catch (Exception e) {
            if (!closed) {
                if (route != null) listener.onError(VOICE_OFFLINE);
                else listener.onError(e.getMessage() == null ? "实时语音连接异常" : e.getMessage());
            }
        } finally {
            close();
        }
    }

    private static boolean staleBeforeUpgrade(Socket socket) {
        try {
            socket.setSoTimeout(3);
            socket.getInputStream().read(); // EOF or unexpected application data
            return true;
        } catch (java.net.SocketTimeoutException healthy) {
            return false;
        } catch (IOException gone) {
            return true;
        }
    }

    boolean sendText(String text) {
        return text != null && sendFrame(0x1, text.getBytes(StandardCharsets.UTF_8));
    }

    boolean sendText(String text, BooleanSupplier allowed) {
        return text != null && sendFrame(0x1, text.getBytes(StandardCharsets.UTF_8), allowed);
    }

    boolean sendAudio(byte[] pcm, BooleanSupplier allowed) {
        if (pcm == null || pcm.length == 0) return false;
        if (personalAudio) {
            // Seeduplex expects a text event. Keep the same final mute/epoch check at the write lock.
            return sendText("{\"type\":\"input_audio_buffer.append\",\"audio\":\""
                    + Base64.encodeToString(pcm, Base64.NO_WRAP) + "\"}", allowed);
        }
        return sendBinary(pcm, allowed);
    }

    boolean sendBinary(byte[] pcm, BooleanSupplier allowed) {
        return !personalAudio && pcm != null && pcm.length > 0 && sendFrame(0x2, pcm, allowed);
    }

    private boolean sendFrame(int opcode, byte[] payload) {
        return sendFrame(opcode, payload, () -> true);
    }

    private boolean sendFrame(int opcode, byte[] payload, BooleanSupplier allowed) {
        OutputStream os = this.out;
        if (closed || os == null) return false;
        try {
            byte[] mask = new byte[4];
            rng.nextBytes(mask);
            ByteArrayOutputStream frame = new ByteArrayOutputStream(payload.length + 14);
            frame.write(0x80 | (opcode & 0x0F));
            int len = payload.length;
            if (len < 126) {
                frame.write(0x80 | len);
            } else if (len <= 65535) {
                frame.write(0x80 | 126);
                frame.write((len >> 8) & 0xFF);
                frame.write(len & 0xFF);
            } else {
                frame.write(0x80 | 127);
                for (int shift = 56; shift >= 0; shift -= 8) {
                    frame.write((int) (((long) len >>> shift) & 0xFF));
                }
            }
            frame.write(mask);
            byte[] masked = new byte[len];
            for (int i = 0; i < len; i++) masked[i] = (byte) (payload[i] ^ mask[i & 3]);
            frame.write(masked);
            synchronized (writeLock) {
                // A pause or mute can invalidate a frame while it waits for a
                // control write. The socket itself can survive that transition.
                if (closed || this.out != os || !allowed.getAsBoolean()) return false;
                try {
                    os.write(frame.toByteArray());
                    os.flush();
                    return true;
                } catch (IOException failed) {
                    // Invalidate the stream before a queued audio writer can
                    // follow a partial control frame. The caller disconnects.
                    this.out = null;
                    return false;
                }
            }
        } catch (IOException ignored) {
            return false;
        }
    }

    synchronized void close() {
        closed = true;
        out = null;
        if (transport != null) transport.close();
        transport = null;
    }

    private static String computeAccept(String key) throws Exception {
        MessageDigest md = MessageDigest.getInstance("SHA-1");
        byte[] hash = md.digest((key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").getBytes(StandardCharsets.US_ASCII));
        return Base64.encodeToString(hash, Base64.NO_WRAP);
    }

    private static String readAsciiLine(InputStream in) throws IOException {
        ByteArrayOutputStream buf = new ByteArrayOutputStream(128);
        int b;
        while ((b = in.read()) != -1) {
            if (b == '\n') break;
            if (b != '\r') buf.write(b);
            if (buf.size() > 8192) throw new IOException("Header line too long");
        }
        if (b == -1 && buf.size() == 0) return null;
        return buf.toString("US-ASCII");
    }

    private static byte[] readExact(InputStream in, int len) throws IOException {
        byte[] data = new byte[len];
        int off = 0;
        while (off < len) {
            int n = in.read(data, off, len - off);
            if (n == -1) throw new EOFException("Unexpected EOF");
            off += n;
        }
        return data;
    }

    private static String readAllBounded(InputStream in, int limit) throws IOException {
        try (InputStream src = in; ByteArrayOutputStream out = new ByteArrayOutputStream()) {
            byte[] buf = new byte[4096];
            int total = 0;
            for (int n; (n = src.read(buf)) != -1; ) {
                total += n;
                if (total > limit) throw new IOException("Response exceeds cap");
                out.write(buf, 0, n);
            }
            return out.toString("UTF-8");
        }
    }
}
