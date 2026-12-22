package com.keepwork.mobile;

import java.nio.file.Files;
import java.nio.file.Paths;
import java.util.Arrays;
import java.util.HashMap;
import java.util.HashSet;
import java.util.Map;
import java.util.Random;
import java.util.Set;
import static com.keepwork.mobile.DragonMotion.Mode;
import static com.keepwork.mobile.DragonMotion.Clip;

public final class DragonMotionTest {
    private static void check(boolean ok, String detail) {
        if (!ok) throw new AssertionError(detail);
    }
    private static void expect(String id, Clip clip) {
        check(clip != null && id.equals(clip.id), "expected " + id);
    }

    private static void checkIdle(Set<String> ids) {
        for (int hour = 0; hour < 24; hour++) {
            DragonMotion motion = new DragonMotion(ids, new Random(24 + hour));
            expect("click_wave", motion.update(Mode.IDLE, ""));
            boolean night = hour < 6 || hour >= 22;
            String activities;
            if (night) activities = "peaceful_close sleepy sleep";
            else if (hour < 9) activities = "mirror water_plant brush_shoes pack_bag tie_bow stretch";
            else if ((hour >= 11 && hour < 14) || (hour >= 17 && hour < 19))
                activities = "rice_ball eat_noodles blow_soup peel_banana pour_tea bite_cookie";
            else if (hour < 17)
                activities = "origami_crane water_plant solve_cube chess_move paper_plane paint_stroke sketch_face yoyo knit";
            else activities = "shell_listen knit read star_wish sleepy warm_hands origami_crane";
            Set<String> expected = new HashSet<>(Arrays.asList(activities.split(" ")));
            Set<String> seen = new HashSet<>();
            String previous = "";
            for (int turn = 1; turn <= 600; turn++) {
                Clip c = motion.advance(hour);
                check(!c.loop && ids.contains(c.id), "stuck in idle " + c.id);
                if (turn % (night ? 6 : 4) != 0) {
                    expect("idle_breath", c);
                } else {
                    check(!c.id.equals(previous), "repeated movement " + c.id);
                    previous = c.id;
                    if (night || turn % 12 == 0) {
                        check(expected.contains(c.id), "wrong activity at " + hour + ": " + c.id);
                        seen.add(c.id);
                    }
                }
            }
            check(seen.equals(expected), "missing time-based activity at " + hour);
            motion.update(Mode.FOCUS, "");
            for (int turn = 0; turn < 24; turn++) expect("idle_breath", motion.advance(hour));
        }
        DragonMotion m = new DragonMotion(ids, new Random(97));
        m.update(Mode.IDLE, "");
        for (int i = 0; i < 3; i++) expect("idle_breath", m.advance(12));
        check(m.tap(5000) != null, "tap before lunch");
        for (int i = 0; i < 3; i++) expect("idle_breath", m.advance(12));
        m.update(Mode.APPROVAL, "");
        for (int i = 0; i < 24; i++) {
            check(m.advance(i).pose == PetState.WAITING_APPROVAL, "time overrode approval");
        }
    }

    private static void checkTopics(Map<String, String> labels) {
        // Exercise the actual conversation, interaction and lifecycle paths. No surprise(),
        // explicit gallery requests, or direct lookup by asset ID to fill coverage gaps.
        DragonMotion m = new DragonMotion(labels.keySet(), new Random(52));
        Set<String> reached = new HashSet<>();
        for (Mode mode : Mode.values()) {
            reached.add(m.update(mode, "").id);
            for (int i = 0; i < 100; i++) reached.add(m.advance(15).id);
        }
        m.update(Mode.IDLE, "");
        reached.add(m.drag().id);
        reached.add(m.drop(true).id);
        // The two result cues can only come from a verified task transition in DragonPlayback.
        reached.add(m.reaction("work_done", PetState.HAPPY).id);
        reached.add(m.reaction("work_error", PetState.ERROR).id);

        // Some labels are UI shorthand ("完成", "生气") and must not be general keywords.
        Map<String, String> phrases = new HashMap<>();
        for (String pair : new String[]{
                "click_happy 好开心呀", "click_angry 假装生气吧", "run 一起去跑步吧", "proud 你真聪明",
                "sleep 小龙打呼噜了", "bow_thanks 辛苦了", "shush 请小点声", "thumb_down 做个拇指向下的手势",
                "backstep 往后退一点", "sneak_peek 一起躲猫猫", "umbrella_turn 表演雨伞舞",
                "eat_noodles 午饭想吃拉面", "hot_food 小心烫嘴", "sweep 来扫地吧",
                "brush_shoes 该刷鞋了", "pack_bag 帮我收拾行李", "chess_move 一起下棋吗",
                "knit 我们来织毛衣吧", "stamp_approve 盖个纪念章", "checklist_tick 列张清单",
                "skeptical 你才笨笨", "frustrated 只差一点点", "apologize 对不起呀", "forgive 没关系啦",
                "startled_guard 吓我一跳", "peaceful_close 闭上眼睛", "snowball 我想打雪仗",
                "rain_check 今天要下雨", "calendar_flip 翻日历看看", "budget_coin 来记账吧", "helping_hand 搭把手吧",
                "coffee 喝口水吧"}) {
            String[] fields = pair.split(" ", 2);
            phrases.put(fields[0], fields[1]);
        }
        int matched = 0;
        for (String id : labels.keySet()) {
            String request = phrases.getOrDefault(id, labels.get(id));
            String topic = DragonMotion.topic(request);
            if (topic.isEmpty() && !phrases.containsKey(id)) continue;
            check(id.equals(topic), request + " matched " + topic + " instead of " + id);
            reached.add(m.reaction(topic, PetState.IDLE).id);
            matched++;
        }
        Set<String> missing = new HashSet<>(labels.keySet());
        missing.removeAll(reached);
        check(missing.isEmpty(), "only reachable by gallery or random selection: " + missing);
        for (String phrase : Arrays.asList("任务已完成", "出错", "盖章通过", "暂时不同意审批", "生气",
                "请不要跳个机械舞", "不用吹口琴", "没有下雨", "不想吃饭", "别跳舞", "不要再写文档",
                "别提生日", "不用再跳舞", "不许跳舞", "do not dance", "predebugged", "the source encoder",
                "我不吹口琴了", "你好像卡住了", "我不跳机械舞"))
            check(DragonMotion.topic(phrase).isEmpty(), "false reaction: " + phrase);
        check("read".equals(DragonMotion.topic("already read")), "English boundary after embedded match");
        check("paper_plane".equals(DragonMotion.topic("折纸飞机")), "specific before broad");
        check("robot_dance".equals(DragonMotion.topic("不要跳舞，还是跳个机械舞吧")), "new clause");
        check("pour_tea".equals(DragonMotion.topic("请喝一杯茶吧")), "offer tea");
        check("sleepy".equals(DragonMotion.topic("打个哈欠吧")), "yawn");
        System.out.println("PASS " + reached.size() + " actions via conversation, state and gestures, "
                + matched + " distinct topics, all 24 local hours");
    }

    private static void checkFish(String assets) throws Exception {
        MotionPack fish = MotionPack.forRole("deepseek");
        check(fish == MotionPack.FISH && !fish.hasSound, "fish pack must be silent");
        check(MotionPack.forRole("gpt") == MotionPack.DRAGON && MotionPack.DRAGON.hasSound, "dragon audio");
        check(MotionPack.forRole("other") == null && MotionPack.forRole(null) == null, "legacy pack routing");
        Set<String> ids = new HashSet<>();
        Set<String> names = new HashSet<>();
        for (String row : Files.readAllLines(Paths.get(assets, fish.catalog()))) {
            String[] fields = row.split("\t");
            check(fields.length == 3 && names.add(fields[1]) && ids.add(fields[0]), "duplicate fish entry " + row);
            check(Files.isRegularFile(Paths.get(assets, fish.folder, fields[0] + ".webp")), row);
        }
        check(ids.size() == 75, "incomplete fish pack");
        for (PetState state : PetState.values()) check(ids.contains(DragonMotion.pose(state)), "missing pose " + state);
        DragonMotion m = new DragonMotion(fish, ids, new Random(19));
        expect("click_wave", m.update(Mode.IDLE, ""));
        expect("drag_lift", m.drag());
        expect("whisper_peek", m.drop(true));
        check(m.tap(2000) != null && m.tap(2100) == null && m.tap(2400) != null, "fish tap threshold");
        check(Arrays.asList("click_tickle", "click_shy", "impact_dizzy", "startled_hop").contains(m.tap(2700).id),
                "fish multi-tap");
        expect("listen", m.update(Mode.LISTEN, ""));
        check(m.tap(6000) == null && m.drag() == null && m.drop(false) == null, "fish listening priority");
        expect("curious", m.update(Mode.SCREEN, ""));
        expect("talk_small", m.update(Mode.SPEAK, m.topicForPack("敲敲玻璃")));
        expect("tap_glass", m.advance());
        expect("listen", m.update(Mode.LISTEN, ""));
        expect("coding_desk", m.update(Mode.WORK, m.topicForPack("请帮我调试代码")));
        expect("work_wait", m.update(Mode.APPROVAL, ""));
        expect("sleep_start", m.update(Mode.SLEEP, ""));
        expect("sleep_loop", m.advance());
        expect("sleep_wake", m.update(Mode.IDLE, ""));
        for (String pair : new String[]{
                "tail_splash 摇摇尾巴", "whale_bubbles 吹泡泡", "tap_glass 敲屏幕", "maid_curtsy 提裙礼",
                "sleep_wake 睡醒", "coding_desk 编程", "fest_mooncake 中秋", "fest_snow_globe 圣诞",
                "fest_pumpkin_treat 万圣节", "fest_red_packet 红包", "fest_lantern_wish 元宵",
                "eat_hotpot 火锅", "eat_onigiri 饭团", "eat_tanghulu 糖葫芦", "eat_boba 珍珠奶茶",
                "eat_ramen 拉面", "snack_caught 饼干", "pet_kitten 撸猫", "card_trick 纸牌魔术",
                "elegant_waltz 跳支舞", "violin_serenade 小提琴", "magic_ribbon 丝带魔术"}) {
            String[] fields = pair.split(" ", 2);
            String id = m.topicForPack(fields[1]);
            check(id.equals(fields[0]), "fish topic " + pair + " got " + id);
            expect(id, m.reaction(id, PetState.IDLE));
        }
        for (String negative : Arrays.asList("别跳舞", "不要吃拉面", "不想吹泡泡", "不用写代码", "任务完成", "出错"))
            check(m.topicForPack(negative).isEmpty(), "false fish reaction " + negative);
        expect("listen", m.reaction("unknown", PetState.LISTENING));
        Set<String> shuffled = new HashSet<>();
        for (int i = 0; i < ids.size(); i++) check(shuffled.add(m.surprise().id), "fish shuffle repeat");
        check(shuffled.equals(ids), "fish shuffle missing clips");
        Set<String> auto = new HashSet<>();
        for (Mode mode : Mode.values()) {
            m.update(mode, "");
            for (int hour = 0; hour < 24; hour++) {
                for (int i = 0; i < 72; i++) {
                    Clip c = m.advance(hour);
                    check(ids.contains(c.id), "wrong fish clip " + c.id);
                    if (mode == Mode.FOCUS) expect("idle_breath", c);
                    if (mode == Mode.IDLE && (hour < 6 || hour >= 22))
                        check(Arrays.asList("idle_breath", "sleepy", "sleep").contains(c.id), "fish night");
                    auto.add(c.id);
                }
            }
        }
        check(auto.size() >= 30, "fish idle variety");
        System.out.println("PASS fish: " + ids.size() + " distinct clips, " + auto.size()
                + " automatic cycle clips and 24-hour priority/gesture/interrupt checks");
    }

    public static void main(String[] args) throws Exception {
        checkFish(args[0]);
        Set<String> ids = new HashSet<>();
        Map<String, String> labels = new HashMap<>();
        Set<String> categories = new HashSet<>();
        for (String line : Files.readAllLines(Paths.get(args[0], "dragon-catalog.tsv"))) {
            String[] fields = line.split("\t");
            check(fields.length == 3 && !fields[1].isEmpty(), line);
            check(ids.add(fields[0]) && Files.isRegularFile(Paths.get(args[0], "dragon", fields[0]+".webp")), line);
            labels.put(fields[0], fields[1]);
            categories.add(fields[2]);
        }
        check(ids.size() == 189 && categories.size() == 14, "pack coverage");
        checkIdle(ids);
        checkTopics(labels);
        DragonMotion m = new DragonMotion(ids, new Random(24));
        expect("click_wave", m.update(Mode.IDLE, ""));
        check(m.update(Mode.IDLE, "") == null, "no duplicate greeting");
        expect("listen", m.update(Mode.LISTEN, ""));
        for (int i=0; i<100; i++) check(m.update(Mode.LISTEN,"") == null, "subtitle restart");
        check(m.tap(1000) == null && m.drag() == null && m.drop(false) == null, "gesture stole listen");
        expect("think", m.update(Mode.THINK, ""));
        expect("magnify", m.update(Mode.SCREEN, ""));
        expect("talk_small", m.update(Mode.SPEAK, ""));
        check(m.update(Mode.SPEAK, "count_three") == null, "new text restarted the answer");
        expect("count_three", m.advance());
        expect("listen", m.update(Mode.LISTEN, ""));
        expect("listen", m.resume());
        expect("talk_big", m.update(Mode.SPEAK, "talk_big"));
        check(!m.advance().id.equals("talk_big"), "duplicate emphasis");
        expect("shush", m.update(Mode.MUTED, ""));
        expect("idle_breath", m.advance());
        check(m.surprise() == null, "muted must remain quiet");
        expect("work_wait", m.update(Mode.APPROVAL, ""));
        check(m.reaction("work_done", PetState.HAPPY) == null, "approval is not completion");
        expect("open_laptop", m.update(Mode.WORK, DragonMotion.topic("coding")));
        check(m.update(Mode.WORK,"write") == null, "restarted on progress");
        m.advance(); m.advance();
        expect("write", m.advance());
        expect("idle_breath",m.update(Mode.IDLE,""));
        expect("drag_lift", m.drag());
        check(m.drag() == null, "drag delta restart");
        expect("sneak_peek", m.drop(true));
        check(m.drop(true) == null, "drop without drag");
        expect("drag_lift", m.drag());
        expect("talk_small", m.update(Mode.SPEAK, ""));
        check(m.drop(false) == null, "stale drop replaced speech");
        m.update(Mode.IDLE,"");
        check(m.tap(2000) != null && m.tap(2100) == null && m.tap(2400) != null, "tap threshold");
        check(Arrays.asList("click_tickle","click_shy","click_angry","laugh_bend").contains(m.tap(2800).id),
                "multi-tap did not get a special reaction");
        m.update(Mode.FOCUS,"");
        for (int i=0; i<40; i++) expect("idle_breath",m.advance());
        m.reset();
        expect("click_wave",m.update(Mode.IDLE,""));
        Set<String> seen = new HashSet<>();
        for (int n=0; n<ids.size(); n++) check(seen.add(m.surprise().id), "early repeat");
        check(seen.equals(ids), "catalog unreachable");
        Set<String> auto = new HashSet<>();
        for (Mode mode : Mode.values()) {
            m.update(mode,"");
            for (int i=0; i<500; i++) {
                Clip clip = m.advance();
                check(ids.contains(clip.id), "missing " + clip.id);
                auto.add(clip.id);
            }
        }
        check(auto.size() >= 40, "limited variety");
        for (String s : Arrays.asList("listening","interrupted","buffering"))
            check(DragonMotion.conversation(true,s,false,false,false) == Mode.LISTEN, s);
        check(DragonMotion.conversation(true,"speaking",false,true,true) == Mode.SPEAK, "mic mute is input only");
        check(DragonMotion.conversation(true,"speaking",true,false,true) == Mode.PAUSED, "pause wins");
        check(DragonMotion.conversation(true,"thinking",false,true,true) == Mode.MUTED, "muted");
        check(DragonMotion.conversation(true,"thinking",false,false,true) == Mode.SCREEN, "screen pending");
        check(DragonMotion.conversation(false,"idle",false,false,false) == null, "no active conversation");
        check("".equals(DragonMotion.topic("我没完成，怎么能说完成了")), "fake success");
        check("bow_thanks".equals(DragonMotion.topic("谢谢你！")), "thanks");
        check("inspect_chip".equals(DragonMotion.topic("DEBUG this code")), "debug priority");
        check("birthday_candle".equals(DragonMotion.topic("生日快乐！")), "birthday");
        check("rain_check".equals(DragonMotion.topic("今天会下雨吗")), "rain");
        check("robot_dance".equals(DragonMotion.topic("跳个机械舞")), "dance");
        check("".equals(DragonMotion.topic("already decoded")), "English word boundaries");
        check("count_three".equals(DragonMotion.topic("请看这三个选项")), "numbered explanation");
        System.out.println("PASS dragon: " + seen.size() + " distinct clips, " + categories.size()
                + " groups, " + auto.size() + " automatic cycle clips and priority/gesture/interrupt checks");
    }
}
