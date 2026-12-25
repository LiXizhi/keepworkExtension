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
import java.util.Collections;
import java.util.List;
import java.util.Map;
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
        boolean block, holdOpen;
        int stallAt = -1;
        final CountDownLatch stalled = new CountDownLatch(1);
        String[] timingValues = {};
        CompanionTextClient observed;
        int chunkSize;
        long expected = -1;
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
        @Override public OutputStream getOutputStream() {
            if (observed != null) check("connect".equals(observed.progress()));
            return body;
        }
        @Override public int getResponseCode() throws IOException {
            if (observed != null) check("wait".equals(observed.progress()));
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
        @Override public long getContentLengthLong() { return expected; }
        @Override public Map<String,List<String>> getHeaderFields() {
            return Collections.singletonMap("server-timing", Arrays.asList(timingValues));
        }
        @Override public String getContentType() { return type; }
        @Override public InputStream getInputStream() {
            if (observed != null) check("read".equals(observed.progress()));
            check(status == 200);
            return new ByteArrayInputStream(bytes) {
                @Override public synchronized int read(byte[] b, int off, int len) {
                    if (pos == stallAt) {
                        stalled.countDown();
                        try { check(disconnected.await(2, TimeUnit.SECONDS)); }
                        catch (InterruptedException ex) { throw new AssertionError(ex); }
                        return -1;
                    }
                    if (holdOpen && available() == 0) throw new AssertionError("waited for HTTP EOF");
                    int chunk = chunkSize > 0 ? chunkSize : (bytes.length < 4096 ? 1 : 8192);
                    return super.read(b, off, Math.min(chunk, len));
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
        check(body.contains("\"max_tokens\":6000"));
        JSONArray rows = sent.optJSONArray("messages");
        check(rows.length()==14 && rows.getJSONObject(0).getString("role").equals("system"));
        check(rows.getJSONObject(1).getString("content").equals("问1"));
        check(rows.getJSONObject(12).getString("content").equals("答6"));
        check(rows.getJSONObject(13).getString("content").equals("新问题"));
        fails(() -> ask(one));
        check(opens == 1);
    }
    private static void afterSharing() throws Exception {
        int before = opens;
        fails(() -> new CompanionTextClient().askVoiceText(TOKEN, "问", () -> false));
        check(opens == before);
        Fake f = new Fake("{\"result\":\"简答\"}");
        check("简答".equals(new CompanionTextClient().askVoiceText(TOKEN, "新话题", () -> true)));
        f.verify();
        String body = f.body.toString("UTF-8");
        JSONObject sent = new JSONObject(body);
        check(sent.isNull("tools") && sent.isNull("localTools") && !body.contains("image_url"));
        check(sent.optBoolean("stream") && !sent.optBoolean("reasoning", true)
                && body.contains("\"max_tokens\":128"));
        JSONArray rows = sent.optJSONArray("messages");
        check(rows.length()==2 && rows.getJSONObject(1).getString("content").equals("新话题"));
        Fake revoked = new Fake("{}");
        int[] checks = {0};
        fails(() -> new CompanionTextClient().askVoiceText(TOKEN, "问", () -> ++checks[0] == 1));
        check(revoked.body.size()==0);
    }

    private static void voiceTextStream() throws Exception {
        String partial = "data: {\"result\":\"答案\"}\r\n\r\ndata: {\"result\":\"是八。\"}\n\n";
        String complete = partial + "data: [DONE]\n\n";
        Fake f = new Fake(complete);
        f.type = "text/event-stream; charset=utf-8";
        f.holdOpen = true;
        int[] connections = {0}, checks = {0};
        // Match VoiceSessionService.newScreenRequest(context) after sharing stops.
        CompanionTextClient reply = new CompanionTextClient(url -> {
            connections[0]++;
            return f;
        }, true, false);
        f.observed = reply;
        check("答案是八。".equals(reply.askVoiceText(TOKEN, "三加五", () -> {
            check((checks[0]++ == 0 ? "prepare" : "write").equals(reply.progress()));
            return true;
        })));
        f.verify();
        check("text/event-stream".equals(f.getRequestProperty("Accept")));
        String body = f.body.toString("UTF-8");
        check(new JSONObject(body).optBoolean("stream") && body.contains("\"max_tokens\":128"));
        check("done".equals(reply.progress()) && reply.timingSummary().isEmpty());
        fails(() -> reply.askVoiceText(TOKEN, "重发", () -> true));
        check(connections[0] == 1 && checks[0] == 2);
        for (String bad : new String[]{partial, partial + "data: {\"finish_reason\":\"length\"}\n\n",
                complete + "data: {\"error\":true}\n\n", complete + "data: {\"tool_calls\":[{}]}\n\n"}) {
            Fake rejected = new Fake(bad);
            rejected.type = "text/event-stream";
            rejected.chunkSize = 8192;
            CompanionTextClient invalid = new CompanionTextClient(url -> {
                connections[0]++;
                return rejected;
            }, true);
            int before = connections[0];
            fails(() -> invalid.askVoiceText(TOKEN, "问", () -> true));
            check(connections[0] == before + 1 && "read".equals(invalid.progress()));
            rejected.verify();
        }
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
    private static String video(Fake f) throws IOException {
        f.type = "Text/Event-Stream; charset=UTF-8";
        f.screen = new byte[]{(byte) 0xff, (byte) 0xd8, (byte) 0xff, (byte) 0xff, (byte) 0xd9};
        CompanionTextClient client = new CompanionTextClient(url -> f, true, true);
        return client.askScreen(TOKEN, "", new JSONArray(), "视频里在做什么", f.screen, () -> true);
    }
    private static void videoStream() throws Exception {
        String start = ": ping\r\n\r\ndata: {\"choices\":[{\"delta\":{\"reasoning_content\":\"hidden\"}}]}\n\n"
                + "data: {\"result\":\"滑\"}\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"雪⛷\"}}]}\n\n";
        for (String end : new String[]{"[DONE]", "{\"is_end\":true}", "{\"stop_reason\":\"stop\"}",
                "{\"choices\":[{\"finish_reason\":\"stop\"}]}", "{\"data\":{\"finish_reason\":\"completed\"}}"}) {
            Fake f = new Fake(start + "data: " + end + "\r\n\r\n");
            f.holdOpen = true; // Byte-at-a-time UTF-8 and CRLF, no HTTP EOF.
            check("滑雪⛷".equals(video(f)));
            f.verify();
            JSONObject body = new JSONObject(f.body.toString("UTF-8"));
            check(body.optBoolean("stream") && !body.optBoolean("reasoning", true));
            check("keepwork-pro".equals(body.getString("model")) && body.isNull("localTools"));
            check("text/event-stream".equals(f.getRequestProperty("Accept")));
        }
        Fake marker = new Fake("data: {\"result\":\"滑雪<｜｜DSM\"}\n\ndata: {\"result\":\"L｜｜hidden\","
                + "\"is_end\":true}\n\ndata: [DONE]\n\n");
        marker.chunkSize = 8192;
        marker.holdOpen = true;
        check("滑雪".equals(video(marker)));
        marker.verify();
        Fake wrapped = new Fake("data: {\"data\":{\"result\":\"滑雪\",\"stop_reason\":\"end_turn\"}}\n\n");
        wrapped.holdOpen = true;
        check("滑雪".equals(video(wrapped)));
        wrapped.verify();
        String stop = start + "data: [DONE]\n\n";
        for (String reply : new String[]{start, start + "data: [DONE]\n", stop + "data: {\"error\":true}\n\n",
                stop + "data: {\"truncated\":true}\n\n", stop + "data: {\"status\":\"failed\"}\n\n",
                stop + "data: {\"data\":{\"error\":true}}\n\n", stop + "data: {\"result\":\"extra\"}\n\n",
                stop + "data: {\"stop_reason\":\"length\"}\n\n", stop + "data: {\"tool_calls_delta\":[{}]}\n\n",
                stop + "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{}]}}]}\n\n",
                stop + "event: error\ndata: {\"message\":\"failed\"}\n\n", stop + "data: {\"type\":\"error\"}\n\n",
                stop + "data: {\"stop_reason\":\"stop\",\"finish_reason\":\"content_filter\"}\n\n",
                stop + "data: {\"error\":true}", "data: {\"reasoning_content\":\"hidden\",\"is_end\":true}\n\n",
                start + "data: {\"result\":\"" + "x".repeat(2097152) + "\",\"is_end\":true}\n\n"}) {
            Fake f = new Fake(reply);
            f.chunkSize = 8192;
            fails(() -> video(f));
            f.verify();
        }
        Fake partial = new Fake(stop + "data: {\"error\":true}\n\n");
        partial.chunkSize = stop.getBytes(StandardCharsets.UTF_8).length + 10;
        fails(() -> video(partial)); // Error started in the same read as [DONE].
        partial.verify();
        Fake broken = new Fake(stop);
        broken.bytes[0] = (byte) 0xff;
        fails(() -> video(broken));
        broken.verify();
        Fake ordinary = new Fake(stop + "data: {\"error\":true}\n\n");
        ordinary.type = "text/event-stream";
        fails(() -> ask(new CompanionTextClient(url -> ordinary, true, true)));
        ordinary.verify(); // A non-video SSE reply must still be checked through EOF.
        Fake chat = new Fake("{\"result\":\"答\"}");
        check("答".equals(ask(new CompanionTextClient(url -> chat, true, true))));
        check(!new JSONObject(chat.body.toString("UTF-8")).optBoolean("stream", true));
        chat.verify();
    }
    private static String verify(Fake f) throws IOException {
        f.screen = new byte[]{(byte) 0xff, (byte) 0xd8, (byte) 0xff, (byte) 0xff, (byte) 0xd9};
        CompanionTextClient client = new CompanionTextClient(url -> f, true, true);
        f.observed = client;
        return client.verifyScreen(TOKEN, "只核验", new JSONArray(), "画面", f.screen, () -> true);
    }

    private static void verification() throws Exception {
        String start = ": ping\r\n\r\ndata: {\"result\":\"单人|\"}\r\n\r\n"
                + "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"直腿\"}}]}\n\n";
        String stop = "data: [DONE]\n\n";
        Fake f = new Fake(start + stop);
        f.type = "text/event-stream; charset=UTF-8";
        check("单人|直腿".equals(verify(f))); // single-byte reads, UTF-8 and CRLF
        f.verify();
        JSONObject sent = new JSONObject(f.body.toString("UTF-8"));
        check(sent.optBoolean("stream") && !sent.optBoolean("reasoning", true) && sent.isNull("tools"));
        check(sent.optJSONArray("messages").length() == 2);
        Fake shortened = new Fake(start + stop);
        shortened.type = "text/event-stream";
        shortened.expected = shortened.bytes.length + 1;
        fails(() -> verify(shortened));
        check("单人".equals(verify(new Fake("{\"data\":{\"result\":\"单人\",\"is_end\":true}}"))));
        check("不是单人".equals(verify(new Fake("{\"result\":\"不是单人\"}")))); // exact check is the caller's
        for (String tail : new String[]{"", "data: [DONE]\n", "event: error\n" + stop,
                "data: {\"result\":\"<｜｜DSM\"}\n\ndata: {\"result\":\"L｜｜x\"}\n\n" + stop,
                "unknown: event\n" + stop, "data: {\"choices\":[{},{}]}\n\n" + stop,
                stop + "data: {\"error\":true}\n\n", stop + "data: {\"result\":\"其他\"}\n\n",
                stop + "data: {\"data\":{\"truncated\":true}}\n\n", stop + "data: {\"error\":true}"}) {
            Fake bad = new Fake(start + tail);
            bad.type = "text/event-stream";
            fails(() -> verify(bad)); // Also covers a late error in another HTTP read.
            bad.verify();
        }
        for (String reply : new String[]{"{\"result\":\"单人 \"}", "{\"result\":\"单人\\n\"}",
                "{\"result\":\"单人\\u200b\"}", "{\"result\":\"单人\\u0000\"}",
                "{\"result\":\"单人<｜｜DSML｜｜x\"}", "{\"result\":\"单人\",\"stop_reason\":\"length\"}",
                "{\"result\":\"其他\",\"result\":\"单人\"}", "{\"error\":true,\"error\":false,\"result\":\"单人\"}",
                "{\"result\":\"单人\",\"is_end\":false}", "{\"result\":\"单人\",\"truncated\":1}",
                "{\"result\":\"单人\",\"status\":\"error\"}", "{\"result\":\"单人\",\"message\":{\"content\":\"其他\"}}",
                "{\"result\":\"单人\",\"data\":{\"result\":\"单人\"}}",
                "{\"result\":\"单人\",\"choices\":[{}]}",
                "{\"choices\":[{\"index\":1,\"message\":{\"content\":\"单人\"}}]}",
                "{\"choices\":[{\"delta\":{\"content\":\"单人\"},\"message\":{\"content\":\"其他\"}}]}",
                "{\"choices\":[{\"delta\":{\"content\":\"单人\",\"tool_calls_delta\":[{}]}}]}",
                "{\"choices\":[{\"message\":{\"content\":\"单人\",\"refusal\":\"拒绝\"}}]}"}) {
            Fake bad = new Fake(reply);
            fails(() -> verify(bad));
            bad.verify();
        }
        byte[] jpeg = {(byte) 0xff, (byte) 0xd8, (byte) 0xff, (byte) 0xff, (byte) 0xd9};
        CompanionTextClient denied = new CompanionTextClient(url -> { throw new AssertionError(); }, true, true);
        fails(() -> denied.verifyScreen(TOKEN, "", new JSONArray(), "画面", jpeg, () -> false));
        check(Arrays.equals(jpeg, new byte[jpeg.length]));
        byte[] again = {(byte) 0xff, (byte) 0xd8, (byte) 0xff, (byte) 0xff, (byte) 0xd9};
        fails(() -> f.observed.verifyScreen(TOKEN, "", new JSONArray(), "再次核验", again, () -> true));
        check(Arrays.equals(again, new byte[again.length]));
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

        Fake video = new Fake("{\"result\":\"一个人在跑步。\"}");
        video.screen = jpeg.clone();
        CompanionTextClient observation = new CompanionTextClient(url -> video, true, true);
        check("一个人在跑步。".equals(observation.askScreen(TOKEN, "", new JSONArray(),
                "视频里的人在做什么", video.screen, () -> true)));
        video.verify();
        check(observation.videoTimings().matches("video-http headers=[0-9]+ bytes=[0-9]+ content=[0-9]+ server=-1"));
        String videoBody = video.body.toString("UTF-8");
        check(videoBody.contains("\"max_tokens\":80") && !videoBody.contains(TOKEN));
        check(videoBody.indexOf("image_url") >= 0 && !videoBody.contains("\"tools\""));
        fails(() -> observation.askScreen(TOKEN, "", new JSONArray(), "下一帧", jpeg.clone(), () -> true));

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
    private static void stalledVideo(String prefix, String pattern, String... headers) throws Exception {
        Fake f = new Fake(prefix + "data: [DONE]\n\n");
        f.block = prefix == null;
        if (!f.block) f.stallAt = prefix.getBytes(StandardCharsets.UTF_8).length;
        f.timingValues = headers;
        f.type = "text/event-stream";
        byte[] jpeg = {(byte) 0xff, (byte) 0xd8, (byte) 0xff, (byte) 0xff, (byte) 0xd9};
        CompanionTextClient client = new CompanionTextClient(url -> f, true, true);
        FutureTask<Void> job = new FutureTask<>(() -> {
            fails(() -> client.askScreen(TOKEN, "", new JSONArray(), "读图", jpeg, () -> true));
            return null;
        });
        new Thread(job).start();
        try {
            check((f.block ? f.reading : f.stalled).await(2,TimeUnit.SECONDS));
            check(client.progress().equals(f.block ? "wait" : "read"));
            check(client.timingSummary().endsWith(f.block ? " status=0" : " status=200"));
            check(client.videoTimings().matches("video-http " + pattern));
            check(!job.isDone());
        } finally {
            client.cancel();
            job.get(2,TimeUnit.SECONDS);
        }
        f.verify();
    }
    private static void videoTimings() throws Exception {
        stalledVideo(null, "headers=-1 bytes=-1 content=-1 server=-1");
        stalledVideo("", "headers=[0-9]+ bytes=-1 content=-1 server=123", "total;dur=123");
        String ping = ": heartbeat\n\ndata: {\"result\":\"  \"}\n\ndata: {\"reasoning_content\":\"hidden\"}\n\n";
        String noText = "headers=[0-9]+ bytes=[0-9]+ content=-1 server=-1";
        stalledVideo(ping, noText, "total;dur=8;desc=" + TOKEN);
        stalledVideo(ping, noText, "total;dur=10", "total;dur=20");
        stalledVideo(ping, noText, "total;dur=88888888");
        stalledVideo(ping + "data: {\"result\":\"雪\"}\n\n",
                "headers=[0-9]+ bytes=[0-9]+ content=[0-9]+ server=-1");
    }
    private static void cancelInFlight() throws Exception {
        Fake f = new Fake("");
        f.block = true;
        CompanionTextClient one = new CompanionTextClient();
        FutureTask<Void> job = new FutureTask<>(() -> { fails(() -> ask(one)); return null; });
        new Thread(job).start();
        check(f.reading.await(2,TimeUnit.SECONDS));
        check("wait".equals(one.progress()));
        one.cancel();
        one.cancel();
        job.get(2,TimeUnit.SECONDS);
        check("wait".equals(one.progress()));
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
        afterSharing();
        voiceTextStream();
        screenTurn();
        pooledScreenTurn();
        videoStream();
        verification();
        eventStream();
        errors();
        videoTimings();
        cancelInFlight();
        System.out.println("Companion text requests, cancellation and response checks passed");
    }
}
