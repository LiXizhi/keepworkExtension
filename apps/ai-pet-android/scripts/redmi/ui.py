#!/usr/bin/env python3
"""Redmi UI regression for both installed cloud packages.

python3 -B ui.py --serial "$SERIAL" --package com.baifan.mobile.v5qa --apk "$APK" --out run.json
Use --checks voice preview screen for a subset. Only local controls are tapped.
Use --checks tabs fishpreview to exercise the added destinations without changing roles.
Only --emulator --checks fish temporarily switches role on an isolated emulator.
No screenshots, text entry, permission grants or call initiation.
"""
import argparse
import hashlib
import itertools
import json
from pathlib import Path
import re
import subprocess
import time
from xml.etree import ElementTree as ET

REGULAR = "com.baifan.mobile"
PERSONAL = REGULAR + ".v5qa"
CHECKS = ("voice", "preview", "screen", "settings", "systemback", "menu", "roles", "keyboard", "history")
OPTIONAL = ("tabs", "fishpreview", "fish")
DESTINATIONS = ("小家", "基地", "山城")
ROLE_CARDS = {"小龙女卡", "大肥鱼卡", "角色卡"}
HOME = "小家 伙伴形象 更多"
# The idle invitation is replaced by an alert when a task needs attention.
# Neither the invitation nor the pet itself is a safe navigation tap.
MARKS = {"开始语音", "有新提醒"}
TAPS = set(("个人设置 伙伴声音 语音与隐私 悬浮外观 本机文件 动作图册 返回 更多 陪伴工具 动作体验 关闭 "
            "小家 基地 山城 大肥鱼动作体验 全部75 全部189 下一步 打断 看手机屏幕 工作 切换伙伴入口 键盘输入 保留草稿并关闭 历史记录 搜索记录 电脑 伙伴").split())
FISH_VOICE = {"当前声线 · Vivi", "当前声线 · 大肥鱼专属音色", "绑定专属音色 ID", "更换专属音色 ID", "恢复 Vivi"}
VISIBLE = TAPS | ROLE_CARDS | FISH_VOICE | MARKS | set((HOME + " 敬请期待 大肥鱼声线 大肥鱼演示 账号与登录 版本号 电脑与配对 使用偏好 关于白饭军团 小龙女声线 当前元气声线 已配对 "
    "切换到小龙女 配对个人语音 重新配对 动画原声 元气试听 联网试听 豆包试听 元气个人语音 专属音色 仅互动 低频 "
    "偏好与授权 在其他应用上预览 角色大小 悬浮 返回悬浮 关闭悬浮 停止共享 网页聊天 电脑工作 角色卡 切换伙伴 "
    "登录后和角色聊天 接续电脑对话 让伙伴看手机屏幕？ 取消 选择共享范围 发送 输入框 伙伴快捷操作 夜间待命 "
    "动作演示 场景演示 连播 音效 重播待机呼吸 重播东张西望 重播被打断 小龙女动作体验 我的 聊天 陪伴 显示字幕 隐藏字幕").split())


def require(ok, message):
    if not ok:
        raise SystemExit(message)


def voice_heading(role):
    return "大肥鱼声线" if role == "大肥鱼" else "小龙女声线"


def check_voice(labels, package, role):
    if role == "大肥鱼":
        require(not labels & {"小龙女声线", "切换到小龙女", "动画原声", "元气试听", "元气个人语音", "当前元气声线",
                              "已配对", "配对个人语音", "重新配对", "专属音色"}, "大肥鱼误用小龙女声线入口")
        expected = {"当前声线 · Vivi"}
        if package == PERSONAL:
            if "当前声线 · 大肥鱼专属音色" in labels:
                expected = {"当前声线 · 大肥鱼专属音色", "更换专属音色 ID", "恢复 Vivi"}
            else:
                expected.add("绑定专属音色 ID")
        require(labels & FISH_VOICE == expected, "大肥鱼声线或专属音色入口不符合预期")
        return
    require(not labels & FISH_VOICE, "其他伙伴出现大肥鱼声线入口")
    if role != "小龙女":
        require("切换到小龙女" in labels, "未见切换到小龙女入口")
    elif package == PERSONAL:
        require({"当前元气声线", "已配对", "元气试听", "联网试听"} <= labels, "个人声线或配对状态未确认")
    else:
        require(not labels & {"元气试听", "元气个人语音", "当前元气声线"}, "普通版出现个人音色")
        require("豆包试听" in labels, "普通声线入口未确认")


def version_args(parser):
    source = (Path(__file__).resolve().parents[2] / "cloud/build.gradle.kts").read_text()
    code = re.search(r"(?m)^\s*versionCode = (\d+)", source)
    name = re.search(r'(?m)^\s*versionName = "([^"]+)"', source)
    require(code and name, "无法从工程读取版本")
    parser.add_argument("--code", type=int, default=int(code[1]))
    parser.add_argument("--name", default=name[1])
    parser.add_argument("--emulator", action="store_true", help="仅用于隔离的本地测试模拟器")


def controls(raw, package, version, roles=None):
    """Keep strictly allowlisted control names. Do not log XML, addresses or field contents."""
    start, end = raw.find("<hierarchy"), raw.find("</hierarchy>")
    if start < 0 or end < start:
        return []
    try:
        tree = ET.fromstring(raw[start:end + len("</hierarchy>")])
    except ET.ParseError:
        return []
    rows = []
    for node in tree.iter("node"):
        if node.get("package") != package:
            continue
        label = node.get("content-desc") or node.get("text") or ""
        kind = node.get("class", "")
        enabled = node.get("clickable") == "true" and node.get("enabled") == "true"
        if kind.endswith("EditText"):
            label = "输入框"
        elif any(label == name + " " + version for name in ("白饭军团", "白饭 V5 验收", "白饭军团·验收")):
            label = "版本号"
        elif label.startswith("角色大小，"):
            label = "角色大小"
        elif label.startswith("切换伙伴，当前"):
            if roles is not None and label in ("切换伙伴，当前小龙女", "切换伙伴，当前大肥鱼"):
                roles["title"] = label[-3:]
            label = "切换伙伴入口"
        elif "，轻点互动" in label:
            if roles is not None and label.startswith(("小龙女，", "大肥鱼，")):
                roles["actor"] = label[:3]
            label = "伙伴形象"
        elif re.fullmatch(r"工作\s*·\s*\d+\s*待审批", label):
            label = "工作"
        elif enabled and re.match(r"^[^，]+，(Claude|GPT|Gemini|Grok|Qwen|Kimi|GLM|MiniMax|DeepSeek)，", label):
            if label.startswith(("小龙女，GPT，", "大肥鱼，DeepSeek，")):
                label = label[:3] + "卡"
            else:
                label = "角色卡"
        elif label.startswith("已配对 · "):
            label = "已配对"
        elif label == "当前声线 · 元气小龙女":
            label = "当前元气声线"
        elif label == "元气小龙女 · 个人语音":
            label = "元气个人语音"
        elif label == "使用专属音色 ID" or label.startswith("专属音色 "):
            label = "专属音色"
        elif label == "小龙女 · 动作体验":
            label = "动作演示"
        elif label == "大肥鱼 · 动作体验":
            label = "大肥鱼演示"
        elif label in ("全部 189", "全部 75"):
            label = label.replace(" ", "")
        elif label == "大肥鱼动作体验" and not kind.endswith(".Button"):
            continue
        if label not in VISIBLE:
            continue
        box = list(map(int, re.findall(r"-?\d+", node.get("bounds", ""))))
        if len(box) == 4 and box[0] < box[2] and box[1] < box[3]:
            rows.append([label, box, enabled, node.get("selected") == "true", node.get("focused") == "true"])
    return rows


def overlaps(box, other):
    x, y, r, b = box
    l, t, rr, bb = other
    return min(r, rr) > max(x, l) and min(b, bb) > max(y, t)


def target_window(line, package):
    return re.search(r"(?<![\w.])" + re.escape(package)
                     + r"/com\.keepwork\.mobile\.(?:MainActivity|Launcher[A-Za-z]+|PhoneScreenActivity)\b", line)


class Regression:
    def __init__(self, args):
        self.args = args
        self.pkg = args.package
        self.stamp = f"{args.name}（{args.code}）"
        self.result = {"package": self.pkg, "version": args.code, "versionName": args.name,
                       "checks": args.checks, "passed": [], "pages": {}, "status": "running"}
        self.rows = []
        self.emulator = False

    def adb(self, *args):
        try:
            result = subprocess.run(["adb", "-s", self.args.serial, *args], capture_output=True, timeout=25)
        except (subprocess.TimeoutExpired, OSError):
            raise SystemExit("设备操作超时或 ADB 不可用")
        require(result.returncode == 0, "设备操作失败")
        return result.stdout.decode("utf-8", errors="replace").strip()

    def shell(self, command):
        return self.adb("shell", command)

    def verify(self):
        info = self.shell(f"dumpsys package {self.pkg} | grep -E 'versionCode=|versionName='")
        require(re.search(rf"versionCode={self.args.code}\b", info)
                and re.search("versionName=" + re.escape(self.args.name) + r"(?:\s|$)", info), "版本不符合预期")
        sha = self.shell(f"pm path {self.pkg} | cut -d: -f2 | xargs sha256sum | cut -d' ' -f1")
        require(sha == self.result["sha256"], "设备安装文件与指定 APK 不一致")
        services = self.shell(f"dumpsys activity services {self.pkg} | grep -E 'VoiceSessionService|PhoneScreenService' || true")
        require(not services, "先保留当前语音或看屏状态，停止 UI 回归")

    def save(self):
        self.args.out.write_text(json.dumps(self.result, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")

    def focus(self):
        window = self.shell("dumpsys window | grep mCurrentFocus")
        require(target_window(window, self.pkg), "焦点已离开受测应用")
        return window

    def obstacles(self):
        obstacles = []
        for line in self.shell("dumpsys input | grep touchableRegion").splitlines():
            if re.search(r"displayId=(?!0\b)\d+", line):
                continue
            if target_window(line, self.pkg):
                break
            if any(item in line for item in ("NOT_VISIBLE", "NOT_TOUCHABLE", "NO_INPUT_CHANNEL", " | SPY", "visible=false")):
                continue
            for box in re.findall(r"\[(-?\d+),\s*(-?\d+)\]\[(-?\d+),\s*(-?\d+)\]", line.split("touchableRegion=")[-1]):
                x, y, r, b = map(int, box)
                obstacles.append([x-5, y-5, r+5, b+5])
        else:
            raise SystemExit("无法确认应用的触控区域")
        self.focus()
        return obstacles

    def see(self, title, needs="", *, heading=None, selected=None):
        for _ in range(3):
            time.sleep(.46)
            self.focus()
            raw = self.adb("exec-out", "uiautomator", "dump", "--compressed", "/dev/tty")
            self.roles_seen = {}
            self.rows = controls(raw, self.pkg, self.stamp, self.roles_seen)
            self.labels = {row[0] for row in self.rows}
            missing = set(needs.split()) - self.labels
            if needs == HOME and not self.labels & MARKS:
                missing.add("头顶符号")
            if self.rows and not missing:
                break
        require(self.rows, "未读到受测应用控件")
        pages = self.result["pages"]
        key = title if title not in pages else f"{title} {len(pages)+1}"
        pages[key] = self.rows
        self.save()
        print(key, " ".join(row[0] for row in self.rows), flush=True)
        require(not missing, "缺少预期控件 " + " ".join(sorted(missing)))
        if heading:
            require(any(r[0] == heading and not r[2] for r in self.rows), "页面标题不匹配 " + heading)
        if selected:
            require(any(r[0] == selected and r[3] for r in self.rows), "未选中 " + selected)
        for label, (x, y, r, b), *_ in self.rows:
            require(0 <= x < r <= self.w and 0 <= y < b <= self.h, "控件越界 " + label)
        # Cleanup after an interrupted emulator role switch also inspects home
        # without knowing the current route ahead of time.
        at_home = set(HOME.split()) <= self.labels
        if at_home:
            require(not self.labels & {"基地", "山城", "历史记录", "切换伙伴入口", "个人设置", "键盘输入"},
                    "小家仍有常驻底栏或旧入口")
            pets = [r[1] for r in self.rows if r[0] == "伙伴形象" and r[2]]
            marks = [r[1] for r in self.rows if r[0] in MARKS and r[2]]
            require(len(pets) == len(marks) == 1, "伙伴形象或头顶符号缺失或重复")
            _, t, _, b = pets[0]
            ml, mt, mr, mb = marks[0]
            require(min(mr - ml, mb - mt) >= 44*self.dp - 1 and mb <= (t+b)//2,
                    "头顶交互区域过小或遮住角色中心")
        for a, b in itertools.combinations([r for r in self.rows if r[2]], 2):
            # The mark can overlap the transparent upper corner of the actor.
            if at_home and "伙伴形象" in (a[0], b[0]) and {a[0], b[0]} & MARKS:
                continue
            require(not overlaps(a[1], b[1]), f"可点控件重叠 {a[0]} 与 {b[0]}")

    def tap(self, label):
        rows = [r for r in self.rows if r[0] == label and r[2]]
        if label in ROLE_CARDS:
            require(label in ("大肥鱼卡", "小龙女卡") and self.emulator and "切换伙伴" in self.labels,
                    "角色切换仅用于隔离模拟器")
        else:
            require(label in TAPS, "禁止点击 " + label)
        require(len(rows) == 1, "无唯一可点击控件 " + label)
        if label == "关闭":
            require(bool(self.labels & {"陪伴工具", "伙伴快捷操作", "切换伙伴入口", "动作演示", "大肥鱼演示"})
                    and not self.labels & {"小龙女声线", "大肥鱼声线"},
                    "仅可关闭小家菜单、工具菜单或动作演示")
        x, y, r, b = rows[0][1]
        require(min(r-x, b-y) >= 32*self.dp, "目标被裁切 " + label)
        obstacles = self.obstacles()
        for yy in ((y+b)//2, (y*3+b)//4, (y+b*3)//4):
            for xx in ((x+r)//2, (x*3+r)//4, (x+r*3)//4, r-12, x+12):
                if not any(l <= xx <= right and t <= yy <= bottom for l,t,right,bottom in obstacles):
                    print("点击", label, xx, yy, flush=True)
                    self.shell(f"input tap {xx} {yy}")
                    return
        raise SystemExit("目标被遮挡 " + label)

    def step(self, label, title, needs="", **kwargs):
        self.tap(label)
        self.see(title, needs, **kwargs)

    def back(self, title="首页", system=False):
        if system:
            self.focus()
            self.shell("input keyevent KEYCODE_BACK")
        else:
            self.tap("返回")
        self.see("回" + title, HOME if title == "首页" else title + " 返回", heading=None if title == "首页" else title)

    def house(self):
        actor = self.roles_seen.get("actor")
        self.step("小家", "小家菜单", "基地 山城 切换伙伴入口 个人设置 关闭")
        require(self.roles_seen.get("title") == actor, "角色与小家菜单中的伙伴不一致")

    def profile(self):
        self.house()
        self.step("个人设置", "个人设置", "个人设置 返回 版本号 账号与登录", heading="个人设置")

    def scroll(self, label):
        if any(r[0] == label and r[2] and r[1][3]-r[1][1] >= 38*self.dp for r in self.rows):
            return
        require(any(r[0] in ("个人设置", "偏好与授权") and not r[2] for r in self.rows), "只允许滚动设置页")
        obstacles = self.obstacles()
        a, b = int(self.h*.77), int(self.h*.34)
        for x in (self.w//2, self.w//4, 3*self.w//4):
            if not any(overlaps([x-1,b,x+1,a], box) for box in obstacles):
                self.shell(f"input swipe {x} {a} {x} {b} 420")
                time.sleep(.45)
                self.see("滚动到" + label, label + " 返回")
                return
        raise SystemExit("滚动区域被遮挡")

    def voice(self):
        role = self.roles_seen.get("actor")
        page = voice_heading(role)
        self.profile()
        self.scroll("伙伴声音")
        self.step("伙伴声音", page, page + " 返回", heading=page)
        check_voice(self.labels, self.pkg, role)
        self.back("个人设置")
        self.back()

    def settings(self, system=False):
        voice_page = voice_heading(self.roles_seen.get("actor"))
        self.profile()
        for label, page in (("伙伴声音", voice_page), ("语音与隐私", "偏好与授权"), ("悬浮外观", "悬浮外观")):
            self.scroll(label)
            self.step(label, page, page + " 返回", heading=page)
            self.back("个人设置", system)
        self.scroll("语音与隐私")
        self.step("语音与隐私", "嵌套偏好", "偏好与授权 看手机屏幕 返回")
        self.scroll("悬浮外观")
        self.step("悬浮外观", "嵌套外观", "悬浮外观 返回", heading="悬浮外观")
        self.back("偏好与授权", system)
        self.back("个人设置", system)
        if not system:
            for label in ("本机文件", "动作图册"):
                self.scroll(label)
                self.step(label, label, label + " 返回", heading=label)
                self.back("个人设置")
            self.scroll("关于白饭军团")
            require({"使用偏好", "关于白饭军团", "返回"} <= self.labels, "设置底部不完整")
        self.back()

    def systemback(self):
        self.settings(system=True)

    def more(self):
        self.step("更多", "更多", "键盘输入 工作 看手机屏幕 历史记录 陪伴工具 关闭")
        require({"悬浮", "返回悬浮"} & self.labels, "未见悬浮入口")

    def tools(self):
        self.step("陪伴工具", "陪伴工具", "网页聊天 夜间待命 伙伴快捷操作 动作体验 关闭")
        require(len({"显示字幕", "隐藏字幕"} & self.labels) == 1, "字幕开关缺失或重复")

    def menu(self):
        self.more()
        self.step("工作", "电脑工作", "电脑工作 返回", heading="电脑工作")
        self.back()
        self.more()
        self.tools()
        self.step("关闭", "回首页", HOME)

    def tabs(self):
        def selected(label):
            items = [r for r in self.rows if r[2] and r[0] in DESTINATIONS]
            items.sort(key=lambda r: r[1][0])
            require(tuple(r[0] for r in items) == DESTINATIONS, "底部入口不齐或顺序错误")
            require([r[0] for r in items if r[3]] == [label], "底部选中项错误")
            for _, (l, t, r, b), *_ in items:
                require(t > self.h * .65 and min(r-l, b-t) >= 44*self.dp, "底部入口区域异常")
            require("敬请期待" in self.labels and not self.labels.intersection({"伙伴形象", "更多"} | MARKS),
                    "占位页与小家内容未正确切换")

        self.house()
        for label in ("基地", "山城"):
            self.step(label, label, "敬请期待")
            selected(label)
        self.step("小家", "回首页", HOME)
        self.house()
        self.step("山城", "山城", "敬请期待")
        selected("山城")
        self.back(system=True)

    def preview(self):
        fish = self.roles_seen.get("actor") == "大肥鱼"
        self.more()
        self.tools()
        self.tap("动作体验")
        self.check_catalog(fish)
        self.step("关闭", "回首页", HOME)

    def check_catalog(self, fish):
        all_clips = "全部75" if fish else "全部189"
        prefix = "大肥鱼" if fish else ""
        expected = "大肥鱼演示" if fish else "动作演示 音效"
        self.see(prefix+"动作演示", f"{expected} 关闭 场景演示 {all_clips} 下一步 打断 连播")
        if fish:
            require(not self.labels.intersection({"动作演示", "音效", "全部189"}), "大肥鱼误用小龙女素材")
        self.step(all_clips, prefix+"首个动作", "重播待机呼吸", selected=all_clips)
        self.step("下一步", prefix+"第二个动作", "重播东张西望")
        self.step("打断", prefix+"打断动作", "重播被打断", selected="场景演示")

    def fishpreview(self):
        original = self.roles_seen.copy()
        self.profile()
        self.scroll("动作图册")
        self.step("动作图册", "动作图册", "返回 小龙女动作体验 大肥鱼动作体验", heading="动作图册")
        self.tap("大肥鱼动作体验")
        self.check_catalog(True)
        self.step("关闭", "回图册", "返回 小龙女动作体验 大肥鱼动作体验", heading="动作图册")
        self.back("个人设置")
        self.back()
        require(self.roles_seen == original, "预览前后的伙伴不一致")

    def fish(self):
        # Switching companion clears in-memory drafts and history. Only use a
        # disposable, unpaired emulator. On a real phone run fishpreview.
        require(self.emulator, "仅隔离模拟器可以切换伙伴")
        require(not self.shell(f"dumpsys activity services {self.pkg} | grep -E 'ServiceRecord.*PetOverlayService' || true"),
                "悬浮已开启，停止切换")
        require(self.shell("dumpsys media_projection | grep -cE '^[[:space:]]*null[[:space:]]*$'") == "1",
                "已有投影，停止切换")
        require(self.roles_seen.get("actor") == "小龙女", "模拟器初始伙伴应为小龙女")
        try:
            self.choose_actor("小龙女", "大肥鱼")
            # FLAG_SECURE is left on. Check layer visibility and render
            # progression separately, without capturing any screen pixels.
            self.check_animation()
            self.voice()
            self.preview()
        finally:
            self.see("复核当前伙伴")
            if "大肥鱼演示" in self.labels:
                self.step("关闭", "退出演示", HOME)
            elif self.labels & {"陪伴工具", "伙伴快捷操作", "切换伙伴入口"} and "关闭" in self.labels:
                self.step("关闭", "退出菜单", HOME)
            elif "切换伙伴" in self.labels and "返回" in self.labels:
                self.back()
            if "返回" in self.labels and self.labels & {"大肥鱼声线", "小龙女声线"}:
                self.back("个人设置")
            if {"个人设置", "返回"} <= self.labels:
                self.back()
            if self.roles_seen.get("actor") == "大肥鱼":
                self.choose_actor("大肥鱼", "小龙女")
            require(self.roles_seen.get("actor") == "小龙女", "模拟器原角色未恢复")

    def choose_actor(self, old, new):
        self.verify()
        require(self.roles_seen.get("actor") == old and set(HOME.split()) <= self.labels,
                "首页原伙伴不符，停止切换")
        self.house()
        self.step("切换伙伴入口", "检查伙伴", "切换伙伴 小龙女卡 大肥鱼卡 返回", heading="切换伙伴", selected=old+"卡")
        require(sum(r[3] for r in self.rows if r[0] in ROLE_CARDS) == 1, "当前伙伴选择不唯一")
        self.step(new+"卡", "切换到"+new, HOME)
        require(self.roles_seen.get("actor") == new, "切换后伙伴不符")
        self.house()
        self.step("关闭", "回首页", HOME)

    def check_animation(self):
        self.focus()
        activity = self.shell(f"dumpsys activity {self.pkg}/com.keepwork.mobile.MainActivity")
        hierarchy = activity.partition("View Hierarchy:")[2]
        lines = []
        layers = []
        for line in hierarchy.splitlines():
            match = re.match(r"^( +)([.$a-zA-Z0-9_]+)\{\S+ ([VGI])", line)
            if not match:
                continue
            indent, name, flag = match.groups()
            while lines and lines[-1][0] >= len(indent):
                lines.pop()
            path = (lines[-1][1] if lines else "") + "/" + name.split(".")[-1]
            visible = (not lines or lines[-1][2]) and flag == "V"
            lines.append((len(indent), path, visible))
            if path.endswith("/V5Stage/OverlayPetView/PetAnimView/FrameLayout/ImageView"):
                layers.append(visible)
        require(len(layers) == 3 and not layers[0] and layers[2], "未确认动画层替代静态角色")

        def frames():
            raw = self.shell(f"dumpsys gfxinfo {self.pkg} | grep 'Total frames rendered:'")
            counts = re.findall(r"Total frames rendered:\s*(\d+)", raw)
            require(counts, "无法读取帧计数")
            return int(counts[0])

        start = frames()
        time.sleep(1.8)
        self.focus()
        count = frames() - start
        self.result["fishAnimation"] = {"portraitHidden": True, "animatedLayerVisible": True, "frames": count}
        self.save()
        require(count >= 4, "动画显示时未观察到持续绘制")
        print("已显示动画图层，应用绘制帧数", count, flush=True)

    def screen(self):
        self.more()
        self.step("看手机屏幕", "看屏提示")
        if {"让伙伴看手机屏幕？", "选择共享范围", "取消"} <= self.labels:
            require("PhoneScreenActivity" in self.focus(), "共享说明窗口未确认")
        elif self.labels & {"接续电脑对话", "登录后和角色聊天"}:
            self.result["screenGate"] = "需要授权或登录，未进入共享说明"
            print(self.result["screenGate"], flush=True)
        else:
            raise SystemExit("未见共享说明或登录、接续提示")
        self.back(system=True)
        self.verify()

    def roles(self):
        self.house()
        self.step("切换伙伴入口", "切换伙伴", "切换伙伴 角色卡 返回", heading="切换伙伴")
        cards = [r for r in self.rows if r[0] in ROLE_CARDS]
        require(len(cards) == 9 and sum(r[3] for r in cards) == 1, "伙伴卡片或选中状态异常")
        self.back()

    def check_ime(self):
        visible = self.shell('dumpsys input_method | grep -E "mInputShown|isInputViewShown"')
        require(re.search(r"(mInputShown|isInputViewShown)=true", visible)
                and any(r[0] == "输入框" and r[4] for r in self.rows), "输入法或焦点异常")

    def keyboard(self):
        self.more()
        self.step("键盘输入", "文字输入", "输入框 发送 保留草稿并关闭")
        self.check_ime()
        self.step("保留草稿并关闭", "回首页", HOME)

    def history(self):
        self.more()
        self.step("历史记录", "历史记录", "搜索记录 伙伴 电脑 返回", heading="历史记录")
        self.step("电脑", "电脑记录", "电脑 伙伴", selected="电脑")
        self.step("伙伴", "伙伴记录", "电脑 伙伴", selected="伙伴")
        self.step("搜索记录", "记录搜索", "输入框 电脑 伙伴")
        self.check_ime()
        self.step("搜索记录", "关闭搜索", "搜索记录 返回")
        self.back()

    def run(self):
        self.result["sha256"] = hashlib.sha256(self.args.apk.read_bytes()).hexdigest()
        self.verify()
        vendor = self.shell("getprop ro.product.manufacturer")
        self.emulator = getattr(self.args, "emulator", False)
        if self.emulator:
            require(re.fullmatch(r"emulator-\d+", self.args.serial)
                    and self.shell("getprop ro.kernel.qemu") == "1", "未确认本地模拟器")
        else:
            require(vendor.lower() in ("redmi", "xiaomi"), "不是目标品牌")
            require("fish" not in self.args.checks, "真机请使用 fishpreview，不切换伙伴")
        self.w, self.h = map(int, re.findall(r"(\d+)x(\d+)", self.shell("wm size"))[-1])
        density = int(self.shell("wm density").split()[-1])
        self.dp = density/160
        self.result.update(vendor=vendor, model=self.shell("getprop ro.product.model"), width=self.w,
                           height=self.h, density=density)
        alias = self.shell("cmd package query-activities --brief --components -a android.intent.action.MAIN "
                           f"-c android.intent.category.LAUNCHER -p {self.pkg}")
        require(re.fullmatch(re.escape(self.pkg) + r"/com\.keepwork\.mobile\.Launcher[A-Za-z]+", alias),
                "桌面启动入口不存在或不唯一")
        self.result["launcher"] = alias
        self.args.out.parent.mkdir(parents=True, exist_ok=True)
        self.save()
        start = self.shell(f"am start -W -n {self.pkg}/com.keepwork.mobile.MainActivity --ez openCompanionStage true")
        require("Status: ok" in start, "未成功启动首页")
        time.sleep(1)
        self.see("首页", HOME)
        require(not self.labels & {"我的", "动作图册", "陪伴", "聊天"}, "首页仍包含旧导航项")
        for check in self.args.checks:
            getattr(self, check)()
            self.result["passed"].append(check)
            self.save()
            print("PASS", check, flush=True)
        self.verify()
        self.result["status"] = "PASS" if "screenGate" not in self.result else "PARTIAL"
        self.save()
        print(self.result["status"], self.pkg, len(self.result["pages"]), "states", self.result["sha256"], flush=True)
        require(self.result["status"] == "PASS", "部分步骤需要登录或接续授权")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--serial", required=True)
    parser.add_argument("--package", choices=(REGULAR, PERSONAL), required=True)
    parser.add_argument("--apk", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    version_args(parser)
    parser.add_argument("--checks", nargs="+", choices=CHECKS + OPTIONAL, default=CHECKS)
    Regression(parser.parse_args()).run()
