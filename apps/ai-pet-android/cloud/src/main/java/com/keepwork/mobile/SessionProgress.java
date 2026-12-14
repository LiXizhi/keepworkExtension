package com.keepwork.mobile;

/** Main-thread guard for full snapshots. Cursors are revisions, not event counts. */
final class SessionProgress {
    private long generation;
    private String sessionId = "";
    private long lastCursor = -1;

    long attach(String id) {
        if (!sessionId.equals(id)) lastCursor = -1;
        sessionId = id;
        return ++generation;
    }

    void close() {
        generation++;
    }

    long generation() {
        return generation;
    }

    boolean current(long stream, String id) {
        return generation == stream && !sessionId.isEmpty() && sessionId.equals(id);
    }

    enum Change { STALE, REPEAT, NEW }

    Change accept(long stream, String id, long cursor) {
        if (!current(stream, id) || cursor < lastCursor) return Change.STALE;
        if (cursor == lastCursor) return Change.REPEAT;
        lastCursor = cursor;
        return Change.NEW;
    }

    static boolean isActive(String status) {
        return "starting".equals(status) || "running".equals(status) || "waiting".equals(status);
    }

    static String toolLabel(String status, String sessionStatus) {
        if ("completed".equals(status)) return "完成";
        if ("failed".equals(status)) return "失败";
        if ("interrupted".equals(status) || "cancelled".equals(status)) return "已中断";
        if (isActive(sessionStatus) && ("inProgress".equals(status) || "running".equals(status))) {
            return "进行中";
        }
        return "结果未确认";
    }

    static String syncNote(String syncState) {
        if ("partial".equals(syncState)) return "部分输出待同步";
        if ("recovering".equals(syncState)) return "正在同步最新执行结果";
        if ("delayed".equals(syncState)) return "进度同步稍慢";
        return "";
    }

    // Used for lock-screen notifications too. Never include raw CLI output here.
    static String summary(String status, String error, String syncState, boolean pending) {
        if ("interrupted".equals(status)) {
            if (error.contains("Native CLI event limit exceeded")) return "电脑端处理进度消息时发生过载，任务已中断";
            if (error.contains("Native CLI exited") || error.contains("Native CLI disconnected")
                    || error.contains("Native CLI output closed")) return "电脑端执行进程已退出，任务中断";
            return "任务已中断";
        }
        if ("uncertain".equals(status)) return "任务状态待确认，请重新同步";
        if ("failed".equals(status)) return "任务执行失败";
        if ("error".equals(status)) return "任务出现异常，请查看执行详情";
        if ("completed".equals(status)) return "任务已完成";
        if (!isActive(status)) return "待命中";
        if (pending || "waiting".equals(status)) return "等待你的审批";
        String note = syncNote(syncState);
        return note.isEmpty() ? "正在执行任务" : "任务运行中，" + note;
    }
}
