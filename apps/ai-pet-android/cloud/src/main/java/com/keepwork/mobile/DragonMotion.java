package com.keepwork.mobile;

import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Collection;
import java.util.Collections;
import java.util.HashSet;
import java.util.Locale;
import java.util.Random;
import java.util.Set;

/** Local, per-view policy. Only scene IDs are retained, never the dialogue used to choose them. */
final class DragonMotion {
    enum Mode {
        IDLE, FOCUS, CONNECT, LISTEN, THINK, SCREEN, SPEAK, MUTED, PAUSED, WORK, APPROVAL, SLEEP
    }

    static final class Clip {
        final String id;
        final PetState pose;
        final boolean loop;
        Clip(String id, PetState pose, boolean loop) {
            this.id = id;
            this.pose = pose;
            this.loop = loop;
        }
    }

    private final Random random;
    private final boolean fish;
    private final Set<String> available;
    private final ArrayDeque<String> recent = new ArrayDeque<>();
    private final ArrayList<String> shuffle = new ArrayList<>();
    private Mode mode = Mode.IDLE;
    private String hint = "";
    private boolean dragging, first = true;
    private int phase;
    private long lastTap = -1000;
    private int taps;

    DragonMotion(Collection<String> ids, Random random) {
        this(MotionPack.DRAGON, ids, random);
    }

    DragonMotion(MotionPack pack, Collection<String> ids, Random random) {
        fish = pack == MotionPack.FISH;
        this.random = random;
        available = new HashSet<>(ids);
    }

    static String pose(PetState state) {
        switch (state) {
            case LISTENING: return "listen";
            case SPEAKING: return "talk_small";
            case THINKING: return "think";
            case WORKING: return "work_busy";
            case WAITING_APPROVAL: return "work_wait";
            case HAPPY: return "work_done";
            case ERROR: return "work_error";
            case SLEEPING: return "sleep";
            default: return "idle_breath";
        }
    }

    static Mode conversation(boolean calling, String state, boolean paused, boolean muted,
                             boolean screenRequest) {
        if (paused || calling && "paused".equals(state)) return Mode.PAUSED;
        // Muting the microphone does not silence the speaker.
        if (calling && "speaking".equals(state)) return Mode.SPEAK;
        if (muted) return Mode.MUTED;
        if (screenRequest) return Mode.SCREEN;
        if (!calling) return null;
        switch (state) {
            case "thinking": return Mode.THINK;
            case "interrupted":
            case "buffering":
            case "listening": return Mode.LISTEN;
            case "failed":
            case "ended": return Mode.PAUSED;
            default: return Mode.CONNECT;
        }
    }

    void reset() {
        mode = Mode.IDLE;
        first = true;
        hint = "";
        dragging = false;
        recent.clear();
        shuffle.clear();
        phase = taps = 0;
        lastTap = -1000;
    }

    // Repeated subtitles, status polls and layout notifications never restart a clip.
    Clip update(Mode next, String topic) {
        hint = topic;
        if (!first && next == mode) return null;
        boolean welcome = first && next == Mode.IDLE;
        boolean waking = fish && mode == Mode.SLEEP && next == Mode.IDLE;
        first = false;
        mode = next;
        phase = 0;
        if (dragging && free()) return null;
        if (welcome) return once("click_wave", PetState.IDLE);
        if (waking) return once("sleep_wake", PetState.IDLE);
        return advance();
    }

    boolean free() { return mode == Mode.IDLE || mode == Mode.FOCUS; }
    boolean speaking() { return mode == Mode.SPEAK; }
    boolean acceptsGesture() { return free() && !dragging; }
    boolean has(String id) { return available.contains(id); }

    private String pick(String ids) {
        int best = -1, count = 0;
        String choice = "idle_breath";
        for (String id : ids.split(" ")) {
            if (!available.contains(id)) continue;
            int distance = 0;
            for (String past : recent) {
                if (past.equals(id)) break;
                distance++;
            }
            if (distance > best) {
                best = distance;
                count = 0;
            }
            if (distance == best && random.nextInt(++count) == 0) choice = id;
        }
        return choice;
    }

    private Clip clip(String id, PetState state, boolean loop) {
        if (!has(id)) id = has(pose(state)) ? pose(state) : "idle_breath";
        recent.remove(id);
        recent.addFirst(id);
        if (recent.size() > 8) recent.removeLast();
        return new Clip(id, state, loop);
    }
    private Clip once(String id, PetState state) { return clip(id, state, false); }

    String present() {
        return fish ? pick("point_up curious talk_small") : "present_palms";
    }

    Clip peek() { return reaction(fish ? "whisper_peek" : "sneak_peek", PetState.IDLE); }

    Clip resume() {
        phase = 0;
        dragging = false;
        return advance();
    }

    Clip advance() { return advance(-1); }

    // The caller supplies local time only when a clip finishes, never on a timer.
    Clip advance(int hourOfDay) {
        int turn = phase++;
        switch (mode) {
            case CONNECT: return clip(fish ? "idle_look" : "anticipation", PetState.IDLE, true);
            case LISTEN:
                return once(turn % 2 == 0 ? "listen" : pick("nod_agree curious neck_tilt"), PetState.LISTENING);
            case THINK:
                return once(turn == 0 ? "think" : pick("think work_think scratch_head mental_map compare_options"), PetState.THINKING);
            case SCREEN:
                return once(turn == 0 ? (fish ? "curious" : "magnify") : pick("curious puzzled_squint magnify idle_look"), PetState.THINKING);
            case SPEAK:
                if (turn % 2 == 0) return once(turn == 0 && "talk_big".equals(hint) ? "talk_big" : "talk_small", PetState.SPEAKING);
                String gestures = fish ? "point_up curious talk_big" : "present_palms nod_agree air_quote";
                if (turn == 1 && !hint.isEmpty() && !hint.equals(recent.peekFirst())) return once(hint, PetState.SPEAKING);
                return once(pick(gestures), PetState.SPEAKING);
            case MUTED:
                if (turn == 0 && !fish) return once("shush", PetState.IDLE);
                return clip("idle_breath", PetState.IDLE, true);
            case PAUSED: return clip("idle_breath", PetState.IDLE, true);
            case SLEEP:
                if (fish && turn == 0) return once("sleep_start", PetState.SLEEPING);
                return clip(fish ? "sleep_loop" : "sleep", PetState.SLEEPING, true);
            case APPROVAL:
                return once(turn % 2 == 0 ? "work_wait" : (fish ? "idle_look" : "anticipation"), PetState.WAITING_APPROVAL);
            case WORK:
                if (turn % 3 == 0 && !hint.isEmpty()) return once(hint, PetState.WORKING);
                return once(pick(fish ? "work_busy coding_desk write work_sort work_think"
                        : "work_busy open_laptop write checklist_tick work_think sticky_note"), PetState.WORKING);
            case FOCUS: return once("idle_breath", PetState.IDLE);
            default: return idle(turn, hourOfDay);
        }
    }

    private Clip idle(int turn, int hour) {
        if (hour >= 0 && hour < 24 && (hour < 6 || hour >= 22)) {
            if (turn % 6 != 5) return once("idle_breath", PetState.IDLE);
            String id = pick("peaceful_close sleepy sleep");
            return once(id, "sleep".equals(id) ? PetState.SLEEPING : PetState.IDLE);
        }
        // Three breaths between movements, with a longer activity only every third movement.
        if (turn % 4 != 3) return once("idle_breath", PetState.IDLE);
        if (fish) {
            String pool;
            if (turn % 12 != 11) pool = "idle_look fixhair stretch whisper_dust whale_bubbles tail_splash coffee read";
            else if (hour >= 6 && hour < 9) pool = "morning_brush mirror sleep_wake stretch";
            else if ((hour >= 11 && hour < 14) || (hour >= 17 && hour < 19))
                pool = "eat_onigiri eat_ramen eat_hotpot eat_boba eat_tanghulu snack_caught";
            else if (hour >= 19 && hour < 22) pool = "pet_kitten violin_serenade read sleepy";
            else pool = "whisper_doodle play_cube card_trick pet_kitten magic_ribbon";
            return once(pick(pool), PetState.IDLE);
        }
        if (turn % 12 != 11) return once(pick("idle_look fixhair stretch coffee read breath_release "
                + "neck_tilt shoulder_roll wrist_rotate ankle_rotate peaceful_close flower_smell"), PetState.IDLE);
        String activity;
        if (hour >= 6 && hour < 9) activity = "mirror water_plant brush_shoes pack_bag tie_bow stretch";
        else if ((hour >= 11 && hour < 14) || (hour >= 17 && hour < 19))
            activity = "rice_ball eat_noodles blow_soup peel_banana pour_tea bite_cookie";
        else if (hour >= 9 && hour < 17)
            activity = "origami_crane water_plant solve_cube chess_move paper_plane paint_stroke sketch_face yoyo knit";
        else if (hour >= 19 && hour < 22)
            activity = "shell_listen knit read star_wish sleepy warm_hands origami_crane";
        else activity = "origami_crane water_plant pour_tea warm_hands shell_listen leaf_catch star_wish "
                + "paper_plane fan_cool solve_cube knit chess_move sketch_face sleepy";
        return once(pick(activity), PetState.IDLE);
    }

    Clip tap(long now) {
        if (!acceptsGesture()) return null;
        long delta = now - lastTap;
        if (delta < 200) return null;
        phase = 0;
        lastTap = now;
        taps = delta < 950 ? taps + 1 : 1;
        if (fish) {
            String last = recent.peekFirst();
            if (last != null && (last.equals("sleep") || last.equals("sleepy") || last.equals("sleep_start")
                    || last.equals("sleep_loop"))) return once("sleep_wake", PetState.IDLE);
            if (taps >= 3) return once(pick("click_tickle click_shy impact_dizzy startled_hop"), PetState.HAPPY);
            return once(pick("click_wave click_happy tap_glass tail_splash whale_bubbles maid_curtsy"), PetState.HAPPY);
        }
        if (taps >= 3) return once(pick("click_tickle click_shy click_angry laugh_bend"), PetState.HAPPY);
        return once(pick("click_wave click_happy click_shy finger_heart high_five hand_heart salute"), PetState.HAPPY);
    }

    Clip drag() {
        if (dragging) return null;
        dragging = true;
        return free() ? clip("drag_lift", PetState.IDLE, true) : null;
    }
    Clip drop(boolean edge) {
        if (!dragging) return null;
        dragging = false;
        if (!free()) return null;
        phase = 0;
        if (edge) return peek();
        return once(pick(fish ? "float_step tail_splash" : "stumble_recover sidestep float_step tiptoe"), PetState.IDLE);
    }

    Clip reaction(String id, PetState pose) {
        if (!acceptsGesture()) return null;
        phase = 0;
        return once(id, pose);
    }

    Clip surprise() {
        if (!acceptsGesture() || available.isEmpty()) return null;
        phase = 0;
        if (shuffle.isEmpty()) {
            shuffle.addAll(available);
            Collections.sort(shuffle);
            Collections.shuffle(shuffle, random);
            if (shuffle.size() > 1 && shuffle.get(0).equals(recent.peekFirst())) Collections.swap(shuffle, 0, 1);
        }
        return once(shuffle.remove(0), PetState.IDLE);
    }

    // Specific requests precede broad subjects: a paper plane beats origami, a
    // dance style beats music. Never infer task completion or failure from prose.
    private static final String[][] TOPICS = {
        {"birthday_candle", "生日", "birthday"},
        {"red_envelope", "新年", "春节", "红包"},
        {"lantern", "元宵", "灯笼"},
        {"pumpkin", "万圣节", "南瓜灯"},
        {"snow_globe", "圣诞", "水晶球", "雪景球"},
        {"unwrap_gift", "礼物", "惊喜礼盒"},
        {"snowball", "下雪", "雪仗", "捏雪球"},
        {"umbrella_turn", "撑伞转", "转雨伞", "雨伞舞", "伞舞"},
        {"rain_check", "下雨", "雨伞", "雨滴"},
        {"warm_hands", "搓搓手", "暖手", "搓手取暖"},
        {"scarf_wrap", "降温", "好冷", "保暖", "围巾"},
        {"fan_cool", "好热", "高温", "天气热", "扇风"},
        {"flower_smell", "闻花", "闻一朵花", "花香"},
        {"leaf_catch", "落叶", "接住秋天"},
        {"shell_listen", "听海", "贝壳"},
        {"star_wish", "愿望", "许愿"},
        {"calendar_flip", "新的一天", "翻日历", "晨安"},

        // Use concrete gestures for reactions. Teasing and rejection need explicit prompts.
        {"blow_kiss", "飞吻", "送个吻"},
        {"finger_heart", "指尖爱心", "手指比心", "单手比心"},
        {"hand_heart", "比心", "喜欢你"},
        {"high_five", "击掌", "high five"},
        {"promise_pinky", "约定", "拉钩"},
        {"beckon", "招招手", "招手过来", "招一下手"},
        {"salute", "敬礼", "小龙报到"},
        {"thumb_down", "拇指向下", "倒竖拇指", "做个差评手势"},
        {"air_quote", "双引号", "打个引号", "空气引号", "双手引号"},
        {"shush", "小点声", "安静点", "嘘一声"},
        {"point_up", "抬头看", "往上指", "指向上方"},
        {"shake_no", "摇摇头", "摇头拒绝", "换一个吧"},
        {"nod_agree", "点点头", "认真点头", "点头示意"},
        {"skeptical", "你才笨笨", "你是笨笨", "你个笨笨"},
        {"click_shy", "害羞", "脸红啦"},
        {"click_tickle", "挠痒", "怕痒"},
        {"click_angry", "假装生气", "做个生气的表情"},
        {"click_happy", "真开心", "开心一下", "好开心", "笑一个"},
        {"surprise", "惊讶", "不可思议", "没想到吧"},
        {"proud", "好得意", "小龙真聪明", "你真聪明"},
        {"sigh", "叹气", "叹口气"},
        {"shrug", "耸肩", "耸耸肩"},
        {"relieved", "松口气", "松了一口气", "有惊无险"},
        {"hopeful", "好期待", "期待搓手"},
        {"frustrated", "差一点点", "好懊恼"},
        {"determined", "下定决心", "再试一次", "重新挑战"},
        {"lonely", "有点孤单", "好孤独", "安静抱膝"},
        {"comfort_self", "抱抱自己", "抱紧自己"},
        {"apologize", "抱歉", "对不起"},
        {"forgive", "没关系", "原谅你"},
        {"puzzled_squint", "看不清", "眯眼辨认"},
        {"tear_wipe", "擦眼泪", "擦去眼泪", "哭鼻子"},
        {"laugh_bend", "哈哈哈", "太好笑", "笑弯了腰"},
        {"startled_guard", "吓一跳", "吓我一跳", "吓了一跳"},
        {"peaceful_close", "闭眼休息", "闭上眼睛", "安心啦"},
        {"sleep", "睡着了", "打呼噜", "小呼噜"},
        {"sleepy", "晚安", "睡觉", "犯困", "打哈欠", "打个哈欠", "好困", "困了"},
        {"stretch", "伸个懒腰", "伸懒腰", "伸伸懒腰", "坐久了"},
        {"mirror", "照镜子"},
        {"fixhair", "整理头发", "梳头发"},
        {"scratch_head", "挠挠头", "挠头"},
        {"helping_hand", "难过", "伤心", "安慰", "别担心", "搭把手"},

        // Moving, exercising and dancing.
        {"walk", "散步", "走几步", "走路"},
        {"run", "跑步", "小跑过来", "慢跑"},
        {"float_step", "飘起来", "漂浮踏步"},
        {"sidestep", "往旁边挪", "让个位置", "横向挪步"},
        {"backstep", "往后退", "退一步", "后退两步"},
        {"tiptoe", "踮脚走", "踮脚潜行", "蹑手蹑脚"},
        {"march", "原地踏步", "齐步走"},
        {"skip_rope_step", "交叉跳", "跳绳", "交叉小跳"},
        {"hop_one_leg", "单脚跳", "单脚连跳"},
        {"bunny_hop", "兔子跳", "小兔跳"},
        {"turn_full", "转一圈", "转个圈", "转身一周"},
        {"pirouette", "踮脚旋转", "踮足旋转", "芭蕾转圈"},
        {"moonwalk", "太空步", "月球漫步", "月球滑步"},
        {"sneak_peek", "躲猫猫", "捉迷藏", "探头看看"},
        {"stumble_recover", "差点摔倒", "踉跄站稳", "站稳啦"},
        {"heel_click", "空中碰脚", "脚跟相碰"},
        {"knee_slide_mime", "滑跪"},
        {"sit_down", "盘腿坐", "坐下来", "坐下吧"},
        {"stand_up", "站起来", "起立", "从坐到站"},
        {"shoulder_roll", "活动肩膀", "转转肩", "肩膀环绕"},
        {"neck_tilt", "活动脖子", "歪歪头", "颈部侧伸"},
        {"wrist_rotate", "活动手腕", "转动手腕", "转转手腕"},
        {"ankle_rotate", "活动脚踝", "转转脚踝"},
        {"side_bend", "侧弯腰", "腰部侧伸"},
        {"forward_fold", "摸脚尖", "俯身触脚", "体前屈"},
        {"squat", "深蹲", "蹲下"},
        {"lunge", "弓步", "弓箭步"},
        {"boxing_jab", "打拳", "直拳", "小龙拳"},
        {"karate_chop", "空手道", "手刀"},
        {"tai_chi", "太极", "缓慢推掌"},
        {"balance_scale", "单腿前倾", "燕式平衡"},
        {"yoga_tree", "瑜伽", "树式平衡"},
        {"rowing", "划船", "划桨"},
        {"breath_release", "深呼吸", "吸气呼气"},
        {"jumping_jack", "开合跳", "运动一下", "健身", "做运动"},
        {"waltz_box", "华尔兹", "圆舞曲"},
        {"swing_step", "摇摆舞", "摇一摇"},
        {"robot_dance", "机械舞", "机器人跳舞"},
        {"wave_arms", "手臂波浪", "波浪手"},
        {"tap_dance", "踢踏舞", "踢踏脚尖"},
        {"ballet_plie", "芭蕾"},
        {"ribbon_twirl", "舞带", "彩带舞"},
        {"conductor", "指挥乐队", "指挥小乐队"},
        {"beatbox_pose", "口技", "打节拍", "beatbox"},
        {"jazz_hands", "爵士", "亮相啦"},
        {"dance_freeze", "舞蹈定格", "定格舞", "定住别动"},
        {"fan_dance", "扇子舞", "折扇舞", "跳舞", "跳支舞", "跳个舞", "舞蹈", "dance"},

        // Food, chores and hobbies.
        {"pour_tea", "喝茶", "喝杯茶", "喝一杯茶", "倒一杯茶", "泡茶", "倒茶"},
        {"coffee", "咖啡", "喝水", "喝口水", "喝一口水", "口渴", "coffee"},
        {"ice_cream", "冰淇淋", "雪糕"},
        {"eat_noodles", "拉面", "面条", "吃面"},
        {"bite_cookie", "饼干"},
        {"peel_banana", "香蕉"},
        {"rice_ball", "饭团"},
        {"blow_soup", "热汤", "喝汤"},
        {"knead_dough", "面团", "揉面"},
        {"hot_food", "烫嘴", "被烫到", "小心烫"},
        {"full_belly", "吃饱", "吃撑了"},
        {"season_food", "做饭", "做菜", "食谱", "调味料"},
        {"share_snack", "美食", "吃饭", "零食", "饿了"},
        {"wipe_glass", "擦玻璃", "擦镜子", "擦小镜面"},
        {"sew_button", "缝纽扣", "缝扣子"},
        {"prune_leaf", "修剪盆栽", "剪叶子", "修剪枝叶"},
        {"water_plant", "浇花", "浇水", "浇小盆栽"},
        {"brush_shoes", "擦鞋", "刷鞋"},
        {"lint_roll", "粘毛", "粘掉毛絮", "去毛球"},
        {"sort_laundry", "分好衣物", "整理衣服", "洗衣服"},
        {"hang_towel", "晾毛巾", "晒毛巾", "展开小毛巾"},
        {"pack_bag", "收拾书包", "收拾行李", "整理背包"},
        {"zip_pouch", "拉上拉链", "拉上袋口"},
        {"tie_bow", "蝴蝶结"},
        {"polish_spoon", "擦勺子", "擦亮小勺"},
        {"shake_rug", "抖地毯", "抖垫子", "抖小垫子"},
        {"check_pocket", "掏口袋", "检查口袋", "摸摸口袋"},
        {"sweep", "打扫", "扫地"},
        {"solve_cube", "魔方"},
        {"chess_move", "下棋", "国际象棋"},
        {"shuffle_cards", "洗牌", "扑克牌"},
        {"paper_plane", "纸飞机"},
        {"origami_crane", "折纸", "纸鹤"},
        {"sketch_face", "素描", "画头像"},
        {"camera_snap", "照相", "拍照", "拍张照", "拍一张照片", "摄影"},
        {"magnify", "放大镜"},
        {"knit", "织毛衣", "织围巾", "编织"},
        {"ball_juggle", "抛球", "接球", "抛接一球"},
        {"yoyo", "溜溜球", "悠悠球"},
        {"drum_taps", "打鼓", "鼓点", "手鼓"},
        {"harmonica", "口琴"},
        {"flute", "笛子", "短笛"},
        {"pretend_guitar", "音乐", "吉他", "music"},

        // Work props are illustrative and cannot acknowledge a pending approval.
        {"plug_cable", "接线缆", "接好线缆", "插好线", "数据线"},
        {"turn_screw", "螺丝"},
        {"caliper", "卡尺"},
        {"measure_ruler", "尺子", "量长度"},
        {"stamp_approve", "盖个纪念章", "表演盖章", "盖章动作"},
        {"erase_mistake", "橡皮擦", "擦掉重来", "擦掉错误"},
        {"sticky_note", "便利贴", "便签"},
        {"paper_clip", "回形针", "曲别针", "夹住文件"},
        {"fold_blueprint", "图纸", "蓝图"},
        {"backup_drive", "备份文件", "备份数据", "保存成果"},
        {"share_notebook", "分享笔记", "一起看笔记"},
        {"mental_map", "拆解问题", "分步思考", "思维导图"},
        {"paint_stroke", "画图", "绘画", "设计", "水彩", "design", "painting"},
        {"binoculars", "望远镜", "检索", "搜索", "查找", "research", "search"},
        {"inspect_chip", "芯片", "调试", "排查", "debug", "bug"},
        {"open_laptop", "打开电脑", "代码", "编程", "coding", "code"},
        {"budget_coin", "预算", "记账", "攒钱", "budget"},
        {"abacus", "算盘", "数学", "算一下", "表格", "spreadsheet", "math"},
        {"write", "写字", "写作", "文档", "总结", "writing", "summary"},
        {"read", "阅读", "读书", "看书", "读一下", "read"},
        {"checklist_tick", "计划", "清单", "测试", "testing", "planning"},
        {"compare_options", "对比", "比较", "分析", "analysis"},
        {"count_three", "数到三", "三个", "三点", "三步"},
        {"talk_small", "轻声回答", "悄悄说"},
        {"talk_big", "太好了", "太棒", "太厉害", "热情讲解"},
        {"bow_thanks", "谢谢", "感谢", "辛苦了", "thanks"},
        {"click_wave", "你好", "早安", "挥手", "hello"}
    };

    // The fish pack shares common reactions with the dragon but has distinct props.
    // Balance clips illustrate explicit requests only. They never imply an account state.
    private static final String[][] FISH_TOPICS = {
        {"fest_lantern_wish", "元宵", "提灯", "灯笼"},
        {"fest_red_packet", "新年", "春节", "红包"},
        {"fest_mooncake", "中秋", "月饼"},
        {"fest_pumpkin_treat", "万圣", "南瓜"},
        {"fest_snow_globe", "圣诞", "雪景球", "水晶球", "雪球", "下雪"},
        {"tail_splash", "鲸尾", "拍尾巴", "摇尾巴", "甩尾巴", "撒娇"},
        {"whale_bubbles", "泡泡", "吹气泡", "吐气泡"},
        {"tap_glass", "敲屏幕", "敲敲屏幕", "敲玻璃", "敲敲玻璃"},
        {"maid_curtsy", "提裙", "行个礼", "鞠躬", "谢谢", "感谢", "辛苦了"},
        {"whisper_peek", "贴屏", "躲猫猫", "探头看看"},
        {"whisper_doodle", "涂鸦", "画画", "画图"},
        {"whisper_dust", "围裙", "掸灰"},
        {"impact_dizzy", "晕头转向", "眩晕", "转晕"},
        {"startled_hop", "吓一跳", "吓了我一跳", "吓了一跳", "炸毛"},
        {"sleep_start", "入睡", "晚安", "睡觉"},
        {"sleep_loop", "熟睡", "睡得香", "酣睡"},
        {"sleep_wake", "醒来", "睡醒", "起床", "早安"},
        {"morning_brush", "刷牙"},
        {"magic_ribbon", "丝带", "彩带", "变朵花"},
        {"card_trick", "纸牌", "扑克牌", "洗牌", "魔术"},
        {"play_cube", "魔方"},
        {"pet_kitten", "撸猫", "小猫", "橘猫", "猫咪"},
        {"gaming_tilt", "玩游戏", "打游戏", "游戏机"},
        {"violin_serenade", "小提琴", "演奏", "音乐", "music"},
        {"elegant_waltz", "华尔兹", "圆舞", "跳舞", "跳支舞", "跳个舞", "dance"},
        {"eat_boba", "珍珠奶茶", "奶茶"},
        {"eat_ramen", "拉面", "吃面", "面条"},
        {"eat_tanghulu", "糖葫芦"},
        {"eat_hotpot", "火锅", "暖锅", "涮锅"},
        {"eat_onigiri", "饭团", "吃饭", "饿了"},
        {"snack_caught", "偷吃", "饼干", "零食"},
        {"coding_desk", "代码", "写程序", "编程", "调试", "debug", "coding", "code"},
        {"work_sort", "整理文件", "归档", "排序"},
        {"work_think", "分析", "思考一下", "算一下", "数学"},
        {"bal_overflow", "珍珠满罐"},
        {"bal_plenty", "贝壳叮当"},
        {"bal_steady", "收支如常"},
        {"bal_tight", "精打细算"},
        {"bal_low", "珍珠见底"},
        {"bal_empty", "空罐叹气"},
        {"summon", "登场", "召唤大肥鱼"},
        {"curious", "好奇", "凑近看看"},
        {"think", "托腮思考"},
        {"run", "小跑"},
        {"proud", "得意", "大肥鱼真聪明"}
    };

    String topicForPack(String raw) {
        String id = fish ? match(raw, FISH_TOPICS) : "";
        if (id.isEmpty()) id = topic(raw);
        return has(id) ? id : "";
    }

    static String topic(String raw) { return match(raw, TOPICS); }

    private static String match(String raw, String[][] rules) {
        if (raw == null || raw.isEmpty()) return "";
        String text = raw.substring(0, Math.min(raw.length(), 256)).toLowerCase(Locale.ROOT);
        for (String[] rule : rules) {
            for (int i = 1; i < rule.length; i++) {
                String word = rule[i];
                for (int pos = text.indexOf(word); pos >= 0; pos = text.indexOf(word, pos + 1)) {
                    int end = pos + word.length();
                    if ("你好".equals(word) && text.startsWith("像", end)) continue;
                    if (word.charAt(0) < 128 && ((pos > 0 && asciiLetter(text.charAt(pos - 1)))
                            || (end < text.length() && asciiLetter(text.charAt(end))))) continue;
                    if (!negated(text, pos)) return rule[0];
                }
            }
        }
        return "";
    }

    private static final String[] NEGATIONS = {
        "不要", "不用", "没有", "还没", "不想", "不需要", "不能", "不喜欢", "不许", "别",
        "不吹", "不跳", "取消", "禁止", "stop ", "don't ", "do not "
    };

    private static boolean negated(String text, int pos) {
        if (pos == 0) return false;
        if ("不没".indexOf(text.charAt(pos-1)) >= 0) return true;
        // Allow a short verb between a negation and the object, e.g. 不要吹口琴.
        String prefix = text.substring(Math.max(0, pos-10), pos);
        for (String marker : NEGATIONS) {
            int index = prefix.lastIndexOf(marker);
            if (index < 0) continue;
            if ("别".equals(marker) && index > 0 && prefix.charAt(index-1) == '特') continue;
            int start = index + marker.length();
            if (prefix.length() - start > 3) continue;
            while (start < prefix.length() && Character.isLetter(prefix.charAt(start))) start++;
            if (start == prefix.length()) return true;
        }
        return false;
    }
    private static boolean asciiLetter(char value) { return value >= 'a' && value <= 'z'; }
}
