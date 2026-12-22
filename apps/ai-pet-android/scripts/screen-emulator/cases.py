"""Spoken prompts and expected readings for the synthetic cards."""
CARDS = {"A": "红色圆形，472。", "B": "蓝色三角形，835。", "C": "绿色正方形，619。", "D": "紫色菱形，253。"}
WORDS = [
    ("请看我现在的手机屏幕，直接说出图形", "请看我现在的手机屏幕，直接说出图形的颜色",
     "请看我现在的手机屏幕，直接说出图形的颜色、形状和三位数字。"),
    ("我换页了，请重新看手机屏幕，只说颜色", "我换页了，请重新看手机屏幕，只说颜色、形状",
     "我换页了，请重新看手机屏幕，只说颜色、形状和数字。"),
    ("再看一次我现在的屏幕，告诉我图形", "再看一次我现在的屏幕，告诉我图形颜色形状",
     "再看一次我现在的屏幕，告诉我图形颜色形状和号码。"),
]
# The usual prefix is tested above. Here a short non-actionable draft arrives first.
PREFIXES = ("我换页面了", "我换夜了", "我换一页了", "我已经翻页了", "我唤叶了")
SCENARIOS = ("latency", "normal", "variants", "changes", "interrupt", "stop", "privacy")


def variants():
    for index, prefix in enumerate(PREFIXES):
        words = tuple(text.replace("我换页了", prefix) for text in WORDS[1])
        if index == 4:
            words = tuple(text.replace("只说", "知说") for text in words)
        if index == 1:
            words = tuple(text.replace("只说", "之说") for text in words)
        yield prefix, words
