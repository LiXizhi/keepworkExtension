package com.keepwork.mobile;

import com.keepwork.mobile.ConversationTimeline.Line;
import com.keepwork.mobile.ConversationTimeline.DesktopPosition;
import java.util.ArrayList;
import java.util.List;

/** JVM-only companion conversation checks. Run scripts/check-companion-timeline.sh. */
public final class ConversationTimelineTest {
    private ConversationTimelineTest() {}

    private static void check(boolean condition, String message) {
        if (!condition) throw new AssertionError(message);
    }

    private static Line user(String key, String text) { return new Line(key, true, text, true); }
    private static Line answer(String key, String text) { return new Line(key, false, text, true); }

    private static void transcriptUpdatesStayInPlace() {
        ConversationTimeline timeline = new ConversationTimeline();
        check(!timeline.put("empty", true, " \n ", true), "blank line");
        check(!timeline.put("nil", true, null, true), "absent line");
        check(timeline.put("u", true, "帮我", false), "first partial");
        check(!timeline.put("u", true, "帮我", false), "unchanged partial");
        check(timeline.put("u", true, "帮我看看", false), "revised transcript");
        check(timeline.put("a", false, "可以", false), "assistant stream");
        check(timeline.put("u", true, "帮我看看", true), "final without a textual delta");
        check(timeline.put("a", false, "可以，看这里 👋", true), "full snapshot");
        check(!timeline.put("u", true, "帮我看看", true), "historical echo");
        check(!timeline.put("a", false, "迟到的旧内容", false), "late partial after final");
        List<Line> lines = timeline.lines();
        check(lines.size() == 2 && lines.get(0).user && lines.get(0).complete, "one line per ID in order");
        check(lines.get(1).text.equals("可以，看这里 👋") && lines.get(1).complete, "Unicode reply");
        lines.clear();
        check(timeline.lines().size() == 2, "snapshot must not change storage");
    }

    private static void unsafeAndUnfinishedTurnsStayLocal() {
        for (String text : new String[]{
                " ", "Bearer fake", "Api_Key=fake", "token: test", "密钥：测试", "password=fake",
                "sk-EXAMPLE-ONLY", "-----BEGIN PRIVATE KEY-----", "data:image/png;base64,AAAA",
                "/Users/example/file.txt", "文件 /home/example/item", "C:\\Users\\example",
                "https://example.org/p?q=1", "hi\n  tool: test", "system: test", "DEVELOPER: test",
                "eyJfake.eyJdemo.signature"
        }) {
            check(!ConversationTimeline.safe(text), "sensitive line passed filter");
            List<Line> mixed = List.of(
                    user("u1", "这次是哪个主题"), answer("a1", text),
                    user("u2", text), answer("a2", "不能拼到上一轮"));
            check(ConversationTimeline.recent(mixed).isEmpty(), "cross-turn pairing after redaction");
        }
        List<Line> input = List.of(
                answer("orphan", "没有问题的答案"), user("u0", "旧问题"), answer("a0", "正确的回复"),
                user("u1", "被打断的问题"), new Line("a1", false, "未完成", false),
                new Line("u2", true, "识别中", false), answer("a2", "应排除"),
                user("u3", "新问题一"), user("u4", "新问题二"), answer("a4", "第二个问题的答复"),
                user("u5", "还在等待"));
        List<Line> shown = ConversationTimeline.recent(input);
        check(shown.size() == 4 && shown.get(0).key.equals("u0") && shown.get(1).key.equals("a0")
                && shown.get(2).key.equals("u4") && shown.get(3).key.equals("a4"), "only adjacent complete pairs");
    }

    private static void recentPairsRespectLimits() {
        List<Line> input = new ArrayList<>();
        for (int i = 0; i < 8; ++i) {
            input.add(user("u" + i, "问题" + i));
            input.add(answer("a" + i, "答复" + i));
        }
        input.add(user("echoU", "问题7"));
        input.add(answer("echoA", "答复7"));
        List<Line> shown = ConversationTimeline.recent(input);
        check(shown.size() == 12 && shown.get(0).key.equals("u2") && shown.get(11).key.equals("echoA"),
                "latest six unique pairs in chronological order");
        String longQuestion = "界".repeat(5998);
        List<Line> full = ConversationTimeline.recent(List.of(
                user("u", "旧"), answer("a", "答"), user("q", longQuestion), answer("r", "回答")));
        check(full.size() == 2 && full.get(0).key.equals("q"), "exactly 6000 characters");
        List<Line> oversized = ConversationTimeline.recent(List.of(
                user("u", "中文"), answer("a", "🚀"), user("q", longQuestion), answer("r", "超出啦")));
        check(oversized.size() == 2 && oversized.get(1).text.equals("🚀"), "skip entire oversized pair");
        ConversationTimeline timeline = new ConversationTimeline();
        for (int i = 0; i < 103; ++i) timeline.put("id" + i, true, "测试", true);
        check(timeline.lines().size() == 100 && timeline.lines().get(0).key.equals("id3"), "evict oldest first");
    }

    private static void desktopUsesOnlyTheLastReplyPerTurn() {
        for (boolean legacy : new boolean[] {true, false}) {
            ConversationTimeline.DesktopTurns turns = new ConversationTimeline.DesktopTurns();
            turns.add("orphan", "assistant", "agentMessage", "缺少问题", true, false);
            turns.add("q1", "user", "userMessage", "第一个问题", true, false);
            turns.add("step", "assistant", "agentMessage", "过程说明", legacy, false);
            turns.add("tool", "tool", "commandExecution", "工具输出", true, false);
            turns.add("draft", "assistant", "agentMessage", "草案", legacy, false);
            turns.add("a1", "assistant", "agentMessage", "最终答复", true, false);
            turns.add("q2", "user", "userMessage", "第二个问题", true, false);
            turns.add("a2", "assistant", "agentMessage", "第二个答复", true, false);
            List<Line> lines = turns.recent();
            check(lines.size() == 4 && lines.get(0).key.equals("q1") && lines.get(1).key.equals("a1")
                    && lines.get(2).key.equals("q2") && lines.get(3).key.equals("a2"),
                    "preserve final answers across tools and intermediate messages");
        }
        ConversationTimeline.DesktopTurns blocked = new ConversationTimeline.DesktopTurns();
        for (String reason : List.of("tool", "truncated", "partial", "unsafe", "wrongType", "blank")) {
            blocked.add("question", "user", "userMessage", "问题", true, false);
            blocked.add("step", "assistant", "agentMessage", "不得回退到过程说明", true, false);
            blocked.add("end", reason.equals("tool") ? "tool" : "assistant",
                    reason.equals("wrongType") ? "fileChange" : "agentMessage",
                    reason.equals("unsafe") ? "token: test" : reason.equals("blank") ? " " : "最后一项",
                    !reason.equals("partial"), reason.equals("truncated"));
        }
        blocked.add("old", "user", "userMessage", "上一轮问题", true, false);
        blocked.add("cut", "user", "userMessage", "被截断", true, true);
        blocked.add("answer", "assistant", "agentMessage", "不应跨轮接续", true, false);
        check(blocked.recent().isEmpty(), "never fall back to narration or join unrelated turns");
    }

    private static void desktopContextSurvivesLocalOverflow() {
        List<Line> phone = new ArrayList<>();
        for (int i = 0; i < 6; ++i) {
            phone.add(user("u" + i, "手机问" + i));
            phone.add(answer("a" + i, "手机答" + i));
        }
        List<Line> desktop = List.of(user("q", "电脑问"), answer("r", "电脑答"));
        ConversationTimeline.Context sent = ConversationTimeline.merge(desktop, phone);
        check(sent.lines.size() == 12 && sent.remote.equals(desktop) && sent.lines.containsAll(desktop),
                "six phone pairs must leave room for the latest desktop pair");
        check(!sent.lines.contains(phone.get(0)) && sent.lines.contains(phone.get(11)), "drop oldest local pair");
        List<Line> more = new ArrayList<>(desktop);
        more.add(user("q2", "新问题"));
        more.add(answer("r2", "新答案"));
        ConversationTimeline.Context next = ConversationTimeline.merge(more, phone);
        check(next.hasNewRemote(sent) && next.remote.equals(more.subList(2, 4)), "track only included desktop turns");
        check(!next.hasNewRemote(next), "continuing must clear the new reply prompt");
        check(!next.hasNewRemote(ConversationTimeline.merge(more, List.of())), "local growth cannot create a new reply");
        check(!ConversationTimeline.merge(List.of(), phone).hasNewRemote(next), "no desktop context, no prompt");
        more.add(user("q3", "新问题"));
        more.add(answer("r3", "密码：测试"));
        more.add(user("q4", "尚未回答"));
        check(!ConversationTimeline.merge(more, phone).hasNewRemote(next), "skip unsafe and incomplete replies");
        ConversationTimeline.Context full = ConversationTimeline.merge(
                List.of(user("q", "问"), answer("a", "答".repeat(5999))), phone);
        check(full.lines.size() == 2 && full.remote.equals(full.lines), "reserve both character and pair budget");
        ConversationTimeline.Context duplicate = ConversationTimeline.merge(desktop,
                List.of(user("x", "电脑问"), answer("y", "电脑答")));
        check(duplicate.lines.size() == 2 && !duplicate.hasNewRemote(sent), "deduplicate across sources");
    }

    private static void contextFollowsTheLatestCompleteTurn() {
        List<Line> desktop = List.of(user("q", "电脑提问"), answer("r", "橘子"));
        List<Line> phone = List.of(user("u", "手机提问"), answer("a", "青竹"));
        ConversationTimeline.Context phoneLast = ConversationTimeline.merge(desktop, phone, false);
        check(phoneLast.lines.equals(List.of(desktop.get(0), desktop.get(1), phone.get(0), phone.get(1)))
                && phoneLast.remote.equals(desktop), "newer phone answer must be last for both transports");
        ConversationTimeline.Context desktopLast = ConversationTimeline.merge(desktop, phone, true);
        check(desktopLast.lines.get(3) == desktop.get(1)
                && desktopLast.lines.equals(ConversationTimeline.merge(desktop, phone).lines),
                "default order remains desktop latest");

        List<Line> many = new ArrayList<>();
        for (int i = 0; i < 6; i++) {
            many.add(user("q" + i, "提问" + i));
            many.add(answer("a" + i, "回复" + i));
        }
        ConversationTimeline.Context reserved = ConversationTimeline.merge(desktop, many, false);
        check(reserved.lines.size() == 12 && reserved.remote.equals(desktop)
                && reserved.lines.subList(2, 12).equals(many.subList(2, 12)),
                "reserve one desktop turn without moving it ahead of later phone replies");

        List<Line> large = List.of(user("long", "问"), answer("reply", "答".repeat(5999)));
        ConversationTimeline.Context localOnly = ConversationTimeline.merge(large, phone, false);
        check(localOnly.lines.equals(phone) && localOnly.remote.isEmpty()
                && !localOnly.hasNewRemote(null) && !localOnly.hasNewRemote(localOnly),
                "an older full-budget desktop turn cannot evict the phone turn or prompt to reconnect");
        check(ConversationTimeline.merge(large, phone, true).lines.equals(large),
                "full-budget desktop answer wins when newer");
        check(ConversationTimeline.merge(desktop, large, false).lines.equals(large),
                "full-budget phone answer wins when newer");
        List<Line> boundary = List.of(user("long", "问"), answer("reply", "答".repeat(5993)));
        check(ConversationTimeline.merge(boundary, phone, false).lines.size() == 4,
                "retain both turns when they fit exactly");
    }

    private static void discardPartialsPreservesTurnBoundaries() {
        ConversationTimeline timeline = new ConversationTimeline();
        timeline.put("u", true, "问题", true);
        timeline.put("a", false, "已回答", true);
        timeline.desktop = new DesktopPosition(12, "old");
        timeline.put("partial", true, "还没问完", false);
        check(!timeline.preferDesktop(20, "new"), "live transcription wins");
        timeline.discardPartials();
        check(timeline.preferDesktop(20, "new") && timeline.lines().size() == 2,
                "new desktop message becomes visible after hangup");
        timeline.put("u1", true, "被打断的问题", true);
        timeline.put("a1", false, "未定稿", false);
        timeline.put("u2", true, "未听完", false);
        timeline.put("a2", false, "另一轮回答", true);
        timeline.discardPartials();
        timeline.discardPartials();
        check(timeline.lines().size() == 4 && ConversationTimeline.recent(timeline.lines()).size() == 2,
                "retain final lines but never splice across discarded partials");
        ConversationTimeline restored = new ConversationTimeline();
        String previous = null;
        for (Line line : timeline.lines()) {
            restored.restore(line.key, line.user, line.text, !line.user && line.separatedFrom(previous));
            previous = line.key;
        }
        check(ConversationTimeline.recent(restored.lines()).size() == 2, "restore keeps missing subtitle boundaries");
        timeline.put("u3", true, "下一轮", true);
        timeline.put("a3", false, "正常回答", true);
        check(ConversationTimeline.recent(timeline.lines()).size() == 4, "next turn still pairs normally");
    }

    private static void identityDigestPreservesBoundaries() {
        String[] target = {"用户", "device", "role", "codex", "default", "space", "session"};
        String original = ConversationTimeline.digest(target);
        check(original.matches("[0-9a-f]{64}"), "stable hex key");
        check(original.equals(ConversationTimeline.digest(target.clone())), "deterministic");
        for (int i = 0; i < target.length; ++i) {
            String[] changed = target.clone();
            changed[i] += "2";
            check(!original.equals(ConversationTimeline.digest(changed)), "target dimension ignored: " + i);
        }
        check(!ConversationTimeline.digest("a:b", "c").equals(ConversationTimeline.digest("a", "b:c")),
                "separator collision");
        check(!ConversationTimeline.digest("", "角色").equals(ConversationTimeline.digest("角色")),
                "empty component");
    }

    private static void bubbleOrderSurvivesReopen() {
        ConversationTimeline timeline = new ConversationTimeline();
        check(timeline.preferDesktop(0, "old"), "desktop only");
        timeline.put("u", true, "暗号", true);
        timeline.put("a", false, "青竹", true);
        check(!timeline.preferDesktop(12, "old"), "no legacy baseline");
        check(timeline.needsBaseline(), "migrate rows saved before the position field");
        timeline.desktop = new DesktopPosition(12, "old");
        check(!timeline.needsBaseline(), "migrate a legacy row only once");
        check(!timeline.preferDesktop(15, "old"), "receipt alone must not take over");
        check(!timeline.preferDesktop(16, ""), "no displayable messages");
        check(!timeline.preferDesktop(11, "stale"), "cursor rollback");
        check(timeline.preferDesktop(20, "orange"), "new desktop turn");
        ConversationTimeline reopened = new ConversationTimeline();
        for (Line line : timeline.lines()) reopened.put(line.key, line.user, line.text, line.complete);
        reopened.desktop = timeline.desktop;
        check(reopened.preferDesktop(20, "orange"), "restored conversation must keep newest desktop turn");
        reopened.put("u2",true,"再问",false);
        check(!reopened.preferDesktop(20,"orange"), "live transcription");
        reopened.put("u2",true,"再问",true);
        reopened.desktop = new DesktopPosition(20, "orange");
        check(!reopened.preferDesktop(20,"orange"), "newer phone question");
        reopened.desktop = new DesktopPosition(0, "orange");
        check(reopened.preferDesktop(0,"changed"), "legacy snapshots can have no cursor");
    }

    private static void delayedAnswerKeepsDesktopUpdate() {
        ConversationTimeline timeline = new ConversationTimeline();
        DesktopPosition sent = new DesktopPosition(12, "old");
        DesktopPosition updated = new DesktopPosition(20, "new");
        timeline.put("u", true, "暗号是什么", true);
        timeline.desktop = sent;
        timeline.put("a", false, "青", false);
        check(!timeline.preferDesktop(updated.cursor, updated.message), "live voice stays visible");
        timeline.put("a", false, "青竹", true);
        timeline.desktop = sent;
        boolean newer = timeline.preferDesktop(updated.cursor, updated.message);
        List<Line> remote = List.of(user("q", "新暗号"), answer("r", "橘子"));
        List<Line> next = ConversationTimeline.merge(remote, timeline.lines(), newer).lines;
        check(newer && next.get(next.size() - 1) == remote.get(1), "late answer cannot hide newer desktop context");
        timeline.put("u2", true, "再问", true);
        timeline.put("a2", false, "橘子", true);
        timeline.desktop = updated;
        check(!timeline.preferDesktop(21, "new"), "new request acknowledged this desktop update");

        ConversationTimeline first = new ConversationTimeline();
        first.restore("q", true, "上次的暗号", false);
        first.restore("r", false, "还不知道", false);
        first.desktop = new DesktopPosition(DesktopPosition.UNSEEN.cursor, DesktopPosition.UNSEEN.message);
        check(!first.needsBaseline() && first.preferDesktop(0, "first"), "first snapshot after offline dispatch");
        check(!first.preferDesktop(10, ""), "an empty receipt cannot replace the local pair");
    }

    private static void unicodeBudgetAndMemoryPreview() {
        String emoji = "🌱".repeat(5999);
        List<Line> turns = List.of(user("q", "问"), answer("a", emoji));
        check(ConversationTimeline.recent(turns).equals(turns), "Unicode scalars, not UTF-16 units");
        check(ConversationTimeline.recent(List.of(user("q", "再问"), answer("a", emoji))).isEmpty(),
                "an over-budget pair is not truncated");
        check(ConversationTimeline.memoryPreview(turns).equals("问 / " + "🌱".repeat(396)),
                "preview never splits a surrogate pair");
        check(ConversationTimeline.memoryPreview(List.of(user("q", "问"), answer("a", "  回答   ")))
                .equals("问 / 回答"), "preview is exactly the trimmed payload");
        check(ConversationTimeline.memoryPreview(List.of(user("q", "\u00a0 \u3000问"),
                answer("a", "回答\u2003 \ufeff"))).equals("问 / 回答"), "match Vault edge trimming");
        check(ConversationTimeline.memoryPreview(List.of(user("q", "🌱".repeat(500)), answer("a", "答")))
                .equals("🌱".repeat(400)), "400 supplementary characters fit the Vault UTF-16 limit");
        for (String secret : List.of("ghp_abcdefghijkl", "dpapi1:abcdef", "[REDACTED]",
                "pk_abcdefghijkl", "例pk_abcdefghijkl")) {
            check(ConversationTimeline.memoryPreview(List.of(user("q", "问"), answer("a", secret))).isEmpty(),
                    "do not preview values that the Vault must redact");
        }
        check(ConversationTimeline.memoryPreview(List.of(user("q", "问"),
                new Line("a", false, "未完成", false))).isEmpty(), "no partial memory");
    }

    public static void main(String[] args) {
        unicodeBudgetAndMemoryPreview();
        delayedAnswerKeepsDesktopUpdate();
        bubbleOrderSurvivesReopen();
        transcriptUpdatesStayInPlace();
        unsafeAndUnfinishedTurnsStayLocal();
        recentPairsRespectLimits();
        desktopUsesOnlyTheLastReplyPerTurn();
        desktopContextSurvivesLocalOverflow();
        contextFollowsTheLatestCompleteTurn();
        discardPartialsPreservesTurnBoundaries();
        identityDigestPreservesBoundaries();
        System.out.println("Conversation timeline checks passed");
    }
}
