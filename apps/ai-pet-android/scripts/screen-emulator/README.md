# Android 15 个人语音和看屏离线验收

从与本次正式打包相同的安卓工程执行。先由项目的 `scripts/build-baifan.sh` 完成两个包的统一构建与验签。确保本地已有 Android 35 默认 arm64 系统镜像、JDK、Gradle 离线缓存、`tools/personal-voice/.venv` 和 OpenSSL。以下路径以主工作区的 102 版为例，其他工作树可直接设置绝对路径。输出目录应在 Git 工程外，末两级为 `baifan-版本码/emulator`。

```bash
out=../../../work/baifan-102/emulator
bash scripts/screen-emulator/check.sh "$out" prepare
bash scripts/screen-emulator/check.sh "$out" boot
bash scripts/screen-emulator/check.sh "$out" build
bash scripts/screen-emulator/check.sh "$out" run
bash scripts/screen-emulator/check.sh "$out" verify
bash scripts/screen-emulator/check.sh "$out" close
```

`run` 后可跟一个或多个场景名。每次运行新建结果目录，复测同名场景前先移动旧目录。中途退出时也要执行 `close`，它只关闭本轮模拟器与私有 ADB 服务。测试时不接入任何实体手机、真实账号、配对数据或外部语音与图文服务。

在支持稀疏文件的 Mac 上，也可用 `BAIFAN_SPARSE_AVD=1 bash scripts/screen-emulator/check.sh "$out" boot` 启动。Android SDK 会在本次新建的模拟器目录内初始化按实际写入分配空间的数据镜像。仍需为系统启动、应用安装和测试保留可用空间。

单独检查共享时的悬浮窗，可在 `build` 之后运行 `bash scripts/screen-emulator/check.sh "$out" overlay`，结束时照常运行 `close`。该项先取消一次授权，再用系统选择器共享图卡。开麦前后、静音和横竖屏切换时，检查角色窗口和触摸范围均为 200 × 200 物理像素。验证拖动、临时展开与自动收起。依次点脚边独立方块后取消，点麦克风静音和恢复，再点屏幕内的方块只停共享，核对布局复原和语音接续。结果独立写入 `版本码-controlled-overlay/run.log`。

单独检查伙伴历史和 Mac 归档，准备 Node.js 20 以上，在 `build` 后运行 `bash scripts/screen-emulator/check.sh "$out" archive`，最后运行 `close`。仅在隔离模拟器输入合成字幕，通过临时配对和本地 TLS 连接生产归档模块，写入临时目录。验证旧预览迁移、超过 100 条的记录、重启后搜索、角色隔离、清除、授权前后范围、丢失回执后重试和去重。结果位于 `版本码-controlled-archive/run.log`。

## 测试范围

| 场景 | 核查内容 |
| --- | --- |
| latency | 连续四页，递进字幕后的预读、逐轮换页、并行录音、仅直读播放一次 |
| normal | 仅最终字幕，直读无首包后回退实时回复 |
| variants | 首句间隔 750 毫秒，五组换页说法，含“我唤叶了”和“知说”“之说” |
| changes | 预读和普通看屏中途换页的本地复核、改口、单条字幕、非视觉或敏感问题、静音取消 |
| interrupt | 直读播放时新一轮提问，旧回复继续到达，新一轮仍可上行并回答新卡片 |
| stop | 直读播放时停止共享，延迟回复不得出声，随后同一连接继续普通语音 |
| privacy | 目标应用不可见、静音、暂停、恢复和停止共享后的读图边界 |

## 判定依据

- 独立包名、临时签名、测试声线和本地证书。比对正式包签名、主 Java 文件清单和 ARM64 原生库，保留正式工程语音服务、原生状态机及屏幕服务。用构建目录中的 `VoiceTicketHttp` 测试实现将图文地址限定到本地图卡识别器。
- 使用系统单应用选择器共享 Baifan Cards。读取原生截屏产生的 JPEG，在内存识别颜色、图形和七段数字。图像与 PCM 不写入验收记录。
- 以本地 TLS 运行工程的个人语音中继，模拟上游识别字幕及回放 PCM。图文处理延时 1200 毫秒，工具调用延后 400 毫秒。正常直读首包延后 250 毫秒，实时回复在收到工具结果后延后 850 毫秒。真实设备的识别质量、网络时延和扬声器音量需要单独验收。
- 以 Android 写入和播放头实际推进为准，检查读图与播放期间的录音包、字幕、工具结果和重复播放。首包时间来自模拟上游，播放时间来自 Android 设备，不跨时钟相减。
- `result.json` 为汇总，各场景的 `run.log`、`android.log` 与 `telemetry.json` 保留检测点，`closed.log` 记录专属实例退出情况。临时证书、配对数据库、调试签名和 AVD 不应外发。
