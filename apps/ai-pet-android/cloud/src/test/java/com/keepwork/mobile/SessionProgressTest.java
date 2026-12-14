package com.keepwork.mobile;

/** JVM-only regression checks. Run scripts/check-session-progress.sh. */
public final class SessionProgressTest {
    private SessionProgressTest() {}

    public static void main(String[] args) {
        SessionProgress progress = new SessionProgress();
        long first = progress.attach("first");
        check(progress.accept(first, "first", 4) == SessionProgress.Change.NEW);
        check(progress.accept(first, "first", 486) == SessionProgress.Change.NEW);
        check(progress.accept(first, "first", 4) == SessionProgress.Change.STALE);
        check(progress.accept(first, "first", 486) == SessionProgress.Change.REPEAT);
        progress.close();
        long reconnect = progress.attach("first");
        check(progress.accept(first, "first", 500) == SessionProgress.Change.STALE);
        check(progress.accept(reconnect, "first", 485) == SessionProgress.Change.STALE);
        check(progress.accept(reconnect, "first", 486) == SessionProgress.Change.REPEAT);
        check(progress.accept(reconnect, "wrong", 800) == SessionProgress.Change.STALE);
        long second = progress.attach("second");
        check(progress.accept(second, "second", 1) == SessionProgress.Change.NEW);
        check(progress.accept(reconnect, "first", 900) == SessionProgress.Change.STALE);
        check("结果未确认".equals(SessionProgress.toolLabel("inProgress", "interrupted")));
        check("结果未确认".equals(SessionProgress.toolLabel("", "running")));
        check("失败".equals(SessionProgress.toolLabel("failed", "interrupted")));
        check("完成".equals(SessionProgress.toolLabel("completed", "failed")));
        check("进行中".equals(SessionProgress.toolLabel("running", "running")));
        check("等待你的审批".equals(SessionProgress.summary("running", "", "delayed", true)));
        check("任务已完成".equals(SessionProgress.summary("completed", "", "recovering", true)));
        check(SessionProgress.summary("running", "", "delayed", false).contains("同步稍慢"));
        check(SessionProgress.summary("uncertain", "", "", false).contains("待确认"));
        check(SessionProgress.summary("interrupted", "Native CLI event limit exceeded", "", true).contains("过载"));
        check(!SessionProgress.summary("failed", "secret /tmp/abcd", "normal", false).contains("secret"));
        System.out.println("Session progress checks passed");
    }

    private static void check(boolean condition) {
        if (!condition) throw new AssertionError("Invalid session progress projection");
    }
}
