# 红米 101 个人语音与看屏回归

从 Keepwork 目录运行。应用是 `com.baifan.mobile.v5qa` 0.2.294（101），卡片应用是独立的 `com.baifan.cardcheck101`。测试只适用于已经配对的红米 XIG03。测试源码、三条合成问句均在此目录。测试 APK 只含三张图卡和同签名的测试程序，不含录音或发布代码改动。

## 离线校验和打包

先构建个人语音版。下面的脚本使用本机 Android 调试工具链和相同的调试签名。它会校验主 APK 的包名、版本和签名，将两份校验值写到测试输出目录。只想试编译测试程序时，可用 `--compile-only` 替换 APK 路径。

```sh
d=keepworkExtension/apps/ai-pet-android/scripts/redmi/screen
out=work/baifan-101/screen
python3 -B "$d/test_offline.py"
bash "$d/build.sh" work/baifan-101/Baifan-0.2.294-101-v5qa.apk "$out"
```

## 一通真实通话

先确认红米已解锁，V5 验收应用已登录、选中元气小龙女，麦克风授权、Mac 个人语音中继、USB 连接及图文网络可用。确保没有进行中的通话和屏幕共享，现场安静、无私人谈话。用 `CARD_DEVICE` 指定已授权红米的序列号。安装卡片前先用 `pm path` 确认该测试包原先不存在。不清空手机数据，不调整音量，不授予麦克风权限。

```sh
adb -s "$CARD_DEVICE" shell pm path com.baifan.cardcheck101
adb -s "$CARD_DEVICE" install "$out/cards.apk"
python3 -B "$d/run.py" "$out/trial1" --live --page 1 --count 2
python3 -B "$d/compare.py" "$out/trial1"
```

默认等待测试人员在 Android 系统对话框确认 `A single app` 并点 `Start`。不要点其他选项。程序只会在系统单应用选择器中点唯一的 `Baifan Cards 101`。已明确允许自动操作的测试可增加 `--pick-cards`，仅在单应用已选定时点系统开始。出现整屏选项、应用不唯一、卡片失去可见性或配对不符时测试中止。每次使用新的试验目录，最多两次提问，不自动重试。

Mac 用 `afplay -v 0.40` 外放经散列核对的合成问题，红米走真实内置麦克风、个人语音服务、图文接口和 AudioTrack。语音与图卡会通过应用正常网络路径发送，可能产生服务费用和应用内对话记录。测试进程暂时使用应用的会话过期标记隔离既有上下文和电脑工具，检查起始历史为空、未连接电脑工具，挂断时恢复内存标记。程序不保存音频、屏幕、字幕和登录信息。测试不会启动或更换中继。

## 判断结果和清理

- 首问读蓝三角 926，换页追问读绿方形 741。换用 `--page 0` 可测红圆 583。逐问核对颜色、形状、三位数字、HTTP 返回、上行帧、播放头推进和事件顺序。
- `result.json` 中 `verified`、`stopped`、`system_idle` 都为真时整通通过。若只有第一问通过，汇总会保留第二问的失败原因。问题结束到开始播放的时间用录音起点加已知合成问题有效时长估计。只计算可匹配的题目。
- 超时、异常话语或失去前台会触发手机守护。主机再检查应用服务和系统共享状态，必要时停止本次测试进程。若 USB 断开或出现紧急停止，应在手机上再次确认通话和共享已结束。
- 测试后核对设备、包名和校验值，仅卸载本次临时安装的卡片应用，保留 V5 验收版及其配对。
