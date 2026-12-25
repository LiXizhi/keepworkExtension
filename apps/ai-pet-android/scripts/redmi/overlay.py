#!/usr/bin/env python3
"""Opt-in local playback and overlay lifecycle checks on a pre-authorized Redmi."""
import argparse
from pathlib import Path
import re
import time
from xml.etree import ElementTree as ET

import ui
from ui import HOME, PERSONAL, REGULAR, Regression, require

PET = "白饭军团 AI 桌宠"
DOCK = "白饭军团 · 语音与目标"
TOOLS = "语音工具栏"
POPUP = "白饭军团 · 对话"


class Extra(Regression):
    def idle(self):
        require(self.shell("dumpsys media_projection | grep -cE '^[[:space:]]*null[[:space:]]*$'") == "1",
                "检测到其他投影")
        for name in (REGULAR, PERSONAL):
            require(not self.shell(f"dumpsys activity services {name} | grep -E 'ServiceRecord.*(VoiceSessionService|PhoneScreenService|PetOverlayService)' || true"),
                    "已存在通话、共享或悬浮，保持原状态")

    def sample(self):
        require(self.pkg == PERSONAL, "个人音色仅在个人验收版检查")
        self.idle()
        self.profile()
        self.scroll("伙伴声音")
        self.step("伙伴声音", "试听入口", "小龙女声线 当前元气声线 已配对 元气试听 返回")
        uid = self.shell(f"pm list packages -U {self.pkg} | grep '^package:{self.pkg} ' | cut -d: -f3")
        require(uid.isdigit(), "不能确认应用 UID")

        # MIUI logs the owning UID only when creating the player. Subsequent
        # start/stop events refer to that instance by its numeric piid.
        def players():
            log = self.shell(f'dumpsys audio | grep -i "uid/pid:{uid}/" || true')
            return set(re.findall(r'new player piid:(\d+) .*type:android.media.MediaPlayer', log))

        before = players()
        self.tap("元气试听")
        deadline = time.monotonic() + 30
        elapsed = 0
        while time.monotonic() < deadline:
            new = players() - before
            require(len(new) <= 1, "有其它播放器介入")
            if new:
                player = next(iter(new))
                log = self.shell(f'dumpsys audio | grep -E "player piid:{player} event:(started|stopped)" || true')
                times = {}
                for h, m, sec, ms, event in re.findall(
                        r'(\d\d):(\d\d):(\d\d):(\d{3}) player piid:\d+ event:(started|stopped)', log):
                    times[event] = int(h)*3600000 + int(m)*60000 + int(sec)*1000 + int(ms)
                if "started" in times and "stopped" in times:
                    elapsed = (times["stopped"] - times["started"]) % 86400000 / 1000
                    break
            time.sleep(.55)
        self.result["sampleSeconds"] = elapsed
        print("离线播放秒数", elapsed, flush=True)
        require(15 <= elapsed <= 19, "未确认与离线试听文件相符的完整播放")
        self.see("试听完成", "小龙女声线 当前元气声线 已配对 元气试听 返回")
        self.back("个人设置")
        self.back()
        self.idle()

    def targets(self):
        # Start and stop each probe independently. Never touch pairing or
        # session list items, including dialogs that survive a failed probe.
        for target in ("工作区", "会话"):
            self.floating(target)

    def layers(self, pid, point=None):
        # Application overlays are non-focusable. Verify their exact process,
        # touchable region and input stacking instead of tapping the launcher.
        result = {}
        hit = None
        for row in self.shell("dumpsys input | grep touchableRegion").splitlines():
            if re.search(r"displayId=(?!0\b)\d+", row):
                continue
            if any(flag in row for flag in ("NOT_VISIBLE", "NOT_TOUCHABLE", "NO_INPUT_CHANNEL", " | SPY", "visible=false")):
                continue
            owner = re.search(r"ownerPid=" + pid + r"\b", row)
            title = next((key for key in (PET, DOCK, TOOLS, POPUP)
                          if owner and key in row), "")
            boxes = re.findall(r"\[(-?\d+),\s*(-?\d+)\]\[(-?\d+),\s*(-?\d+)\]", row.split("touchableRegion=")[-1])
            if title:
                require(len(boxes) == 1 and title not in result, "悬浮触控区域不唯一")
                result[title] = tuple(map(int, boxes[0]))
            if point and hit is None:
                x, y, _ = point
                for box in boxes:
                    l, t, r, b = map(int, box)
                    if l <= x < r and t <= y < b:
                        hit = title
                        break
        if point:
            require(hit == point[2], "入口被其他窗口遮挡")
        return result

    def overlay_labels(self):
        # Some Android images omit non-focusable windows even with --windows.
        # Only keep known captions. Never persist the launcher or user labels.
        raw = self.adb("exec-out", "uiautomator", "dump", "--windows", "--compressed", "/dev/tty")
        match = re.search(r"<(displays|hierarchy|windows)\b.*?</\1>", raw, re.S)
        if not match:
            return set()
        try:
            tree = ET.fromstring(match[0])
        except ET.ParseError:
            return set()
        labels = set()
        for node in tree.iter("node"):
            if node.get("package") != self.pkg:
                continue
            desc = node.get("content-desc", "")
            for name in ("工作区", "会话"):
                if desc == name or desc.startswith(name + " "):
                    labels.add(name)
            if desc in ("搜索", "管理电脑", "新建会话", "关闭"):
                labels.add(desc)
            if node.get("text") in ("连接电脑", "电脑配对与管理", "继续普通聊天"):
                labels.add(node.get("text"))
            require("点按查看片段" not in desc and "点按查看全文" not in desc, "发现对话气泡")
        return labels

    def tap_overlay(self, pid, expected, bounds, x, y):
        home = self.shell("cmd package resolve-activity --brief -a android.intent.action.MAIN -c android.intent.category.HOME")
        launcher = re.search(r"(?m)^([a-zA-Z0-9_.]+)/", home)
        focus = self.shell("dumpsys window | grep mCurrentFocus")
        require((launcher and " " + launcher[1] + "/" in focus)
                or any(ui.target_window(focus, pkg) for pkg in (REGULAR, PERSONAL)),
                "前台不属于桌面或白饭应用，停止悬浮点击")
        require(self.layers(pid, (x, y, expected)).get(expected) == bounds, "悬浮位置变化")
        self.shell(f"input tap {x} {y}")
        time.sleep(.7)

    def open_target(self, target):
        time.sleep(.7)
        pid = self.shell(f"pidof {self.pkg}")
        require(pid.isdigit(), "悬浮进程不唯一")
        # WindowManager reports the service before its touch regions settle.
        deadline = time.monotonic() + 5
        while True:
            before = self.layers(pid)
            if PET in before or time.monotonic() >= deadline:
                break
            time.sleep(.2)
        require(PET in before and TOOLS not in before and POPUP not in before, "未确认收起状态")
        pet = before[PET]
        l, t, r, b = pet
        require(0 <= l < r <= self.w and 0 <= t < b <= self.h and r-l == b-t
                and r-l >= 120*self.dp - 1, "桌宠边界异常")
        # A pinned target row can already be visible. Otherwise expand by tapping
        # the safe center of the actor, well clear of the voice mark at its corner.
        pinned = DOCK in before
        if not pinned:
            self.verify()
            opened = time.monotonic()
            self.tap_overlay(pid, PET, pet, (l+r)//2, (t+b)//2)
            before = self.layers(pid)
            require(before.get(PET) == pet and TOOLS in before, "展开时位置变化或缺少工具栏")
        require(DOCK in before, "缺少工作区和会话双入口")
        l, t, r, b = before[DOCK]
        require(0 <= l < r <= self.w and 0 <= t < b <= self.h and r-l >= 88*self.dp,
                "双入口宽度或屏幕边界异常")
        # The toolbar and dock may appear above, below or beside the actor.
        # Their hit regions must form one contiguous cluster without overlap.
        regions = [pet]
        for key in (TOOLS, DOCK):
            if key not in before:
                continue
            row = before[key]
            x0, y0, x1, y1 = row
            require(abs(y1-y0-44*self.dp) <= 3 and 0 <= x0 < x1 <= self.w and 0 <= y0 < y1 <= self.h,
                    "快捷操作高度或屏幕边界异常")
            require(all(not ui.overlaps(row, box) for box in regions), "快捷操作与桌宠或其他控件重叠")
            distances = [max(x0-right, left-x1, y0-bottom, top-y1) for left, top, right, bottom in regions]
            require(abs(min(distances)-6*self.dp) <= 3, "快捷操作未紧邻角色或工具栏")
            regions.append(row)
        initial = self.overlay_labels()
        require(not initial or {"工作区", "会话"} <= initial, "悬浮双入口不完整")
        # A slow accessibility dump may outlive the six-second controls.
        # In that case only reopen the same, verified idle actor. Never tap
        # the old dock position while the launcher is underneath.
        if not pinned and time.monotonic() - opened > 3.5:
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline:
                current = self.layers(pid)
                if current == {PET: pet}:
                    break
                time.sleep(.25)
            else:
                raise SystemExit("等待工具栏自动收起超时")
            self.verify()
            self.tap_overlay(pid, PET, pet, (pet[0]+pet[2])//2, (pet[1]+pet[3])//2)
            require(self.layers(pid) == before, "再次展开后工具栏区域已变化")
        x = (3*l+r)//4 if target == "工作区" else (l+3*r)//4
        self.tap_overlay(pid, DOCK, before[DOCK], x, (t+b)//2)
        after = self.layers(pid)
        panel = after.get(POPUP)
        require(panel and panel != before.get(POPUP) and panel[3]-panel[1] > 100*self.dp,
                "未确认入口打开面板")
        labels = self.overlay_labels()
        if {"关闭", "电脑配对与管理"} <= labels:
            page = "连接电脑"
        elif {"关闭", "搜索", "管理电脑"} <= labels:
            page = "工作区列表"
        elif target == "会话" and {"关闭", "搜索", "新建会话"} <= labels:
            page = "会话列表"
        else:
            require(not labels - {"工作区", "会话"}, "弹层与预期不符")
            page = "仅确认独立弹层，系统未提供面板标签"
        self.result.setdefault("targets", {})[target] = dict(
            avatar=pet, buttons=before[DOCK], panel=panel, labels=sorted(initial), page=page)
        self.save()
        print("脚下入口", target, page, flush=True)

    def floating(self, target=None):
        self.idle()
        ops = self.shell(f"cmd appops get {self.pkg} SYSTEM_ALERT_WINDOW")
        notifications = self.shell(f"dumpsys package {self.pkg} | grep 'POST_NOTIFICATIONS: granted=true' || true")
        require("SYSTEM_ALERT_WINDOW: allow" in ops and notifications, "需已授权悬浮与通知")
        self.more()
        require("悬浮" in self.labels and "关闭悬浮" not in self.labels, "悬浮初始状态不符")
        self.tap("悬浮")
        seen = False
        try:
            for _ in range(12):
                active = self.shell(f"dumpsys activity services {self.pkg} | grep 'ServiceRecord.*PetOverlayService' || true")
                window = self.shell("dumpsys window windows | grep -F '白饭军团 AI 桌宠' || true")
                if active and window:
                    seen = True
                    print("已确认悬浮服务及桌宠窗口", flush=True)
                    break
                time.sleep(.3)
            if seen and target:
                self.open_target(target)
        finally:
            self.shell(f"am start -W -n {self.pkg}/com.keepwork.mobile.MainActivity --ez openCompanionStage true")
            time.sleep(.6)
            self.see("悬浮后返回", HOME)
            self.more()
            self.tools()
            if "关闭悬浮" in self.labels:
                self.step("关闭悬浮", "关闭后首页", HOME)
            else:
                self.focus()
                self.shell("input keyevent KEYCODE_BACK")
            time.sleep(.5)
            self.idle()
        require(seen, "未观察到桌宠窗口")
        self.more()
        require("悬浮" in self.labels and "关闭悬浮" not in self.labels, "关闭后菜单未恢复")
        self.focus()
        self.shell("input keyevent KEYCODE_BACK")
        self.see("恢复首页", HOME)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--serial", required=True)
    parser.add_argument("--package", choices=(REGULAR, PERSONAL), required=True)
    parser.add_argument("--apk", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    ui.version_args(parser)
    parser.add_argument("--checks", nargs="+", choices=["sample", "floating", "targets"], required=True)
    args = parser.parse_args()
    ui.TAPS.update(("悬浮", "关闭悬浮", "元气试听"))
    Extra(args).run()
