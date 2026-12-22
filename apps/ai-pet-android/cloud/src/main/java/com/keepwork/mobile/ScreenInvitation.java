package com.keepwork.mobile;

import java.util.regex.Pattern;

/** A spoken request can suggest a button. It never starts capture or authorizes a read. */
final class ScreenInvitation {
    private static final Pattern SPACING = Pattern.compile("[\\p{P}\\p{Z}\\s]+");
    private static final String ENABLE = "(?:打开|开启|启动|开始|开)(?:一下|下)?";
    // Keep homophones tied to 手机. A bare 屏 may end a short request, never 屏蔽.
    private static final String DISPLAY = "我?(?:现在|当前|这会儿|这边)?的?(?:这[个台部])?"
            + "(?:(?:手机(?:上的?|的)?)?(?:屏幕|画面|看屏(?!蔽)|屏(?:功能)?[吗嘛吧啊呀呢]?$)"
            + "|手机的?(?:平幕|平木|屏木|螢幕|萤幕))";
    private static final Pattern REQUEST = Pattern.compile(
            "(?:^|请|麻烦你?|你|给我|帮我|让你|能不能|能否|可以|小龙女|大肥鱼|豆包)"
                    + "(?:现在)?(?:能|直接|再|重新|来)?"
                    + "(?:(?:看(?:看|一看|一眼|一下|下|到|见|得到|得见|得清)?"
                    + "|瞧(?:瞧|一下|下|一眼)?|查看|(?:我想要?|我要)?(?:[共分]享(?:一下|下)?|" + ENABLE + "))" + DISPLAY
                    + "|把(?:手机)?(?:看屏幕?|屏幕共享|共享屏幕)(?:功能)?" + ENABLE + ")");
    private static final Pattern EXCLUDE = Pattern.compile(
            "不(?:要|用|许|能|想|需要|准|可以|让|允许|看|必|希望)"
                    + "|禁止|拒绝|无需|停止|关闭|取消|算了|算啦|电脑|隐私|如果|假如|屏幕(?:伤眼|的?时间太长)");

    private static boolean blocked(String text, String words) {
        String statement = words.replace("能不能", "能").replace("可不可以", "可以")
                .replace("可以不可以", "可以");
        // Distinguish 识别 from 知识，别看 before collapsing punctuation.
        return text.replace("识别", "").contains("别") || EXCLUDE.matcher(statement).find()
                || ScreenFacts.sensitive(text) || ScreenFacts.sensitive(words);
    }

    static boolean requested(String text) {
        if (text == null || text.length() > 160) return false;
        String words = SPACING.matcher(text).replaceAll("");
        return !blocked(text, words) && REQUEST.matcher(words).find();
    }

    // Keep only the owning call. A new partial transcript must not make the
    // invitation flicker, but a refusal withdraws it even before ASR is final.
    private String owner = "";

    void userSpeech(String call, String text, boolean complete) {
        if (complete) owner = requested(text) ? call : "";
        else if (pending(call) && (text == null || text.length() > 160
                || blocked(text, SPACING.matcher(text).replaceAll("")))) clear();
    }

    boolean pending(String call) { return !owner.isEmpty() && owner.equals(call); }
    void clear() { owner = ""; }

    // Each dial gets a new key, even when redialing the same companion.
    static boolean matchesCall(String requested, String selected, String running, boolean ready) {
        return selected.equals(requested) && selected.equals(running) && (selected.isEmpty() || ready);
    }
}
