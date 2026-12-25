"""Window and input checks on the isolated API 35 display, in physical pixels."""
import re
import time

PET = "白饭军团 AI 桌宠"
SHARING_PX = 200
DOCK = "白饭军团 · 语音与目标"
PANEL = "白饭军团 · 通话与画面共享"
TOOLS = "语音工具栏"
POPUP = "白饭军团 · 对话"
TITLES = (PET, DOCK, PANEL, TOOLS, POPUP, "白饭军团面板")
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
            # Lab explicitly pins the dual entry to verify that projection hides it
            # and that stopping projection restores it. No invisible mic window.
            want = {PET, DOCK} if expected is None else expected
            ready = (frames.keys() == touches.keys() == want
                     and all(touches[k] == [frames[k]] for k in want)
                     and (expected is None or size(frames[PET]) == (SHARING_PX, SHARING_PX)))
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
        assert min(size(self.original)) > SHARING_PX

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
            assert self.expect("Landscape controls", {PET, PANEL}) == avatar
            self.shell(f"input tap {x} {y}")
            self.expect("Landscape dismissed", {PET})
        finally:
            orient(previous, 720, 1280)

    def sharing(self, calling):
        stage = "In call" if calling else "Before call"
        x, y = center(self.expect(stage, {PET}))
        if not calling:
            # Start at whichever edge the avatar occupies and drag to the opposite side.
            margin = SHARING_PX // 2 + 30
            target = margin if x >= 360 else 720 - margin
            self.shell(f"input swipe {x} {y} {target} {y} 340")
            x, y = center(self.expect("Dragged", {PET}, moved_from=x))
        self.shell(f"input tap {x} {y}")
        controls = {PET, PANEL}
        shown = self.expect(stage + " controls", controls)
        assert center(shown) == (x, y), "avatar moved on tap"
        width, height = size(self.windows()[PANEL])
        # 48dp square buttons plus 3dp padding on each side, in one row.
        assert abs(width - height * ((3 if calling else 2) + .125)) <= 3
        if calling:
            self.shell(f"input tap {x} {y}")
            self.expect("Dismissed by tap", {PET}, timeout=3)
        else:
            time.sleep(4)
            self.expect("Controls still available", controls, timeout=1)
            self.expect("Auto-hidden", {PET}, timeout=12)

    def tap_call_action(self, index):
        # Tests are restricted to the isolated display and simulated audio.
        assert index in (0, 1, 2)
        x, y = center(self.expect("Before voice action", {PET}))
        self.shell(f"input tap {x} {y}")
        self.expect("Voice controls", {PET, PANEL})
        box = self.touches()[PANEL][0]
        width, height = size(box)
        assert abs(width - height * 3.125) <= 3
        x, y = center(box)
        self.shell(f"input tap {x + (index - 1) * height} {y}")

    def dismiss_controls(self):
        x, y = center(self.expect("Controls still open", {PET, PANEL}))
        self.shell(f"input tap {x} {y}")
        self.expect("Dismissed", {PET})

    def cancel_end(self):
        # The right square must ask first. Touch the pet to dismiss the sheet.
        self.tap_call_action(2)
        x, y = center(self.expect("End confirmation", {PET, TOOLS, POPUP}))
        self.shell(f"input tap {x} {y}")
        self.dismiss_controls()

    def restored(self):
        restored = self.expect("Stopped sharing")
        assert restored == self.original, (self.original, restored)
