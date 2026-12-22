"""Window and input checks on the isolated API 35 display, in physical pixels."""
import re
import time

PET = "白饭军团 AI 桌宠"
DOCK = "白饭军团 · 语音与目标"
PANEL = "白饭军团 · 通话与画面共享"
TOOLS = "语音工具栏"
TITLES = (PET, DOCK, PANEL, TOOLS, "白饭军团 · 对话", "白饭军团面板")
RECT = r"\[(-?\d+),\s*(-?\d+)\]\[(-?\d+),\s*(-?\d+)\]"


def size(box):
    left, top, right, bottom = box
    return right - left, bottom - top


def center(box):
    left, top, right, bottom = box
    return (left + right) // 2, (top + bottom) // 2


class Overlay:
    def __init__(self, shell, package, note):
        self.shell, self.package, self.note = shell, package, note
        self.rotated = False

    def windows(self):
        # Accessibility dumps can omit non-focusable overlays.
        frames = {}
        for part in re.split(r"Window #\d+ Window\{", self.shell("dumpsys window -a"))[1:]:
            if "isVisible=true" not in part or "mHasSurface=true" not in part:
                continue
            title = next((t for t in TITLES if t + "}" in part.splitlines()[0]), None)
            if title:
                rect = re.search(r"\bframe=" + RECT, part)
                assert rect and title not in frames, title
                frames[title] = tuple(map(int, rect.groups()))
        return frames

    def touches(self):
        # Include unknown input windows from this process to catch invisible interceptors.
        result = {}
        for row in self.shell("dumpsys input | grep touchableRegion").splitlines():
            if not re.search(r"\bownerPid=" + self.pid + r"\b", row):
                continue
            if re.search(r"NOT_VISIBLE|NOT_TOUCHABLE|NO_INPUT_CHANNEL|visible=false|displayId=[1-9]", row):
                continue
            title = next((t for t in TITLES if t in row), "unknown")
            boxes = re.findall(RECT, row.partition("touchableRegion=")[2])
            for box in boxes:
                left, top, right, bottom = map(int, box)
                # InputDispatcher uses the 720x1280 display's natural coordinates.
                # Convert ROTATION_90 to the same logical space as WindowManager and input tap.
                if self.rotated:
                    left, top, right, bottom = top, 720 - right, bottom, 720 - left
                result.setdefault(title, []).append((left, top, right, bottom))
        return result

    def expect(self, label, expected=None, timeout=8, moved_from=None):
        until = time.monotonic() + timeout
        while True:
            frames, touches = self.windows(), self.touches()
            if expected is None:
                ready = all(k in frames and k in touches for k in (PET, DOCK))
            else:
                ready = (frames.keys() == touches.keys() == expected
                         and size(frames[PET]) == (100, 100)
                         and touches[PET] == [frames[PET]])
            if ready and (moved_from is None or abs(center(frames[PET])[0] - moved_from) > 200):
                self.note(label, "windows", frames, "touches", touches)
                return frames[PET]
            if time.monotonic() >= until:
                raise AssertionError((label, frames, touches))
            time.sleep(.2)

    def baseline(self):
        self.pid = self.shell("pidof " + self.package)
        assert self.pid.isdigit()
        self.original = self.expect("Before projection")
        assert min(size(self.original)) > 100

    def rotate(self):
        previous = self.shell("wm user-rotation")
        assert previous in ("free", "lock 0"), previous

        def orient(setting, width, height):
            self.shell("wm user-rotation " + setting)
            deadline = time.monotonic() + 8
            while f"cur={width}x{height}" not in self.shell("dumpsys window displays"):
                assert time.monotonic() < deadline, setting
                time.sleep(.2)
            time.sleep(.6)
            self.rotated = setting == "lock 1"
            return self.expect(f"{width}x{height}", {PET})

        try:
            avatar = orient("lock 1", 1280, 720)
            x, y = center(avatar)
            self.shell(f"input tap {x} {y}")
            assert self.expect("Landscape controls", {PET, TOOLS, "白饭军团 · 对话"}) == avatar
            self.shell(f"input tap {x} {y}")
            self.expect("Landscape dismissed", {PET})
        finally:
            orient(previous, 720, 1280)

    def sharing(self, calling):
        stage = "In call" if calling else "Before call"
        x, y = center(self.expect(stage, {PET}))
        if not calling:
            # Start at whichever edge the avatar occupies and drag to the opposite side.
            target = 80 if x >= 360 else 640
            self.shell(f"input swipe {x} {y} {target} {y} 340")
            x, y = center(self.expect("Dragged", {PET}, moved_from=x))
        self.shell(f"input tap {x} {y}")
        # Before the mic starts, the explicit controls include a short sharing status.
        controls = {PET, PANEL} if calling else {PET, PANEL, TOOLS, "白饭军团 · 对话"}
        shown = self.expect(stage + " controls", controls)
        assert center(shown) == (x, y), "avatar moved on tap"
        if calling:
            self.shell(f"input tap {x} {y}")
            self.expect("Dismissed by tap", {PET}, timeout=3)
        else:
            time.sleep(4)
            self.expect("Controls still available", controls, timeout=1)
            self.expect("Auto-hidden", {PET}, timeout=12)

    def stop_by_tap(self):
        x, y = center(self.expect("Before stopping", {PET}))
        self.shell(f"input tap {x} {y}")
        self.expect("Stop controls", {PET, PANEL})
        left, top, right, bottom = self.touches()[PANEL][0]
        # Middle button of the second row of the fixed, portrait test panel.
        x, y = left + round((right-left)*.61), top + round((bottom-top)*.7)
        self.shell(f"input tap {x} {y}")

    def restored(self):
        restored = self.expect("Stopped sharing")
        # A live call can reserve vertical space. The temporary drag must not change sides.
        assert size(restored) == size(self.original) and restored[0] == self.original[0], (self.original, restored)
