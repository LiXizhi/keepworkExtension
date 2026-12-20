#!/bin/sh
# Offline TCP race and preconnect tests. No credentials or network calls.
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
jdk="${JAVA_HOME:-$root/.toolchains/jdk-17.0.21+9/Contents/Home}"
sdk="${ANDROID_HOME:-$root/.toolchains/android-sdk}/platforms/android-35/android.jar"
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
# Stub Android login access and product settings for the JVM-only writer test.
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
    static final String REALTIME_PROVIDER="", CHAT_URL="", REALTIME_TICKET_BASE_URL="", API_BASE_URL="",
        REALTIME_START_PATH="", REALTIME_STOP_PATH="", REALTIME_PROTOCOL="", REALTIME_WS_URL="";
}
JAVA
"$jdk/bin/javac" -encoding UTF-8 -classpath "$sdk" -d "$out" \
    "$out/VoiceFakes.java" \
    "$root/cloud/src/main/java/com/keepwork/mobile/DoubaoRealtimeClient.java" \
    "$root/cloud/src/main/java/com/keepwork/mobile/PersonalVoice.java" \
    "$root/cloud/src/main/java/com/keepwork/mobile/VoiceTicketHttp.java" \
    "$root/cloud/src/main/java/com/keepwork/mobile/VoicePreconnect.java" \
    "$root/cloud/src/test/java/com/keepwork/mobile/VoiceWarmupTest.java" \
    "$root/cloud/src/main/java/com/keepwork/mobile/VoiceTransport.java" \
    "$root/cloud/src/test/java/com/keepwork/mobile/VoiceTransportTest.java"
"$jdk/bin/java" -cp "$out:$sdk" com.keepwork.mobile.VoiceTransportTest
"$jdk/bin/java" -cp "$out:$sdk" com.keepwork.mobile.VoiceWarmupTest
