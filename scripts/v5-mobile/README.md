# V5 双端离线验收

以下命令从产品仓库根目录运行。需要 Python 3、Node 22+、JDK 17、Android 35 平台 jar 与 macOS Swift 6，使用仓库已有工具链即可。测试目录应是独占的可写目录。

```sh
REPO=.
OUT="$(mktemp -d)"
python3 scripts/v5-mobile/verify.py
python3 -B scripts/v5-mobile/test_verify.py
python3 scripts/v5-mobile/verify.py --pending > "$OUT/pending.csv"
python3 scripts/v5-mobile/native.py "$REPO" "$OUT" "$OUT/native-inputs.json"
sh scripts/v5-mobile/baseline.sh "$REPO" "$OUT"
```

基线脚本包含 iOS 本机编辑的保存冲突回归，可用 `bash apps/ai-pet-ios/scripts/check-workspace-save.sh` 单独复测。安装完整 Xcode 和对应运行时后，按 [隔离模拟器说明](../../apps/ai-pet-ios/UITests/README.md) 运行八条界面测试。Android 构建成功后执行 `sh apps/ai-pet-android/scripts/check-companion-session.sh`，用实际编译产物验证目标隔离、迟到回执、听写中断和草稿保留。

各命令独立保留退出码，CI 应汇总失败。可给 verify.py 加 --design 指向含 screens 和 实施计划 的 V5 设计目录，检查原表、场景标题、原型 ID 与资源路径。matrix.csv 是冻结的原表，链接以原设计实施计划目录为基准。--pending 生成按平台分开的新表，勿覆盖已填写的证据。

## 用例与采集

- scripts/v5-mobile/fixtures/scenarios.json 每条独立复位。scene 对应原型 ID。given.platform 为空时两端均适用。按 steps 顺序派发 event，冒号后为参数，必须拒绝未知事件。每步只投影 expect 指定的观测字段。检查点均为合成数据，不含账号凭据。程序不会启动 App 或连接服务。
- 事件名区分浏览、显式确认、回包、撤权和用户再次点击。A、B、C 表示独立稳定目标，dA、bA 分别为该目标草稿和最近气泡的替身。B1、C2 为不同选择代次。r1 是原请求，s1 是正式会话。计数器从 given 准备完毕后累计，含销毁、重连前的操作。starts 指新发起的启动，captures 指新增采集，uploads 指外发音频，writes 指新增业务写请求，commits 指切换提交。恢复测试用外置计数器，记录瞬时启动和撤销。不要只采集最后状态。
- 尺寸单位为 dp 或 pt，正整数输入按设计逻辑尺寸。实际采样先按密度把预期边长换成物理像素并按系统规则取整，核对后再输出逻辑值。iconBoxes 和 hitBoxes 按按钮顺序记录宽高，typing 不计文本区。side 是角色停靠侧，panel 是列表实际方位。fallback 表示可读的全屏选择或 Sheet。宽 360 配 200 仅剩 130，按计划建议的 136 阈值回退。顶部按下测试要记录实际变换后边界，布局常量不足以证明。
- targets.tsv 第一行为基准 A，按登录、配对、工作区比较接续授权键，再按角色、后端、引擎账号比较绑定键。键相同仍要按会话隔离草稿和回执。receipts.tsv 逐行从待查 r1、原稿 d1 开始。Android 测待查与清稿，Swift 测确认判定。双端均不以本表证明网络不会重发。
- 执行器可以用稳定测试 ID 映射事件，注入离线中继、假时钟、权限响应与登录代次。先有实测再填写 observed。校验器仅比对采集结果的结构与值，不能核实来源。勿上传原始私人文本、凭据、路径、截图或设备标识。

观测格式如下，仅示意单步。完整文件必须包含本平台所有适用 ID、所有步骤和严格类型的投影，不能直接用夹具文件冒充观测。source 可取 offline、simulator、device，build 填脱敏构建编号。

```json
{"platform":"android","build":"example","source":"offline","cases":{"micAccess.oneTap":[{"event":"tapMic","observed":{"starts":1,"micRequests":0}}]}}
```

```sh
python3 scripts/v5-mobile/verify.py --platform android --observations android.json
python3 scripts/v5-mobile/verify.py --platform ios --observations ios.json
```

## 证据边界

test_verify.py 的合成正例与破坏性变体只验证校验器。native.py 用当前 Java 和 Swift 源码执行独立测试，编译时 Android 资源 ID 与 BuildConfig 仅用占位，Swift 直接编译 AIPetCore 与现有 checks。两个 .in 文件仅在临时目录拼入原 Activity 回调与继续判断、iOS requireLogin 和 startVoice 到权限检查结束的原文。平台 API 和宿主依赖为替身，代码变形时须重新检查提取边界。未运行完整宿主、WebView、系统授权、VoiceSessionService 或音频引擎。未覆盖的步骤仍要逐端记录实测。

保留旧入口和 V5 开关两种配置，额外核查升级、回退与新旧中继。设备录制按实施计划限制执行。A/B 按相同语音底层、设备、网络、目标和登录态分冷启、应用内、暖悬浮、其他应用上四组，每版本每组至少 30 次，首次授权另记。分别记录可见反馈、缓存列表、舞台可用、采集、就绪、上行、识别、可听回答及失败。建议反馈 P95 ≤100 ms、列表 ≤150 ms，首帧或首包 P95 恶化超过 10% 复查。串话、误选、无意录音和重复写入均要求为零。
