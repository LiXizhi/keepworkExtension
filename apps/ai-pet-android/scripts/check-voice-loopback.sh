#!/bin/sh
# Real TLS and WSS on IPv4 loopback. No Android runtime, login or sound input.
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
jdk="${JAVA_HOME:-$root/.toolchains/jdk-17.0.21+9/Contents/Home}"
sdk="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$root/.toolchains/android-sdk}}/platforms/android-35/android.jar"
src="$root/cloud/src/main/java/com/keepwork/mobile"
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
cat > "$out/VoiceFakes.java" <<'JAVA'
package com.keepwork.mobile;
final class RelayStore {
    RelayStore(android.content.Context app) { throw new AssertionError("unexpected login access"); }
    String keepworkToken() { throw new AssertionError(); }
}
final class CompanionSession {
    static final class VoiceLogin {
        static VoiceLogin read(android.content.Context app) { throw new AssertionError("unexpected pairing access"); }
        String authenticatedScope() { throw new AssertionError(); }
    }
}
final class BuildConfig {
    static final boolean PERSONAL_VOICE = false;
    static final String PERSONAL_SPEAKER = "";
    static final int PERSONAL_CERT = 0;
    static final String REALTIME_WS_URL = System.getProperty("loopback.voice.url");
    static final String REALTIME_PROVIDER="", CHAT_URL="", REALTIME_TICKET_BASE_URL="", API_BASE_URL="",
        REALTIME_START_PATH="", REALTIME_STOP_PATH="", REALTIME_PROTOCOL="";
}
JAVA
cat > "$out/Base64.java" <<'JAVA'
package android.util;
public final class Base64 {
    public static final int NO_WRAP = 2;
    public static String encodeToString(byte[] input, int flags) {
        if (flags != NO_WRAP) throw new AssertionError("expected unwrapped base64");
        return java.util.Base64.getEncoder().encodeToString(input);
    }
    public static byte[] decode(String input, int flags) {
        throw new AssertionError("loopback fixture must not access device pairing");
    }
}
JAVA
"$jdk/bin/javac" -encoding UTF-8 -classpath "$sdk" -d "$out" \
    "$out/VoiceFakes.java" "$out/Base64.java" \
    "$src/DoubaoRealtimeClient.java" "$src/VoiceTicketHttp.java" "$src/VoiceTransport.java" "$src/VoiceUplink.java" \
    "$src/VoiceAudio.java" "$src/PersonalVoice.java" \
    "$root/cloud/src/test/java/com/keepwork/mobile/VoiceLoopbackTest.java"

# Only this JVM trusts the temporary certificate. Hostname verification stays enabled.
"$jdk/bin/keytool" -genkeypair -alias loopback -keystore "$out/server.p12" -storepass fixture \
    -storetype PKCS12 -keyalg EC -groupname secp256r1 -validity 1 \
    -dname CN=loopback -ext SAN=ip:127.0.0.1
"$jdk/bin/keytool" -exportcert -alias loopback -keystore "$out/server.p12" -storepass fixture -file "$out/loopback.cer"
"$jdk/bin/keytool" -importcert -noprompt -alias loopback -keystore "$out/trust.p12" -storepass fixture \
    -storetype PKCS12 -file "$out/loopback.cer"
"$jdk/bin/java" -Djavax.net.ssl.keyStore="$out/server.p12" -Djavax.net.ssl.keyStorePassword=fixture \
    -Djavax.net.ssl.trustStore="$out/trust.p12" -Djavax.net.ssl.trustStorePassword=fixture \
    -cp "$out:$sdk" com.keepwork.mobile.VoiceLoopbackTest
