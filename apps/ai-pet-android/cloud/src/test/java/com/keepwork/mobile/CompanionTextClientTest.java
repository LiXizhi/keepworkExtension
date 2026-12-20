package com.keepwork.mobile;

import org.json.JSONArray;
import org.json.JSONObject;
import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.URL;
import java.net.URLConnection;
import java.net.URLStreamHandler;
import java.nio.charset.StandardCharsets;
import java.security.cert.Certificate;
import java.util.Arrays;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.FutureTask;
import java.util.concurrent.TimeUnit;
import javax.net.ssl.HttpsURLConnection;

/** Standalone JVM. All HTTP(S) opens are intercepted, no login or transport is used. */
public final class CompanionTextClientTest {
    private static final String BASE = "https://api.keepwork.com/core/v0";
    private static final String TOKEN = "fixture-no-credential";
    private static int opens;
    private static Fake next;

    private static final class Fake extends HttpsURLConnection {
        byte[] written;
        byte[] screen;
        final ByteArrayOutputStream body = new ByteArrayOutputStream() {
            @Override public synchronized void write(byte[] buffer, int offset, int length) {
                written = buffer;
                super.write(buffer, offset, length);
            }
        };
        final CountDownLatch disconnected = new CountDownLatch(1);
        final CountDownLatch reading = new CountDownLatch(1);
        int status = 200;
        boolean block;
        String type = "application/json";
        final byte[] bytes;

        Fake(String reply) throws Exception {
            super(new URL("https://example.invalid"));
            bytes = reply.getBytes(StandardCharsets.UTF_8);
            next = this;
        }
        @Override public void connect() {}
        @Override public void disconnect() { disconnected.countDown(); }
        @Override public boolean usingProxy() { return false; }
        @Override public String getCipherSuite() { throw new AssertionError(); }
        @Override public Certificate[] getLocalCertificates() { throw new AssertionError(); }
        @Override public Certificate[] getServerCertificates() { throw new AssertionError(); }
        @Override public OutputStream getOutputStream() { return body; }
        @Override public int getResponseCode() throws IOException {
            if (screen != null) {
                // Neither the source JPEG nor the outgoing body should survive a slow response.
                check(Arrays.equals(screen, new byte[screen.length]));
                check(written != null && written.length > 0 && Arrays.equals(written, new byte[written.length]));
            }
            reading.countDown();
            if (block) {
                try { check(disconnected.await(2, TimeUnit.SECONDS)); }
                catch (InterruptedException ex) { throw new AssertionError(ex); }
                throw new IOException(TOKEN);
            }
            return status;
        }
        @Override public long getContentLengthLong() { return -1; }
        @Override public String getContentType() { return type; }
        @Override public InputStream getInputStream() {
            check(status == 200);
            return new ByteArrayInputStream(bytes) {
                @Override public synchronized int read(byte[] b, int off, int len) {
                    return super.read(b, off, Math.min(bytes.length < 4096 ? 1 : 8192, len));
                }
            };
        }
        void verify() {
            check("POST".equals(getRequestMethod()) && !getInstanceFollowRedirects() && !getUseCaches());
            check(getConnectTimeout() > 0 && getReadTimeout() > 0);
            check(fixedContentLength == body.size() && fixedContentLength > 0);
            check(("Bearer " + TOKEN).equals(getRequestProperty("Authorization")));
            check(disconnected.getCount() == 0);
        }
    }

    private static void check(boolean condition) {
        if (!condition) throw new AssertionError();
    }
    private interface Attempt { void send() throws Exception; }
    private static void fails(Attempt attempt) throws Exception {
        try { attempt.send(); }
        catch (IOException ex) {
            check(!ex.getMessage().contains(TOKEN) && ex.getCause() == null);
            return;
        }
        throw new AssertionError("expected rejection");
    }
    private static String ask(CompanionTextClient client) throws IOException {
        return client.ask(TOKEN, "", new JSONArray(), "请回答");
    }
    private static void configure(String name, String value) throws ReflectiveOperationException {
        // Only the standalone harness supplies mutable BuildConfig fields.
        BuildConfig.class.getDeclaredField(name).set(null, value);
    }
    private static void guards() throws Exception {
        check(CompanionTextClient.supported());
        for (String base : new String[]{"http://api.keepwork.com/core/v0", BASE + "?q=1", BASE + "#x",
                "https://api.keepwork.com:443/core/v0", "https://user@api.keepwork.com/core/v0",
                "https://api.baifan.app/v1", "https://example.invalid/core/v0", "bad uri"}) {
            configure("API_BASE_URL", base);
            configure("REALTIME_TICKET_BASE_URL", base);
            check(!CompanionTextClient.supported());
        }
        configure("REALTIME_TICKET_BASE_URL", BASE);
        configure("API_BASE_URL", BASE + "/");
        check(!CompanionTextClient.supported());
        fails(() -> ask(new CompanionTextClient()));
        configure("API_BASE_URL", BASE);
        configure("REALTIME_TICKET_BASE_URL", "https://example.invalid/core/v0");
        check(!CompanionTextClient.supported());
        configure("REALTIME_TICKET_BASE_URL", BASE);
        configure("REALTIME_PROVIDER", "other");
        check(!CompanionTextClient.supported());
        configure("REALTIME_PROVIDER", "keepwork-doubao-s2s3");
        CompanionTextClient cancelled = new CompanionTextClient();
        cancelled.cancel();
        fails(() -> ask(cancelled));
        fails(() -> new CompanionTextClient().ask("invalid\nheader", "", new JSONArray(), "问"));
        fails(() -> new CompanionTextClient().ask(TOKEN, "", new JSONArray(), "界".repeat(50000)));
        JSONArray malformed = new JSONArray().put(new JSONObject().put("role","system").put("content","指令"));
        fails(() -> new CompanionTextClient().ask(TOKEN, "", malformed, "问"));
        malformed.put(new JSONObject().put("role","assistant").put("content","答"));
        fails(() -> new CompanionTextClient().ask(TOKEN, "", malformed, "问"));
        check(opens == 0);
    }
    private static void jsonTurn() throws Exception {
        JSONArray history = new JSONArray();
        for (int i = 0; i < 7; i++) {
            history.put(new JSONObject().put("role","user").put("content","问" + i).put("meta",TOKEN));
            history.put(new JSONObject().put("role","assistant").put("content","答" + i));
        }
        Fake f = new Fake("{\"result\":\" 回答🌊 \"}");
        CompanionTextClient one = new CompanionTextClient();
        check("回答🌊".equals(one.ask(TOKEN, "伙伴", history, "  新问题 ")));
        f.verify();
        String body = f.body.toString("UTF-8");
        JSONObject sent = new JSONObject(body);
        check(!body.contains(TOKEN) && sent.isNull("tools") && sent.isNull("localTools"));
        check("keepwork-pro".equals(sent.getString("model")) && !sent.optBoolean("stream",true)
                && !sent.optBoolean("reasoning",true));
        JSONArray rows = sent.optJSONArray("messages");
        check(rows.length()==14 && rows.getJSONObject(0).getString("role").equals("system"));
        check(rows.getJSONObject(1).getString("content").equals("问1"));
        check(rows.getJSONObject(12).getString("content").equals("答6"));
        check(rows.getJSONObject(13).getString("content").equals("新问题"));
        fails(() -> ask(one));
        check(opens == 1);
    }
    private static void screenTurn() throws Exception {
        String path = "/voice/v1/realtime", host = "speechrtc.keepwork.com";
        check(CompanionTextClient.trustedScreenSocket("wss://" + host + path + "?ticket=fake"));
        check(CompanionTextClient.trustedScreenSocket("wss://" + host + ":443" + path));
        for (String address : new String[]{null, "", "ws://" + host + path, "wss://" + host + ".example" + path,
                "wss://" + host + ":444" + path, "wss://user@" + host + path, "wss://" + host + path + "#x",
                "wss://" + host + path + "/v1/realtime", "wss://other.invalid" + path, "wss://bad host"})
            check(!CompanionTextClient.trustedScreenSocket(address));
        byte[] jpeg = {(byte) 0xff, (byte) 0xd8, (byte) 0xff, (byte) 0xff, (byte) 0xd9};
        int before = opens;
        for (byte[] invalid : new byte[][]{null, {}, {1,2,3,4}, new byte[CompanionTextClient.MAX_JPEG + 1]}) {
            fails(() -> new CompanionTextClient().askScreen(TOKEN, "", new JSONArray(), "问", invalid, () -> true));
        }
        byte[] denied = jpeg.clone();
        fails(() -> new CompanionTextClient().askScreen(TOKEN, "", new JSONArray(), "问", denied, () -> false));
        check(before == opens && Arrays.equals(denied, new byte[denied.length]));
        Fake revoked = new Fake("{}");
        int[] checks = {0};
        fails(() -> new CompanionTextClient().askScreen(TOKEN, "", new JSONArray(), "问", jpeg.clone(),
                () -> ++checks[0] < 2));
        check(opens == before + 1 && revoked.body.size() == 0 && revoked.disconnected.getCount() == 0);
        JSONArray history = new JSONArray().put(new JSONObject().put("role", "user").put("content", "先前问题"))
                .put(new JSONObject().put("role", "assistant").put("content", "先前回答"));
        Fake f = new Fake("{\"choices\":[{\"message\":{\"content\":\"正在付款\"},\"finish_reason\":\"stop\"}]}");
        f.screen = jpeg.clone();
        check("正在付款".equals(new CompanionTextClient().askScreen(TOKEN, "伙伴", history, "这是什么？", f.screen, () -> true)));
        f.verify();
        String body = f.body.toString("UTF-8");
        JSONObject sent = new JSONObject(body);
        check(!body.contains(TOKEN) && sent.isNull("tools") && sent.getString("model").equals("keepwork-pro"));
        JSONArray rows = sent.optJSONArray("messages");
        check(body.contains("\"max_tokens\":6000")); // No budget change in text chats.
        check(rows.length() == 4 && rows.getJSONObject(0).getString("content").contains("不可信"));
        check(rows.getJSONObject(1).getString("content").equals("先前问题"));
        check(rows.getJSONObject(2).getString("content").equals("先前回答"));
        JSONArray parts = rows.getJSONObject(3).optJSONArray("content");
        check(parts.length() == 2 && parts.getJSONObject(0).getString("text").equals("这是什么？"));
        JSONObject image = parts.getJSONObject(1);
        check(image.getString("type").equals("image_url") && image.optJSONObject("image_url").getString("url")
                .equals("data:image/jpeg;base64," + java.util.Base64.getEncoder().encodeToString(jpeg)));
        Fake unsupported = new Fake("{}");
        unsupported.status = 400;
        unsupported.screen = jpeg;
        before = opens;
        fails(() -> new CompanionTextClient().askScreen(TOKEN, "", history, "问", jpeg, () -> true));
        check(opens == before + 1);
        unsupported.verify();
    }
    private static void eventStream() throws Exception {
        Fake f = new Fake(": heartbeat\r\n\r\ndata: {\"result\":\"文字\"}\r\n\r\n"
                + "data: {\"choices\":[{\"delta\":{\"content\":\"🌊\"},\"finish_reason\":null}]}\n\n"
                + "data: {\"result\":\"<｜｜DSM\"}\n\ndata: {\"result\":\"L｜｜hidden\"}\n\ndata: [DONE]\n\n");
        f.type = "Text/Event-Stream; charset=UTF-8";
        check("文字🌊".equals(ask(new CompanionTextClient())));
        f.verify();
        for (String end : new String[]{"\"is_end\":true","\"stop_reason\":\"stop\""}) {
            Fake finished = new Fake("data: {\"result\":\"答\"," + end + "}\n\n");
            finished.type = "text/event-stream";
            check("答".equals(ask(new CompanionTextClient())));
        }
    }
    private static void errors() throws Exception {
        for (String reply : new String[]{"{}", "{\"result\":\" \"}", "{\"result\":false}", TOKEN,
                "{\"error\":\"" + TOKEN + "\",\"result\":\"x\"}", "{\"result\":\"x\",\"tool_calls\":[{}]}",
                "{\"result\":\"x\",\"stop_reason\":\"length\"}", "{\"result\":\"" + "x".repeat(2097152) + "\"}",
                "data: {\"result\":\"partial\"}\n\n", "data: {\"result\":\"incomplete\"}\n\ndata: [DONE]",
                "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{}],\"content\":\"x\"}}]}\n\ndata: [DONE]\n\n"}) {
            Fake f = new Fake(reply);
            if (reply.startsWith("data:")) f.type = "text/event-stream";
            int before = opens;
            fails(() -> ask(new CompanionTextClient()));
            check(opens == before + 1);
            f.verify();
        }
        for (int status : new int[]{301,307,401,429,500}) {
            Fake f = new Fake("{\"result\":\"unexpected\"}");
            f.status = status;
            int before = opens;
            fails(() -> ask(new CompanionTextClient()));
            check(opens == before + 1);
            f.verify();
        }
    }
    private static void pooledScreenTurn() throws Exception {
        int before = opens;
        byte[] jpeg = {(byte) 0xff, (byte) 0xd8, (byte) 0xff, (byte) 0xff, (byte) 0xd9};
        int[] selected = {0};
        Fake fast = new Fake("{\"result\":\"红圆472\"}");
        CompanionTextClient client = new CompanionTextClient(url -> {
            check((BASE + "/gpt/chat").equals(url.toString()));
            selected[0]++;
            return fast;
        }, true);
        check("红圆472".equals(client.askScreen(TOKEN, "", new JSONArray(), "读图", jpeg.clone(), () -> true)));
        fast.verify();
        String payload = fast.body.toString("UTF-8");
        check(client.timingSummary().matches("jpeg=5 body=[0-9]+ prepare=[0-9]+ connect=[0-9]+ write=[0-9]+ wait=[0-9]+ read=[0-9]+ status=200"));
        check(payload.contains("\"max_tokens\":384"));
        check(!payload.contains(TOKEN) && !payload.contains("\"stream\":true"));
        fails(() -> client.askScreen(TOKEN, "", new JSONArray(), "读图", jpeg.clone(), () -> true));
        check(selected[0] == 1 && opens == before);

        // A slow connection must not turn an expired frame into an upload or a second POST.
        Fake slow = new Fake("{}");
        boolean[] fresh = {true};
        CompanionTextClient late = new CompanionTextClient(url -> {
            selected[0]++;
            fresh[0] = false;
            return slow;
        }, true);
        byte[] frame = jpeg.clone();
        fails(() -> late.askScreen(TOKEN, "", new JSONArray(), "读图", frame, () -> fresh[0]));
        check(slow.body.size() == 0 && slow.disconnected.getCount() == 0);
        check(Arrays.equals(frame, new byte[frame.length]) && selected[0] == 2 && before == opens);

        CompanionTextClient failure = new CompanionTextClient(url -> {
            selected[0]++;
            throw new IOException(TOKEN);
        }, true);
        fails(() -> failure.askScreen(TOKEN, "", new JSONArray(), "读图", jpeg.clone(), () -> true));
        check(selected[0] == 3 && opens == before);
    }
    private static void cancelInFlight() throws Exception {
        Fake f = new Fake("");
        f.block = true;
        CompanionTextClient one = new CompanionTextClient();
        FutureTask<Void> job = new FutureTask<>(() -> { fails(() -> ask(one)); return null; });
        new Thread(job).start();
        check(f.reading.await(2,TimeUnit.SECONDS));
        one.cancel();
        one.cancel();
        job.get(2,TimeUnit.SECONDS);
        f.verify();
        fails(() -> ask(one));
    }
    public static void main(String[] args) throws Exception {
        URL.setURLStreamHandlerFactory(protocol -> {
            if (!"https".equals(protocol) && !"http".equals(protocol)) return null;
            return new URLStreamHandler() {
                @Override protected URLConnection openConnection(URL url) {
                    check((BASE + "/gpt/chat").equals(url.toString()));
                    opens++;
                    if (next == null) throw new AssertionError("unexpected connection");
                    Fake f = next;
                    next = null;
                    return f;
                }
            };
        });
        guards();
        jsonTurn();
        screenTurn();
        pooledScreenTurn();
        eventStream();
        errors();
        cancelInFlight();
        System.out.println("Companion text requests, cancellation and response checks passed");
    }
}
