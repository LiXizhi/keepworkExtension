#!/bin/sh
# Standalone, offline JVM check. Compile the production client against the actual Android API.
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
jdk="${JAVA_HOME:-$root/.toolchains/jdk-17.0.21+9/Contents/Home}"
sdk="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$root/.toolchains/android-sdk}}"
jar="$sdk/platforms/android-35/android.jar"
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
cat > "$out/BuildConfig.java" <<'JAVA'
package com.keepwork.mobile;
final class BuildConfig {
    static String API_BASE_URL = "https://api.keepwork.com/core/v0";
    static String REALTIME_TICKET_BASE_URL = API_BASE_URL;
    static String REALTIME_PROVIDER = "keepwork-doubao-s2s3";
}
JAVA
"$jdk/bin/javac" -encoding UTF-8 -classpath "$jar" -d "$out" \
    "$out/BuildConfig.java" \
    "$root/cloud/src/main/java/com/keepwork/mobile/CompanionTextClient.java" \
    "$root/cloud/src/test/java/com/keepwork/mobile/CompanionTextClientTest.java"

# android.jar has compile-time stubs only. Accept a JVM org.json jar, or back the
# small API subset exercised here with the Gson already bundled in local Gradle.
json="${ANDROID_JSON_JAR:-}"
if [ -z "$json" ]; then
    json="$root/.toolchains/gradle-8.11.1/lib/gson-2.10.jar"
    cat > "$out/JSONObject.java" <<'JAVA'
package org.json;
import com.google.gson.*;
public class JSONObject {
    final JsonObject value;
    public JSONObject() { value = new JsonObject(); }
    public JSONObject(String s) { this(JsonParser.parseString(s).getAsJsonObject()); }
    JSONObject(JsonObject value) { this.value = value; }
    public String toString() { return value.toString(); }
    public JSONObject put(String key, Object v) {
        value.add(key, v instanceof JSONArray ? ((JSONArray)v).value : v instanceof JSONObject ? ((JSONObject)v).value : new Gson().toJsonTree(v));
        return this;
    }
    public JSONObject put(String key, boolean v) { value.addProperty(key, v); return this; }
    public JSONObject put(String key, int v) { value.addProperty(key, v); return this; }
    public boolean isNull(String key) { return !value.has(key) || value.get(key).isJsonNull(); }
    public Object opt(String key) {
        if (isNull(key)) return null;
        JsonElement e = value.get(key);
        if (e.isJsonPrimitive() && e.getAsJsonPrimitive().isString()) return e.getAsString();
        if (e.isJsonPrimitive() && e.getAsJsonPrimitive().isBoolean()) return e.getAsBoolean();
        return e;
    }
    public boolean optBoolean(String key, boolean d) { return isNull(key) ? d : value.get(key).getAsBoolean(); }
    public boolean optBoolean(String key) { return optBoolean(key, false); }
    public String getString(String key) { return value.get(key).getAsString(); }
    public String optString(String key, String d) { return isNull(key) ? d : getString(key); }
    public JSONArray optJSONArray(String key) {
        return !isNull(key) && value.get(key).isJsonArray() ? new JSONArray(value.getAsJsonArray(key)) : null;
    }
    public JSONObject optJSONObject(String key) {
        return !isNull(key) && value.get(key).isJsonObject() ? new JSONObject(value.getAsJsonObject(key)) : null;
    }
}
JAVA
    cat > "$out/JSONArray.java" <<'JAVA'
package org.json;
import com.google.gson.*;
public class JSONArray {
    final JsonArray value;
    public JSONArray() { value = new JsonArray(); }
    JSONArray(JsonArray value) { this.value = value; }
    public JSONArray put(Object v) { value.add(v instanceof JSONObject ? ((JSONObject)v).value : JsonParser.parseString(v.toString())); return this; }
    public int length() { return value.size(); }
    public JSONObject getJSONObject(int i) { return new JSONObject(value.get(i).getAsJsonObject()); }
    public JSONObject optJSONObject(int i) { return i < length() ? getJSONObject(i) : null; }
}
JAVA
    cat > "$out/JSONTokener.java" <<'JAVA'
package org.json;
public class JSONTokener {
    private final String s;
    public JSONTokener(String s) { this.s = s; }
    public Object nextValue() { return new JSONObject(s); }
    public char nextClean() { return 0; } // JsonParser.parseString consumes the entire value.
}
JAVA
    "$jdk/bin/javac" -encoding UTF-8 -classpath "$json" -d "$out" "$out"/JSON*.java
fi
"$jdk/bin/java" -cp "$out:$json:$jar" com.keepwork.mobile.CompanionTextClientTest
