package com.keepwork.mobile;

import java.util.regex.Pattern;

/** Only a direct, audible request to inspect a specific feature can overlap vision with ASR.
 * Prefixes are confined to the current utterance. Never use tool arguments as a trigger. */
final class ScreenQuestion {
    private static final Pattern PUNCT = Pattern.compile("[\\p{P}\\p{Z}\\s]+");
    // ASR may revise 换页 as 唤叶 and 只说 as 知说/之说. Normalize only
    // the page-change preamble BEFORE an explicit request and the verb
    // immediately AFTER its subject. Never skip an arbitrary lead-in.
    private static final Pattern PAGE = Pattern.compile(
            "^(?:我)?(?:已经)?(?:[换唤幻翻切](?:了|一|了个|到|到新)?(?:页面|[页叶夜业液])|翻了个页)了?"
            + "(?=(?:现在)?(?:请|麻烦)?(?:你)?(?:帮我|给我)?(?:重新|再)?看)");
    private static final Pattern OPENER = Pattern.compile(
            "^(?:小龙女|元气小龙女|大肥鱼|豆包)?(?:现在)?(?:请|麻烦)?(?:你)?"
            + "(?:帮我|给我)?(?:重新|再)?看(?:一看|看|一下|下|一次)?(?:我)?(?:现在|当前|这会儿)?(?:的)?"
            + "(?:手机)?(?:屏幕|页面|画面)");
    private static final Pattern FEATURE = Pattern.compile(
            "标题|文字|内容|颜色|图形|形状|号码|数字|按钮|图标|位置|选项|写的|显示|菜单|提示|报错|什么|哪[个里]");
    private static final Pattern BLOCK = Pattern.compile(
            "不|别|禁止|拒绝|取消|停[止下]|算了|算啦|无需|不用|如果|假如|密码|验证码|口令|密钥|隐私|转账|支付|点击|发送|上传|分享|截图|截屏|改成|等一下|不用了|换一|等等");
    private static final Pattern END = Pattern.compile(
            "(?:标题|文字|内容|颜色|形状|号码|数字|按钮|图标|位置|选项|报错|什么|哪里|意思|怎么做|怎么选|怎么点|怎么办|是什么|第几个)(?:啊|吧|呢|呀|吗)?$");
    private String previous = "", prefix = "";

    private static final Pattern DECLINE = Pattern.compile(
            "(?:别|不要|不用|不许|不能|不需要|无需)(?:再|继续)?看|算了|取消|停止(?:看|读|共享)|"
            + "(?:停止|关闭|结束|暂停|关掉)(?:看屏|截屏|(?:手机)?屏幕共享|共享)|"
            + "(?:不想|不许|不让|不希望|不要|不用|别|没(?:有)?(?:说)?)(?:让|请|叫|允许)?你?(?:再|继续)?"
            + "(?:看|读|上传|截图|截屏|录屏|共享|分享|获取画面)");
    private static final Pattern VISUAL_TARGET = Pattern.compile(
            "屏幕|看屏|画面|页面|手机上|按钮|图标|选项|菜单|进度条|弹窗|提示框|界面|网页|对话框|"
            + "(?:这个|那个|这里的?|那里的?|上面的?|下面的?|左边的?|右边的?)(?:字|颜色|图|标志|形状|数字|标题|报错)");
    private static final Pattern OLD_VIEW = Pattern.compile(
            "(?:刚才|刚刚|上次|之前|上一|前一).*(?:画面|屏幕|页面|镜头|视频|帧)");

    // Apply explicit refusals to model-initiated tools as well as early reads.
    // Brief follow-ups such as “这个按钮呢” need no repeated command prefix.
    static boolean refused(String text) {
        if (text == null || text.trim().isEmpty()) return true;
        String compact = videoSpelling(PUNCT.matcher(text).replaceAll(""));
        return DECLINE.matcher(compact).find() || ScreenFacts.sensitive(compact)
                || ScreenFacts.sensitive(text);
    }

    // A model may propose a read even if the utterance was an incomplete
    // video request or just ordinary conversation. Never promote it to a page read.
    private static final Pattern VIDEO_MENU = Pattern.compile(
            "(?:里|里面|上)?的?(?:视频|视频页面|视频播放|视频播放器)的?(?:菜单|设置|选项)"
            + "(?:里|中|上)?(?:显示)?(?:了)?(?:有什么|是什么|有哪些(?:选项|内容)?|在哪(?:里|儿)|怎么选)[呀呢吗]?");
    private static boolean requiresVideo(String text) {
        if (!VideoCommentary.needsAnchor(text)) return false;
        String compact = clean(text);
        java.util.regex.Matcher opener = OPENER.matcher(compact);
        return !opener.find() || !VIDEO_MENU.matcher(compact.substring(opener.end())).matches();
    }
    static boolean refusedTool(String text) {
        if (refused(text) || text.length() > 128) return true;
        if (VideoQuestion.complete(text)) return false;
        String words = videoSpelling(clean(text));
        return requiresVideo(text) || OLD_VIEW.matcher(words).find() || !VISUAL_TARGET.matcher(words).find();
    }

    private static String clean(String s) {
        if (s == null || s.length() > 128) return "";
        String compact = PUNCT.matcher(s).replaceAll("");
        String request = PAGE.matcher(compact).replaceFirst("");
        java.util.regex.Matcher lead = OPENER.matcher(request);
        if (lead.find()) {
            int end = lead.end();
            if (request.startsWith("知说",end) || request.startsWith("之说",end))
                request = request.substring(0,end)+"只说"+request.substring(end+2);
        }
        return request;
    }
    // The local decoder sometimes hears 笑点 as 效点. Match the entire
    // utterance so that e.g. 特效点, a second request or a cut-off stays untouched.
    private static final Pattern LOCAL_PUNCHLINE = Pattern.compile(
            "这[段个]视频(?:的|[，, ])?效点在哪[儿兒里][。！？.?!]?");

    // The paired recognizer can switch scripts between consecutive turns.
    // Map spelling only for a complete video question. No missing subjects,
    // predicates or permissions are inferred from the previous turn.
    static String localVideo(String text) {
        if (text == null || text.length() > 128 || refused(text)) return text;
        String mapped = videoSpelling(text);
        if (LOCAL_PUNCHLINE.matcher(mapped).matches())
            mapped = mapped.replace("效点","笑点").replace('兒','儿');
        return !mapped.equals(text) && VideoQuestion.complete(mapped) && complete(mapped) ? mapped : text;
    }

    static String rejectionStage(String text) {
        if (refused(text)) return "voice-local-refused";
        String plain = videoSpelling(text);
        if (VideoQuestion.requested(plain)) return "voice-local-incomplete";
        if (plain.contains("视频") || plain.contains("帧") || plain.contains("镜头"))
            return "voice-local-unsupported-video";
        return "voice-local-no-video-anchor";
    }

    static String videoSpelling(String text) {
        return text.replace('視','视').replace('頻','频').replace('鈕','钮')
                .replace('顏','颜').replace('麼','么').replace('個','个').replace('機','机')
                .replace('請','请').replace('螢','屏').replace('畫','画').replace('幀','帧')
                .replace('這','这').replace('裡','里').replace('裏','里').replace('單','单')
                .replace('詞','词').replace('頭','头').replace('遊','游').replace('戲','戏')
                .replace('動','动').replace('說','说').replace('現','现').replace('當','当')
                .replace('邊','边').replace('側','侧').replace('頂','顶').replace('標','标')
                .replace('圖','图').replace('場','场').replace('發','发').replace('幹','干')
                .replace('語','语').replace('勢','势').replace('寫','写').replace("写著","写着")
                .replace('變','变').replace('剛','刚').replace('與','与').replace('樣','样')
                .replace('臺','台').replace('給','给').replace('幫','帮').replace('來','来')
                .replace('話','话').replace('點','点').replace('過','过').replace('較','较')
                .replace('區','区').replace('別','别').replace('號','号').replace('驗','验')
                .replace('證','证').replace('碼','码').replace('題','题').replace('為','为')
                .replace('對','对').replace('從','从').replace('結','结').replace('鏡','镜')
                .replace('髮','发').replace('幾','几').replace('舊','旧').replace('劇','剧').replace('嗎','吗')
                .replace('關','关').replace('閉','闭').replace('暫','暂').replace('許','许')
                .replace('沒','没').replace('讓','让').replace('傳','传').replace('錄','录')
                .replace('講','讲').replace('處','处').replace('稱','称').replace('據','据');
    }

    static boolean direct(String text) {
        String s=clean(text);
        if (s.isEmpty() || refused(text)) return false;
        // Only an anchored comparison may use “不同” or “不一样”.
        if (VideoCommentary.accepts(text)) return true;
        if (OLD_VIEW.matcher(videoSpelling(s)).find()) return false;
        if (BLOCK.matcher(s).find()) return false;
        return VideoQuestion.requested(text) || (!requiresVideo(text)
                && OPENER.matcher(s).find() && FEATURE.matcher(s).find());
    }
    static boolean complete(String text) {
        return direct(text) && (VideoQuestion.complete(text) || END.matcher(clean(text)).find());
    }
    static boolean canUseWarmVideo(String text) {
        return VideoQuestion.complete(text) && direct(text);
    }
    static String detail(String text) {
        String question = clean(text);
        if (!direct(question)) return "";
        return OPENER.matcher(question).replaceFirst("");
    }

    boolean observe(String text, boolean definite) {
        String s=clean(text);
        // Ask about the frame at the end of the question. A partial video
        // description can still change which object the speaker is asking about.
        if (!definite && VideoCommentary.needsAnchor(text)) return false;
        boolean eligible=direct(text);
        boolean stable=eligible && !previous.isEmpty() && s.length()>previous.length() && s.startsWith(previous);
        if (definite && requiresVideo(text) && !VideoQuestion.complete(text)) return false;
        if (prefix.isEmpty() && (stable || (definite && eligible))) {
            prefix = stable && FEATURE.matcher(previous).find() ? previous : s;
            return true;
        }
        // An audible, complete subject may be the first of two prefixes,
        // but never dispatch a draft without a specific, supported feature.
        previous=OPENER.matcher(s).find() && !BLOCK.matcher(s).find() ? s : "";
        return false;
    }
    boolean accepts(String text) {
        return !prefix.isEmpty() && direct(text) && clean(text).startsWith(prefix);
    }

    boolean canReadAloud(String text, boolean finalTranscript) {
        return finalTranscript && accepts(text) && complete(text);
    }
}
