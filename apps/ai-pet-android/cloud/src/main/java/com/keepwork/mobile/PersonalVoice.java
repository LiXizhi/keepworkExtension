package com.keepwork.mobile;

import android.content.Context;
import android.content.SharedPreferences;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.Base64;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.InetAddress;
import java.net.Proxy;
import java.net.Socket;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.security.KeyStore;
import java.security.cert.CertificateFactory;
import java.security.cert.X509Certificate;
import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;
import javax.net.ssl.HttpsURLConnection;
import javax.net.ssl.SSLContext;
import javax.net.ssl.SSLParameters;
import javax.net.ssl.SSLSocket;
import javax.net.ssl.SSLSocketFactory;
import javax.net.ssl.TrustManagerFactory;
import org.json.JSONObject;

/** The Mac alone holds the vendor key. Never send login credentials to this transport. */
final class PersonalVoice {
    static final String SPEAKER = BuildConfig.PERSONAL_SPEAKER;
    static final String DEFAULT_HOST = "192.168.1.2";
    static final String LABEL = "元气小龙女";
    private static final String STORE = "baifan-personal-voice-v1";
    private static final int PORT = 19761;

    private PersonalVoice() {}
    static boolean isPersonal(String id) { return BuildConfig.PERSONAL_VOICE && SPEAKER.equals(id); }

    // A paired fish voice is selected at runtime, never inferred from a gateway S_ ID.
    static boolean validFishSpeaker(String id) {
        return BuildConfig.PERSONAL_VOICE && id != null && !SPEAKER.equals(id)
                && id.matches("S_[a-zA-Z0-9_-]{4,254}");
    }

    static boolean validRoute(String path, String fishSpeaker) {
        return fishSpeaker == null ? "/rt".equals(path) || "/tts".equals(path)
                : validFishSpeaker(fishSpeaker) && ("/fish/rt".equals(path) || "/fish/tts".equals(path));
    }

    // Only endpoints provisioned in this build's public certificate. No URLs from user input.
    static boolean validHost(String ip) {
        return DEFAULT_HOST.equals(ip) || "127.0.0.1".equals(ip) || "10.0.2.2".equals(ip);
    }

    // An explicitly forwarded USB port can reach the same paired Mac when
    // the LAN is unavailable. Only vary TCP addresses, never the TLS identity,
    // original pairing, WSS host or port. No credentials precede verification.
    static InetAddress[] voiceAddresses(String host) throws IOException {
        if (!validHost(host)) throw new IOException("个人语音地址无效");
        InetAddress primary = InetAddress.getByName(host);
        if (!DEFAULT_HOST.equals(host)) return new InetAddress[]{primary};
        return new InetAddress[]{primary, InetAddress.getByName("127.0.0.1")};
    }

    private static SharedPreferences prefs(Context c) {
        return c.getSharedPreferences(STORE, Context.MODE_PRIVATE);
    }
    static String host(Context c) { return prefs(c).getString("host", DEFAULT_HOST); }
    static boolean paired(Context c, String scope) {
        if (!BuildConfig.PERSONAL_VOICE) return false;
        SharedPreferences p = prefs(c);
        String owner = p.getString("owner", "");
        return p.contains("encrypted") && validHost(host(c))
                && (owner.isEmpty() || owner.equals(scope));
    }
    static synchronized void forget(Context c) {
        prefs(c).edit().clear().apply();
    }

    static final class Route {
        final String url;
        final String token;
        final String fishSpeaker;
        final VoiceTransport.Network network;
        private Route(String host, String path, String secret, SSLSocketFactory sockets, String fishSpeaker) {
            this.fishSpeaker = fishSpeaker;
            url = "wss://" + host + ":" + PORT + path;
            token = secret;
            network = new VoiceTransport.Network() {
                @Override InetAddress[] resolve(String name) throws IOException {
                    if (!host.equals(name)) throw new IOException();
                    return voiceAddresses(host);
                }
                @Override Socket secure(Socket tcp, String name, int port) throws IOException {
                    if (!host.equals(name) || port != PORT) throw new IOException();
                    SSLSocket ssl = (SSLSocket) sockets.createSocket(tcp, host, PORT, true);
                    ssl.setSoTimeout(8000);
                    SSLParameters params = ssl.getSSLParameters();
                    params.setEndpointIdentificationAlgorithm("HTTPS");
                    ssl.setSSLParameters(params);
                    ssl.startHandshake();
                    return ssl;
                }
            };
        }
    }

    // A dedicated trust store with one local leaf certificate, including the relay IP SANs.
    // Never change platform trust, the Keepwork client or the default HTTPS hostname verifier.
    private static SSLSocketFactory sockets(Context c) throws Exception {
        KeyStore anchors = KeyStore.getInstance(KeyStore.getDefaultType());
        anchors.load(null, null);
        try (InputStream in = c.getResources().openRawResource(BuildConfig.PERSONAL_CERT)) {
            X509Certificate cert = (X509Certificate) CertificateFactory.getInstance("X.509").generateCertificate(in);
            cert.checkValidity();
            anchors.setCertificateEntry("local", cert);
        }
        TrustManagerFactory tm = TrustManagerFactory.getInstance(TrustManagerFactory.getDefaultAlgorithm());
        tm.init(anchors);
        SSLContext tls = SSLContext.getInstance("TLS");
        tls.init(null, tm.getTrustManagers(), null);
        return tls.getSocketFactory();
    }

    private static SecretKey deviceKey(boolean create) throws Exception {
        KeyStore ks = KeyStore.getInstance("AndroidKeyStore");
        ks.load(null);
        if (ks.containsAlias(STORE)) return (SecretKey) ks.getKey(STORE, null);
        if (!create) throw new IOException();
        KeyGenerator generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore");
        generator.init(new KeyGenParameterSpec.Builder(STORE,
                KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE).setKeySize(256).build());
        return generator.generateKey();
    }

    private static byte[] binding(String ip, String owner) {
        return (ip + "/" + SPEAKER + "/" + owner).getBytes(StandardCharsets.UTF_8);
    }

    private static void save(Context c, String ip, String token, String owner) throws Exception {
        Cipher seal = Cipher.getInstance("AES/GCM/NoPadding");
        seal.init(Cipher.ENCRYPT_MODE, deviceKey(true));
        seal.updateAAD(binding(ip, owner));
        byte[] wrapped = seal.doFinal(token.getBytes(StandardCharsets.US_ASCII));
        if (!prefs(c).edit().putString("host", ip).putString("owner", owner)
                .putString("iv", Base64.encodeToString(seal.getIV(), Base64.NO_WRAP))
                .putString("encrypted", Base64.encodeToString(wrapped, Base64.NO_WRAP)).commit())
            throw new IOException();
    }

    // Off the UI thread. An offline pairing binds to the first authenticated login on first use.
    static synchronized Route route(Context c, String endpoint, String fishSpeaker) throws IOException {
        try {
            if (!"/rt".equals(endpoint) && !"/tts".equals(endpoint)) throw new IOException();
            String path = fishSpeaker == null ? endpoint : "/fish" + endpoint;
            if (!validRoute(path, fishSpeaker)) throw new IOException();
            String scope = CompanionSession.VoiceLogin.read(c).authenticatedScope();
            if (scope.isEmpty() || !paired(c, scope)) throw new IOException();
            SharedPreferences p = prefs(c);
            String ip = host(c), owner = p.getString("owner", "");
            Cipher open = Cipher.getInstance("AES/GCM/NoPadding");
            open.init(Cipher.DECRYPT_MODE, deviceKey(false),
                    new GCMParameterSpec(128, Base64.decode(p.getString("iv", ""), Base64.NO_WRAP)));
            open.updateAAD(binding(ip, owner));
            String secret = new String(open.doFinal(Base64.decode(
                    p.getString("encrypted", ""), Base64.NO_WRAP)), StandardCharsets.US_ASCII);
            if (!secret.matches("[A-Za-z0-9_-]{43}")) throw new IOException();
            if (owner.isEmpty()) save(c, ip, secret, scope);
            return new Route(ip, path, secret, sockets(c), fishSpeaker);
        } catch (Exception unavailable) {
            throw new IOException("请到「小家 → 个人设置 → 伙伴声音」配对个人语音");
        }
    }

    // UI owns the lifecycle check. Keep the single-use code out of the URL, Intents and logs.
    static String redeem(Context c, String ip, String code) throws IOException {
        if (!BuildConfig.PERSONAL_VOICE || !validHost(ip) || !code.matches("[0-9]{8}")) throw new IOException();
        HttpsURLConnection con = null;
        try {
            URL endpoint = new URL("https", ip, PORT, "/pair");
            con = (HttpsURLConnection) endpoint.openConnection(Proxy.NO_PROXY);
            con.setSSLSocketFactory(sockets(c));
            con.setInstanceFollowRedirects(false);
            con.setUseCaches(false);
            con.setRequestMethod("POST");
            con.setDoOutput(true);
            con.setConnectTimeout(4500);
            con.setReadTimeout(5000);
            con.setRequestProperty("Content-Type", "application/json");
            byte[] data = new JSONObject().put("code", code).toString().getBytes(StandardCharsets.UTF_8);
            con.setFixedLengthStreamingMode(data.length);
            try (OutputStream out = con.getOutputStream()) { out.write(data); }
            int status = con.getResponseCode();
            if (status == 401 || status == 403 || status == 429) return "";
            if (status != 200) throw new IOException();
            try (InputStream in = con.getInputStream()) {
                ByteArrayOutputStream response = new ByteArrayOutputStream();
                byte[] buffer = new byte[512];
                int n;
                while ((n = in.read(buffer)) != -1) {
                    if (response.size()+n > 2048) throw new IOException();
                    response.write(buffer, 0, n);
                }
                String token = new JSONObject(response.toString("UTF-8")).getString("token");
                if (!token.matches("[A-Za-z0-9_-]{43}")) throw new IOException();
                return token;
            }
        } catch (Exception invalid) {
            throw new IOException("个人语音连接失败");
        } finally { if (con != null) con.disconnect(); }
    }

    static synchronized void remember(Context c, String ip, String token, String scope) throws IOException {
        try {
            if (!validHost(ip) || !token.matches("[A-Za-z0-9_-]{43}")) throw new IOException();
            save(c, ip, token, scope);
        } catch (Exception unavailable) { throw new IOException("无法保存配对，请重新获取配对码"); }
    }
}
