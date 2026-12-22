package com.keepwork.mobile;

import java.util.HashMap;
import java.util.Map;

/** Shared elapsed-time limits across the home stage and the floating pet. Main thread only. */
final class DragonCuePolicy {
    static final String KEY = "dragon-live-sound";
    static final int OFF = 0, TOUCH_ONLY = 1, OCCASIONAL = 2;
    enum Source { TOUCH, RESPONSE, AMBIENT }

    private final Map<String, Long> repeats = new HashMap<>();
    private long nextTouch, nextResponse, nextAmbient;

    static String requested(MotionPack pack, Map<String,String> names, String prompt) {
        if (prompt == null || prompt.length() > 32) return "";
        String role = pack == MotionPack.FISH ? "大肥鱼" : "小龙女";
        String text = prompt.trim().replaceFirst("^(" + role + "[，, ]*)?(请你?|帮我)?(表演一下|表演|做个|来个|做一个) *", "");
        if (text.equals(prompt.trim())) return "";
        return names.getOrDefault(text.replaceFirst("[。！？!?]$", "").trim(), "");
    }

    // A topic is enough for a gesture. Only an unambiguous whole utterance merits a sound.
    static boolean contextual(String id, String prompt) {
        if (prompt == null || prompt.length() > 32) return false;
        String text = prompt.trim().replaceFirst("^小龙女[，, ]*", "")
                .replaceFirst("[呀啦啊哦吧]?[！!。~～]*$", "").trim();
        switch (id) {
            case "click_wave": return text.matches("你好|早安|挥挥手|挥手|(?i:hello)");
            case "bow_thanks": return text.matches("谢谢你?|辛苦了|感谢你?");
            case "birthday_candle": return text.matches("生日快乐|(今天)?(是)?我(的生日|过生日|生日)");
            case "red_envelope": return text.matches("(新年|春节)快乐|新年好|给你红包");
            case "hand_heart": case "finger_heart": case "high_five":
                return text.matches("(来|给我|给你|一起)?(个)?(手指比心|单手比心|比心|击掌)|我喜欢你");
            case "click_happy": case "laugh_bend":
                return text.matches("(我|今天)?(真开心|好开心)|笑一个|哈{3,8}|太好笑了");
            case "sleepy": case "stretch": case "coffee":
                return text.matches("晚安|我?好困|我?困了|伸个?懒腰|喝口水|喝咖啡");
            case "rain_check": case "snowball": case "scarf_wrap": case "fan_cool":
                return text.matches("(今天|外面|这里)?(下雨了|下雪了|好冷|好热)");
            case "fan_dance": case "robot_dance": case "tap_dance":
                return text.matches("(一起|给我)?跳[个支]?(机械舞|踢踏舞|扇子舞|舞)");
            default: return false;
        }
    }

    static boolean ambient(String id) {
        // Nonverbal cues only. The frequently repeated idle breath stays silent.
        switch (id) {
            case "idle_look": case "coffee": case "stretch": case "read":
            case "breath_release": case "peaceful_close": case "rice_ball":
            case "blow_soup": case "sleepy": case "sleep": case "warm_hands":
                return true;
            default: return false;
        }
    }

    static boolean enabled(int level, Source source, int hour) {
        if (source == Source.TOUCH) return level == TOUCH_ONLY || level == OCCASIONAL;
        return level == OCCASIONAL && hour >= 8 && hour < 22;
    }

    boolean accepts(String id, Source source, int level, int hour, long now, long idleSince) {
        if (!enabled(level, source, hour) || now < nextTouch || now < repeats.getOrDefault(id, 0L))
            return false;
        if (source == Source.TOUCH) return true;
        if (now < nextResponse) return false;
        if (source == Source.RESPONSE) return true;
        return ambient(id) && now >= nextAmbient && now - idleSince >= 90_000L;
    }

    // Called only after MediaPlayer.start succeeds. A hidden or blocked cue costs no budget.
    void played(String id, Source source, long now) {
        repeats.put(id, now + 90_000L);
        nextTouch = now + 12_000L;
        nextResponse = Math.max(nextResponse, now + (source == Source.TOUCH ? 30_000L : 60_000L));
        nextAmbient = now + 180_000L;
    }

    void afterVoice(long now) {
        nextTouch = Math.max(nextTouch, now + 3_000L);
        nextResponse = Math.max(nextResponse, now + 30_000L);
        nextAmbient = Math.max(nextAmbient, now + 90_000L);
    }
}
