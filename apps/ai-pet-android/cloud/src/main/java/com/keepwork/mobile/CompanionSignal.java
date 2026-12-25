package com.keepwork.mobile;

/** One gesture above the character. Sharing has its own persistent foot mark. */
enum CompanionSignal {
    IDLE("开始语音"), LISTEN("正在听"), THINK("思考中"), SPEAK("正在说"),
    ASK("看手机屏幕"), ALERT("有新提醒"), MUTED("已静音"), PAUSE("继续语音"),
    CONNECTING("连接中"), BUFFERING("本机收音中，连接后发送"), SHARE("正在共享屏幕");

    final String label;

    CompanionSignal(String label) { this.label = label; }

    static CompanionSignal idle(boolean resume, boolean waiting, boolean attention) {
        if (waiting) return THINK;
        if (resume) return PAUSE;
        return attention ? ALERT : IDLE;
    }

    static CompanionSignal voice(String state, boolean connecting, boolean paused,
                                 boolean muted, boolean invite) {
        if (paused) return PAUSE;
        if (muted) return MUTED;
        if ("buffering".equals(state)) return BUFFERING;
        if (connecting || "starting".equals(state)) return CONNECTING;
        if (invite) return ASK;
        if ("speaking".equals(state)) return SPEAK;
        if ("thinking".equals(state)) return THINK;
        // Only a positive listening event means the microphone is live and ready.
        return "listening".equals(state) ? LISTEN : CONNECTING;
    }
}
