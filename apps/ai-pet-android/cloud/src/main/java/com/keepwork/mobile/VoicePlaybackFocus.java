package com.keepwork.mobile;

/** Main-thread ownership, also read by the serial player before each write. */
final class VoicePlaybackFocus {
    static boolean eligible(int sdk, boolean personal, boolean floating, boolean sharing) {
        return sdk >= 31 && personal && (floating || sharing);
    }

    private volatile Object stream;
    private Object player;
    private long request;

    void granted(Object reply, Object device, long sequence) {
        player = device;
        request = sequence;
        stream = reply;
    }

    boolean owns(Object reply, Object device, long sequence) {
        return reply != null && stream == reply && player == device && sequence == request;
    }

    boolean end(Object reply) {
        if (reply == null || stream != reply) return false;
        clear();
        return true;
    }

    void clear() {
        stream = null;
        player = null;
    }
}
