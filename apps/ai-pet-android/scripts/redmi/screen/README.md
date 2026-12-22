# 红米 102 个人语音与看屏回归

从 Keepwork 目录运行。测试目标是白饭 V5 验收 `com.baifan.mobile.v5qa` 0.2.295（102）。临时测试卡是独立应用 `com.baifan.cardcheck102`，使用与目标一致的调试签名。三条合成问题保存在本目录，测试 APK 只包含图卡和测试程序。

## 离线校验和打包

```sh
d=keepworkExtension/apps/ai-pet-android/scripts/redmi/screen
out=work/baifan-102/screen
mkdir -p "$out"
TMPDIR="$PWD/$out" python3 -B "$d/test_offline.py"
bash "$d/build.sh" --compile-only "$out"
bash "$d/build.sh" work/baifan-102/Baifan-0.2.295-102-v5qa.apk "$out"
```

编译依赖主工程已构建的 Android 类。最后一条命令校验正式 APK 包名、版本与签名，输出 `cards.apk`、`cards.label`、`cards.sha256` 和 `target.sha256`。每次打包都会生成带新后缀的测试卡名称。同一批测试保留同一份 APK 和校验文件。

## 真机检查

仅在已授权的红米 XIG03 上运行。确认已解锁，V5 验收已登录、选中元气小龙女并有麦克风权限，Mac 上的个人语音中继、USB 连接和图文网络可用。确认没有正在进行的通话或屏幕共享，环境安静且无私人谈话。用环境变量 `CARD_DEVICE` 指定红米，必要时设置 `CARD_PORT`。先用 `pm path` 核对卡片包原本不存在，再安装。脚本不修改系统音量、权限或配对。

```sh
adb -s "$CARD_DEVICE" shell pm path com.baifan.cardcheck102
adb -s "$CARD_DEVICE" install "$out/cards.apk"
python3 -B "$d/run.py" "$out/trial1" --live --page 0 --count 3
python3 -B "$d/run.py" "$out/trial2" --live --page 1 --count 3
python3 -B "$d/run.py" "$out/trial3" --live --page 2 --count 3
python3 -B "$d/compare.py" "$out/trial1" "$out/trial2" "$out/trial3"
```

每条 `run.py` 命令发起一通正常的个人语音通话。每通单独获得 Android 单应用共享授权，每个目录只能使用一次。默认等待测试人员在系统提示框确认 `A single app` 并点击 `Start`。已明确授权自动操作时可加 `--pick-cards`，只在单应用已选中时确认。禁止选择整屏。

系统选择器可能将同一应用列在最近任务和全部应用两处。初始测试卡任务退出时会移除自己，并在清单中排除最近任务。系统选择器必须包含当前测试 APK 内的完整名称 `Baifan Cards 102-xxxxxxxx`。父控件和子标签共享一个点击目标时计为一项，两个独立目标仍会中止。点击前连续两次检查同一控件，之后核对共享状态、前台包名和页码再开麦。卡片失去前台、录音设备不符、异常话语或超时会触发停机。

每通可用 `--count 1` 至 `--count 5`，默认 3。首问固定为 1.wav，追问依次用 2.wav、3.wav，第四和第五问分别重复 2.wav、3.wav。图卡由 `--page` 选定起始页，随后依次循环红圆 583、蓝三角 926、绿方形 741。追问前换页并等待约 1.4 秒。多个首问必须来自独立通话。

Mac 使用 `afplay -v 0.40` 外放经过散列校验的原始问题。红米走真实内置麦克风、个人语音服务、图文接口和 AudioTrack。语音和图卡经应用正常网络路径发送，可能产生费用和应用内对话历史。测试进程在内存中临时隔离既有会话与电脑工具，检查开始时无历史和电脑工具，结束时恢复原标记。测试不保存录音、截图、字幕或登录数据。已知测试问句的识别差异只输出固定数字标记，`page`、`night`、`liquid` 分别对应换页、换夜、换液，`screen` 表示出现屏字。未匹配模板时不输出这些标记。

## 判定和清理

- `result.json` 中 `verified`、`stopped`、`system_idle` 需全部为真。逐问核对提示音、页码、颜色、图形、三位数字、上行帧、图文 HTTP 200 和手机播放头推进。语音直读事件只用于分析耗时，原有正确性和顺序要求保留。
- 首问取首次 capture-signal，换页追问取本轮首个 screen-signal，均须在对应外放命令启动后 500 毫秒内。加上已知问题的有效声音时长估计问完时刻。终点为 Android 播放头首次推进。中位数只统计成功轮次，失败和超过时限的轮次单列。至少三通独立首问和三次换页追问全部正确、每次严格低于 2000 毫秒且所有通话正常退出时，`stable_under_2s` 才为真。
- 回放已经保存的 101 记录可执行 `python3 -B "$d/compare.py" work/baifan-101/screen/trial1`。101 的第二问按原页码选择音频，历史试验不计入 102 达标结果。
- 结束后确认通话和共享均已停止。若 USB 断开或出现紧急停止，请在手机上再次确认。核对设备、包名和校验值后只卸载本次临时安装的卡片应用，保留 V5 验收版及其配对。
