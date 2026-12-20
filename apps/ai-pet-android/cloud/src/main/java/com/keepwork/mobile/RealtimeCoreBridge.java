package com.keepwork.mobile;

import java.nio.charset.StandardCharsets;

/** JNI bridge into shared Rust `keepwork-mobile-core` realtime voice & E2EE key derivation. */
final class RealtimeCoreBridge {
    static {
        System.loadLibrary("keepwork_mobile");
    }

    // JNI's Modified UTF-8 encodes supplementary characters as surrogate pairs.
    // Rust accepts only UTF-8, including on the return path.
    private static native long createBytes(byte[] configJson);
    private static native byte[] feedBytes(long handle, byte[] json, boolean local);

    static long create(String configJson) {
        return createBytes(configJson.getBytes(StandardCharsets.UTF_8));
    }

    private static String feed(long handle, String json, boolean local) {
        byte[] result = feedBytes(handle, json.getBytes(StandardCharsets.UTF_8), local);
        return result == null ? null : new String(result, StandardCharsets.UTF_8);
    }

    static String feedServerJson(long handle, String serverJson) {
        return feed(handle, serverJson, false);
    }

    static String feedLocalEvent(long handle, String eventJson) {
        return feed(handle, eventJson, true);
    }

    static native boolean shouldSendUplink(long handle);
    static native void destroy(long handle);
    static native String deriveTunnelKeys(String pairingToken, String deviceId);

    private RealtimeCoreBridge() {}
}
