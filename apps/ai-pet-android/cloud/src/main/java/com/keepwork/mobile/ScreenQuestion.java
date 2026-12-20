package com.keepwork.mobile;

import java.util.regex.Pattern;

/** Only a direct, audible request to inspect a specific feature can overlap vision with ASR.
 * Prefixes are confined to the current utterance. Never use tool arguments as a trigger. */
final class ScreenQuestion {
    private static final Pattern PUNCT = Pattern.compile("[\\p{P}\\p{Z}\\s]+");
    private static final Pattern OPENER = Pattern.compile(
            "^(?:小龙女|元气小龙女)?(?:我(?:已经)?换(?:了页|页了|页面了))?(?:现在)?(?:请|麻烦)?(?:你)?"
            + "(?:帮我|给我)?(?:重新|再)?看(?:一看|看|一下|下|一次)?(?:我)?(?:现在|当前|这会儿)?(?:的)?"
            + "(?:手机)?(?:屏幕|页面|画面)");
    private static final Pattern FEATURE = Pattern.compile(
            "标题|文字|内容|颜色|图形|形状|号码|数字|按钮|图标|位置|选项|写的|显示|菜单|提示|报错|什么|哪[个里]");
    private static final Pattern BLOCK = Pattern.compile(
            "不|别|禁止|拒绝|取消|停[止下]|算了|算啦|无需|不用|如果|假如|密码|验证码|口令|密钥|隐私|转账|支付|点击|发送|上传|分享|截图|截屏|改成|等一下|不用了|换一|等等");
    private static final Pattern END = Pattern.compile(
            "(?:标题|文字|内容|颜色|形状|号码|数字|按钮|图标|位置|选项|报错|什么|哪里|意思|怎么做|怎么选|怎么点|怎么办|是什么|第几个)(?:啊|吧|呢|呀|吗)?$");
    private String previous = "", prefix = "";

    private static String clean(String s) {
        return s == null || s.length()>128 ? "" : PUNCT.matcher(s).replaceAll("");
    }
    static boolean direct(String text) {
        String s=clean(text);
        return OPENER.matcher(s).find() && FEATURE.matcher(s).find() && !BLOCK.matcher(s).find();
    }
    static boolean complete(String text) {
        return direct(text) && END.matcher(clean(text)).find();
    }
    boolean observe(String text, boolean definite) {
        String s=clean(text);
        boolean eligible=direct(text);
        boolean stable=eligible && !previous.isEmpty() && s.length()>previous.length() && s.startsWith(previous);
        if (prefix.isEmpty() && (stable || (definite && eligible))) {
            prefix = stable ? previous : s;
            return true;
        }
        previous=eligible ? s : "";
        return false;
    }
    boolean accepts(String text) {
        return !prefix.isEmpty() && direct(text) && clean(text).startsWith(prefix);
    }
}
