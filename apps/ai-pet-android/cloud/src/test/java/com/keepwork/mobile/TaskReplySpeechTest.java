package com.keepwork.mobile;

import java.util.Arrays;
import com.keepwork.mobile.RelayClient.ChatMessage;

/** Standalone JVM tests. No Android account, microphone, network or provider needed. */
public final class TaskReplySpeechTest {
    private static void check(boolean value) {
        if (!value) throw new AssertionError();
    }

    private static ChatMessage message(String type, String role, boolean complete, boolean truncated) {
        return new ChatMessage("reply", role, type, "", "可以啦", "", "", truncated, complete);
    }

    public static void main(String[] args) {
        TaskReplySpeech surface = new TaskReplySpeech();
        check(!surface.moved("A", 1, null)); // UI mounted before the first snapshot.
        check(!surface.moved("A", 1, "history"));
        check(!surface.moved("A", 1, ""));
        check(!surface.moved("A", 1, "history"));
        check(surface.moved("A", 1, "fresh"));
        check(!surface.moved("A", 1, "fresh"));
        check(!surface.moved("B", 2, "other-history"));
        check(!surface.moved("B", 3, "retargeted"));
        check(surface.moved("B", 3, "new"));
        check(!surface.moved("C", 4, null));
        check(!surface.moved("C", 4, "history"));
        check(!surface.moved("D-unbound", 5, null));
        check(!surface.moved("D-bound", 5, "")); // Created before postTurn.
        check(surface.moved("D-bound", 5, "first-reply"));
        check(!surface.moved("D-bound", 5, "first-reply"));
        surface.reset(null);
        check(!surface.moved("A", 4, "fresh"));
        check(TaskReplySpeech.claim("A", "fresh", true));
        check(!TaskReplySpeech.claim("A", "fresh", true));
        check(TaskReplySpeech.claim("A", "fresh", false));
        check(!TaskReplySpeech.claim("A", "fresh", true));
        check(TaskReplySpeech.claim("B", "fresh", true));

        ChatMessage answer = message("agentMessage", "assistant", true, false);
        check(TaskReplySpeech.lastFinal(Arrays.asList(answer)) == answer);
        for (ChatMessage tail : Arrays.asList(message("tool", "assistant", true, false),
                message("agentMessage", "assistant", false, false),
                message("agentMessage", "assistant", true, true),
                message("", "user", true, false), message("", "tool", true, false))) {
            check(TaskReplySpeech.lastFinal(Arrays.asList(answer, tail)) == null);
        }
        check(TaskReplySpeech.forCloud("嗨，我在这儿！你看，是这样。").equals("嗨，我在这儿！你看，是这样。"));
        check(TaskReplySpeech.forCloud("已完成。\n```bash\nunsafe code\n```").equals("已完成。"));
        check(TaskReplySpeech.forCloud("已完成。\n```bash\nunsafe code").equals("已完成。"));
        check(TaskReplySpeech.forCloud("已完成。[查看](https://example.org/read)").equals("已完成。查看"));
        for (String text : Arrays.asList("/Users/test/data", "token: do-not-read", "密码：123", "C:\\test",
                "https://example.org/a?q=42", "```bash\nprivate", "密钥：test", "Bearer value"))
            check(TaskReplySpeech.forCloud(text).isEmpty());
        String longText = String.join("", java.util.Collections.nCopies(100, "🦊🦊"));
        check(ConversationTimeline.characters(TaskReplySpeech.forCloud(longText)) == 180);
        System.out.println("Task reply selection, claim, safe excerpt, and replay tests passed");
    }
}
