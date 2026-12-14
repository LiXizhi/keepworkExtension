package com.keepwork.mobile;

/** JNI bridge into shared Rust `keepwork-mobile-core` realtime voice & E2EE key derivation. */
final class RealtimeCoreBridge {
    static {
        System.loadLibrary("keepwork_mobile");
    }

    static native long create(String configJson);
    static native String feedServerJson(long handle, String serverJson);
    static native String feedLocalEvent(long handle, String eventJson);
    static native boolean shouldSendUplink(long handle);
    static native void destroy(long handle);
    static native String deriveTunnelKeys(String pairingToken, String deviceId);

    private RealtimeCoreBridge() {}
}
