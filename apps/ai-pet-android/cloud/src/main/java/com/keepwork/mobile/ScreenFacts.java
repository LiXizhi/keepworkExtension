package com.keepwork.mobile;

import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * Direct personal readout is reserved for short, literal visual attributes.
 * Build it from a closed vocabulary, never speak arbitrary screen text.
 * Ambiguity, instructions or missing facts fall back to the conversation.
 */
final class ScreenFacts {
    private ScreenFacts() {}
    private static final Pattern ASK = Pattern.compile(
            "(?:请|麻烦|帮我|给我|直接|只|说出|说|告诉我|读出|读|回答|报出|报|描述|一下|一下子|"
            + "现在|当前|这个|它|页面|屏幕|上面|上|中|显示|写着|的|是|有|什么|哪种|在哪|哪里|"
            + "和|及|与|还有|图案|图形|物体|图片|标志|图标|按钮|几何|"
            + "颜色|色彩|形状|形态|位置|方位|[一二两三123]位|数字|号码|编号|呢|吧|吗)++");
    private static final Pattern COLOR = Pattern.compile(
            "(?:浅|深|亮|暗|淡|天|海|草|橙|金|银|粉|玫瑰|墨|翠|青)?[黑白红黄蓝绿橙紫粉灰棕青金银褐橘]色");
    private static final Pattern SHAPE = Pattern.compile(
            "圆角矩形|正方形|长方形|矩形|正圆形|椭圆形|半圆形|圆形|圆圈|方形|菱形|梯形|平行四边形|"
            + "(?:正|等边|直角|等腰)?三角形|(?:正)?[四五六七八九十]边形|五角星|星形|心形|十字形|箭头|圆|三角");
    private static final Pattern NUMBER = Pattern.compile("[0-9]{1,3}(?![0-9])|[零一二三四五六七八九]{1,3}");
    private static final Pattern POSITION = Pattern.compile(
            "正中间|正中央|正中心|居中|中间|中央|中心|[左右][上下]角|[上下左右][方侧边]|[顶底]部");
    private static final Pattern DECORATION = Pattern.compile(
            "(?:屏幕|画面|页面|图中|显示|可见|图案|图形|图标|按钮|下方的数字|"
            + "颜色|形状|位置|数字|号码|编号|文字|标有|写着|一个|上|有|是|为|和|及|的|在|"
            + "[，、。：；:;, .\\n])++");

    private static final Pattern PRIVATE = Pattern.compile(
            "密码|口令|验证码|校验码|密钥|私钥|助记词|动态码|支付码|安全码|passcode|password"
            + "|(?<![a-z])(?:otp|pin|one[ -]?time[ -]?code|verification[ -]?code)(?![a-z])",
            Pattern.CASE_INSENSITIVE);
    static boolean sensitive(String result) { return PRIVATE.matcher(result).find(); }

    private static String unique(Pattern pattern, String s) {
        Matcher m = pattern.matcher(s);
        if (!m.find()) return "";
        String value = m.group();
        return m.find() ? null : value;
    }

    static boolean supportsReadout(String question) {
        String ask = ScreenQuestion.detail(question);
        return ASK.matcher(ask).matches()
                && (ask.contains("颜色") || ask.contains("色彩") || ask.contains("形状")
                || ask.contains("形态") || ask.contains("数字") || ask.contains("号码")
                || ask.contains("编号") || ask.contains("位置") || ask.contains("在哪") || ask.contains("方位"));
    }

    private static String asciiDigits(String observation) {
        StringBuilder out = new StringBuilder(observation.length());
        for (int i = 0; i < observation.length(); i++) {
            char c = observation.charAt(i);
            out.append(c >= '０' && c <= '９' ? (char)('0' + (c - '０')) : c);
        }
        return out.toString();
    }

    static String describe(String question, String observation) {
        if (observation == null || observation.length() > 96) return "";
        observation = asciiDigits(observation);
        if (observation.matches("(?s).*[0-9零一二三四五六七八九]{4}.*")) return "";
        String ask = ScreenQuestion.detail(question);
        if (!ASK.matcher(ask).matches()) return "";
        boolean color = ask.contains("颜色") || ask.contains("色彩");
        boolean shape = ask.contains("形状") || ask.contains("形态");
        boolean number = ask.contains("数字") || ask.contains("号码") || ask.contains("编号");
        boolean position = ask.contains("位置") || ask.contains("在哪") || ask.contains("方位");
        if (!color && !shape && !position && !number) return "";
        String c=unique(COLOR,observation), s=unique(SHAPE,observation);
        if (c==null || s==null) return "";
        String n=unique(NUMBER,observation.replace("一个","").replace(s,"")), p=unique(POSITION,observation);
        if (n==null || p==null || (color && c.isEmpty()) || (shape && s.isEmpty())
                || (number && n.isEmpty()) || (position && p.isEmpty())) return "";
        if (number && (ask.contains("一位") || ask.contains("1位")) && n.length()!=1) return "";
        if (number && (ask.contains("两位") || ask.contains("二位") || ask.contains("2位")) && n.length()!=2) return "";
        if (number && (ask.contains("三位") || ask.contains("3位")) && n.length()!=3) return "";
        // Reject extra tokens and long digit runs, including delimited codes.
        String rest=observation.replace("一个","").replace(c,"").replace(s,"").replace(n,"").replace(p,"");
        if (!rest.isEmpty() && !DECORATION.matcher(rest).matches()) return "";
        String facts=(color?c:"")+(shape?s:"");
        if (position) facts+=(facts.isEmpty()?"":"，")+p;
        if (number) facts+=(facts.isEmpty()?"":"，")+n;
        return facts+"。";
    }
}
