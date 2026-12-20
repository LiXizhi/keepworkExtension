#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
jdk="${JAVA_HOME:-$root/.toolchains/jdk-17.0.21+9/Contents/Home}"
sdk="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$root/.toolchains/android-sdk}}"
jar="$sdk/platforms/android-35/android.jar"
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
src="$root/cloud/src/main/java/com/keepwork/mobile"
# Isolate the store's UI notification. This test never starts the app or touches login state.
cat > "$out/CompanionSession.java" <<'JAVA'
package com.keepwork.mobile;
final class CompanionSession {
    static void configurationChanged() { throw new AssertionError("unexpected store mutation"); }
}
JAVA
"$jdk/bin/javac" -encoding UTF-8 -classpath "$jar" -d "$out" \
    "$out/CompanionSession.java" \
    "$src/RelayClient.java" "$src/RelayStore.java" "$src/SessionProgress.java" \
    "$src/ConversationTimeline.java" "$src/RealtimeCoreBridge.java" \
    "$root/cloud/src/test/java/com/keepwork/mobile/RelayClientTest.java"
# android.jar throws on JSONObject construction. Supply only field access for parseSession.
cat > "$out/JSONObject.java" <<'JAVA'
package org.json;
public final class JSONObject {
    private final java.util.Map<String,Object> fields = new java.util.HashMap<>();
    public JSONObject put(String key, Object value) { fields.put(key, value); return this; }
    public boolean isNull(String key) { return fields.get(key) == null; }
    public String optString(String key) { return optString(key, ""); }
    public String optString(String key, String d) { return (String) fields.getOrDefault(key, d); }
    public boolean optBoolean(String key) { return (Boolean) fields.getOrDefault(key, false); }
    public long optLong(String key, long d) { return (Long) fields.getOrDefault(key, d); }
    public JSONArray optJSONArray(String key) { return (JSONArray) fields.get(key); }
    public JSONObject optJSONObject(String key) { return (JSONObject) fields.get(key); }
}
JAVA
"$jdk/bin/javac" -encoding UTF-8 -classpath "$jar" -d "$out" "$out/JSONObject.java"
"$jdk/bin/java" -cp "$out:$jar" com.keepwork.mobile.RelayClientTest
