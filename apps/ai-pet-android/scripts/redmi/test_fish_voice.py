"""Offline voice-page checks. No ADB, account or real speaker ID required."""
import unittest
from xml.etree import ElementTree as ET

import ui


def labels(package, *texts):
    tree = ET.Element("hierarchy")
    for text in texts:
        ET.SubElement(tree, "node", package=package, text=text, bounds="[0,0][20,20]")
    return {row[0] for row in ui.controls(ET.tostring(tree, encoding="unicode"), package, "")}


class VoicePageTest(unittest.TestCase):
    def test_fish(self):
        self.assertEqual(ui.voice_heading("大肥鱼"), "大肥鱼声线")
        self.assertFalse(ui.FISH_VOICE & ui.TAPS)
        for package, options in (
            (ui.REGULAR, ["当前声线 · Vivi"]),
            (ui.PERSONAL, ["当前声线 · Vivi", "绑定专属音色 ID"]),
            (ui.PERSONAL, ["当前声线 · 大肥鱼专属音色", "更换专属音色 ID", "恢复 Vivi"]),
        ):
            with self.subTest(package=package, options=options):
                seen = labels(package, "大肥鱼声线", *options, "当前声线 · S_OfflineTest", "S_OfflineTest")
                self.assertEqual(seen, {"大肥鱼声线", *options})
                ui.check_voice(seen, package, "大肥鱼")
                for bad in ("动画原声", "元气试听", "切换到小龙女", "使用专属音色 ID"):
                    with self.assertRaises(SystemExit):
                        ui.check_voice(seen | labels(package, bad), package, "大肥鱼")

    def test_mixed_or_incomplete(self):
        for package, options in (
            (ui.REGULAR, ["当前声线 · Vivi", "绑定专属音色 ID"]),
            (ui.REGULAR, ["当前声线 · 大肥鱼专属音色", "更换专属音色 ID", "恢复 Vivi"]),
            (ui.PERSONAL, ["当前声线 · Vivi"]),
            (ui.PERSONAL, ["当前声线 · 大肥鱼专属音色", "更换专属音色 ID"]),
            (ui.PERSONAL, ["当前声线 · Vivi", "绑定专属音色 ID", "恢复 Vivi"]),
        ):
            with self.subTest(package=package, options=options), self.assertRaises(SystemExit):
                ui.check_voice(labels(package, *options), package, "大肥鱼")

    def test_non_fish(self):
        self.assertEqual(ui.voice_heading("小龙女"), "小龙女声线")
        ui.check_voice(labels(ui.REGULAR, "豆包试听"), ui.REGULAR, "小龙女")
        ui.check_voice(labels(ui.PERSONAL, "当前声线 · 元气小龙女", "已配对 · 离线", "元气试听", "联网试听"),
                       ui.PERSONAL, "小龙女")
        for package in (ui.REGULAR, ui.PERSONAL):
            ui.check_voice({"切换到小龙女"}, package, None)
            with self.assertRaises(SystemExit):
                ui.check_voice({"豆包试听", "绑定专属音色 ID"}, package, "小龙女")


if __name__ == "__main__":
    unittest.main()
