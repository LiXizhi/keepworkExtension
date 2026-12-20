#!/usr/bin/env python3
"""Opt-in local playback and overlay lifecycle checks on a pre-authorized Redmi."""
import argparse
from pathlib import Path
import re
import time

import ui
from ui import HOME, PERSONAL, REGULAR, Regression, require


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

    def floating(self):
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
        finally:
            self.shell(f"am start -W -n {self.pkg}/com.keepwork.mobile.MainActivity --ez openCompanionStage true")
            time.sleep(.6)
            self.see("悬浮后返回", HOME)
            self.more()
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
    parser.add_argument("--code", type=int, default=101)
    parser.add_argument("--name", default="0.2.294")
    parser.add_argument("--checks", nargs="+", choices=["sample", "floating"], required=True)
    args = parser.parse_args()
    ui.TAPS.update(("悬浮", "关闭悬浮", "元气试听"))
    Extra(args).run()
