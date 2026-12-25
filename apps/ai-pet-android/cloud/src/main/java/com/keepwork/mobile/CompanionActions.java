package com.keepwork.mobile;

import java.util.Arrays;
import java.util.Collections;
import java.util.List;

/** The pet handles interruption. The small row owns the remaining explicit actions. */
enum CompanionActions {
    START("bubble", "开始语音"), RESUME("play", "继续语音"),
    CONNECTING("more", "连接中"), MUTE("mic", "静音"), UNMUTE("mute", "已静音，点按开麦"),
    SCREEN("screen", "开始看屏"), STOP_SCREEN("stopShare", "停止共享"), END("stop", "结束语音"),
    DECLINE("close", "暂不共享"), REVIEW("screen", "看手机屏幕");

    final String icon, label;
    CompanionActions(String icon, String label) {
        this.icon = icon;
        this.label = label;
    }

    static List<CompanionActions> row(V5Toolbar bar, boolean sharing, boolean invite, boolean canShare) {
        if (bar.editing()) return Collections.emptyList();
        if (bar.mode != V5Toolbar.Mode.CALL) {
            if (!sharing) return Collections.emptyList();
            return Arrays.asList(bar.actions.contains(V5Toolbar.Action.RESUME) ? RESUME : START, STOP_SCREEN);
        }
        if (invite && !sharing && canShare) return Arrays.asList(DECLINE, REVIEW);
        CompanionActions voice;
        if (bar.actions.contains(V5Toolbar.Action.RESUME)) voice = RESUME;
        else if (bar.actions.contains(V5Toolbar.Action.UNMUTE)) voice = UNMUTE;
        else if (bar.actions.contains(V5Toolbar.Action.MUTE)) voice = MUTE;
        else voice = CONNECTING;
        if (sharing) return Arrays.asList(voice, STOP_SCREEN, END);
        if (canShare && (voice == MUTE || voice == UNMUTE)) return Arrays.asList(voice, SCREEN, END);
        return Arrays.asList(voice, END);
    }
}
