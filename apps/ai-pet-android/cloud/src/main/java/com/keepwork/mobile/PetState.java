package com.keepwork.mobile;

/**
 * Unified lifecycle states for Android AI Chibi across floating overlay,
 * workspace header, standby screen, and voice sheet.
 */
enum PetState {
    IDLE("idle", "待命中"),
    LISTENING("listening", "聆听中"),
    THINKING("thinking", "思考中"),
    WORKING("thinking", "工作中"),
    WAITING_APPROVAL("listening", "等待确认"),
    SPEAKING("speaking", "播报中"),
    HAPPY("happy", "完成啦"),
    ERROR("error", "遇到异常"),
    SLEEPING("sleeping", "休息中");

    final String corePose;
    final String label;

    PetState(String corePose, String label) {
        this.corePose = corePose;
        this.label = label;
    }

    static PetState fromRelayPose(String raw) {
        if (raw == null) return IDLE;
        switch (raw) {
            case "listening": return LISTENING;
            case "thinking": return THINKING;
            case "working": return WORKING;
            case "waiting_approval": return WAITING_APPROVAL;
            case "speaking": return SPEAKING;
            case "happy": return HAPPY;
            case "error": return ERROR;
            case "sleeping": return SLEEPING;
            default: return IDLE;
        }
    }
}
