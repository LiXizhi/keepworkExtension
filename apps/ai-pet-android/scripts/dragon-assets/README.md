# Android 离线动作包

## 小龙女

动作画面来自已有的 Feiyu 视频，对应角色 `gpt`。`build.py` 只读本地已完成的 WebM 和动作目录，无网络请求，不生成新人物、不取用参考立绘。应用随包提供 [189 个 WebP](../../cloud/src/main/assets/dragon/)、[189 条同名 MP3](../../cloud/src/main/assets/dragon-sound/) 和 [Android 展示目录](../../cloud/src/main/assets/dragon-catalog.tsv)。[转换清单](pack.tsv) 记录源 ID、原中文名、源分组、裁切框（左、上、边长，原画布像素）、输出边长、帧数、时长、体积和输出及输入文件的 SHA-256，供开发复核。手机上的展示名和排序由展示目录单独控制。

## 复核已提交的包

在本目录运行。只需 Python 3，核对每段的长度和哈希、总量、角色可见目录与素材集是否一致。无需源素材，校验阶段不重新编码。

```sh
python3 build.py --verify
```

## 从本地源重新转换

本次环境为 macOS、FFmpeg 9.1（含 libvpx-vp9）、libwebp 1.6.0（含 mux、demux）、C11 编译器。指定已有的 `Feiyu/productions/ai-pets-200` 路径，目录中应包含 `characters/gpt/actions.json` 和 `runs/gpt/webm/`。有源质检文件时会核对 `runs/gpt/qc/<id>.json` 的哈希。下列示例在临时目录重建并与当前包对照。

```sh
out=$(mktemp -d)
python3 build.py --source "$FEIYU_ROOT/productions/ai-pets-200" \
    --libwebp "$(brew --prefix webp)" --out "$out/dragon" --manifest "$out/pack.tsv"
python3 build.py --verify --out "$out/dragon"
```

省略 `--out` 和 `--manifest` 会更新当前应用资产与清单。FFmpeg 与 libwebp 版本变化可能改变编码字节，先在临时目录比较。系统已经能直接解析 webp 头文件和库时，可省略 `--libwebp`。

## 筛选及验证

- 原计划 200 项，实有 192 个 WebM。缺 `roll_dumpling`、`embarrassed_hide`、`fold_cloth`、`hula_hands`、`flip_pancake`、`stir_cup`、`cut_cake`、`flamenco`。剔除 `work_sort` 的棕色底块和 `summon`、`reason_retrace` 的多余人物。`calendar_flip` 在取景时排除左侧孤立蝴蝶，避免人物不必要地缩小。
- 单个视频统一裁切，通常以高度 85%、脚底 93% 为目标，为宽动作保留额外空间。使用预乘透明重采样。37 个常用动作 192 × 192，其余 152 个 176 × 176，每秒 12 帧，透明背景。循环和打断由调用端控制。
- 2026-12-18 完整复建通过。189 段共 45,094,968 字节（43.01 MiB），34 段 3 秒，155 段 5.083 秒，所有输出哈希与手机打包源一致。转换时复解码 10,679 帧，检查时间递增、四边全透明、主体不透明像素、背景透明像素、整段轮廓发生变化。另抽看每段进度约 10%、50%、90% 处的画面。该项检查不证明所有动作首尾无缝，也不替代手机上的语义和播放测试。

## 小龙女动作声音（Android 87 版起）

[声音清单](sound-cues.tsv)按动作目录排列。每个动作都需要一条小龙女人声。155 条「说话」直接使用 `line` 作为台词。34 条「出声」用 `line` 说明表演，`tts` 提供实际音节和提示，例如犯困打哈欠、睡着打小呼噜。三列时间均为毫秒。合成采用 [ElevenLabs 语音合成](https://elevenlabs.io/docs/api-reference/text-to-speech/convert) 的同一 Tangcuyu Naixiong Chibi 声音和 `eleven_v4` 模型，统一语种、稳定性和默认种子。不再剪入视频原声。没有上传视频或克隆音色。

[制作记录](sound-tracks.tsv)逐条保存语音缓存名、源文件和成品的 SHA-256、人声开始时间和时长。混音保留自然语速和音高。待机呼吸、打哈欠、睡着等 12 个动作仅用这个音色，详见 `mix.py` 的 `VOICE_ONLY`。其他动作保留低音量的 [ElevenLabs 拟音](https://elevenlabs.io/docs/api-reference/text-to-sound-effects/convert)。若人声过长，会先尝试提前起播，仍然放不下就报错并要求缩短台词。手机从 `assets/dragon-sound/<id>.mp3` 读取最终成品，不需要在设备上合成。

以下命令从本目录执行，需要 Python 3 和 FFmpeg。只检查清单与已有成品时不访问网络。最后一条还会核对 APK 内每个 MP3 与 WebP，并确保每条 MP3 可通过文件描述符播放。

```sh
python3 -B sound.py
python3 -B check_sound.py
python3 -B check_sound.py "$APK"
```

重制时将 `CACHE` 设为仓库外的音轨缓存目录。只混音不需要密钥。仅在要合成新素材时配置 `ELEVENLABS_API_KEY`，前两条按缺失的音轨调用计费接口。指定 `--only sleep` 可单独试音，单条混音应写到独立的测试报告，避免覆盖整份记录。提示、模型、音色、种子等参数均参与缓存键计算。

```sh
python3 -B sound.py --cache "$CACHE" --generate tts
python3 -B sound.py --cache "$CACHE" --generate sfx
python3 -B mix.py --cache "$CACHE" --report sound-tracks.tsv
python3 -B check_sound.py
```

重新合成可能得到不同的音频。核对制作记录后，试听每条更新的人声及连播时的音量，特别注意气声是否和拟音重叠。发布时不要打包原始缓存、密钥或参考视频。

## 90 版的播放与验收

白饭 V5 验收版 0.2.283（90）的动作体验页、实际陪伴和悬浮桌宠共用这套素材。90 版沿用 89 版的实时语音与任务朗读设置，切换通话音色不会改变 MP3。日常动作声音在「我的 → 小龙女声线」设置，默认「低频」。体验页的「音效」独立保存，首次默认关闭。

普通文字只按用户原话选择动作，少数明确的短句允许发声。主动点播使用「表演」加展示目录中的准确动作名，例如「表演折纸飞机」。修改中文名时需同步更新点播示例和测试。手势拖动只在松手时尝试发声。空闲至少 90 秒且距上次动作声至少 180 秒，才可能播放非语言人声。更多频率、时段和避让规则见[场景方案](../../../../docs/baifan-dragon-motion.md)。

在 Android 项目目录运行以下离线检查。

```sh
sh scripts/check-dragon-motion.sh
sh scripts/check-dragon-stage.sh
sh scripts/check-dragon-sound.sh
sh scripts/check-voice-arbiter.sh
sh scripts/check-v5-overlay.sh
```

动作测试按主题、状态、任务结果和手势核对 189 个动作的覆盖，另外检查时段、重复和静止效果。声音测试使用实际的 `DragonSound`、`DragonLive`、`DragonCuePolicy`、`VoiceArbiter` 和模拟的 Android 服务，核对 24 小时的发声规则、跨界面间隔、外部音乐与中途取消。[DragonPlaybackTest](DragonPlaybackTest.java) 在实际会话时间线中逐一提交 189 个名称，验证首帧关联的音轨路径，并按素材时长分别模拟白天和夜间的半小时待机。语音测试检查捕获和播报优先级，布局测试检查尺寸与屏幕适配。

**快速切换试听**　在体验页开启「音效」，快速交替点「讲解」「打断」「思考」「看屏幕」，停止操作后只应听到最后一次选择的声音。接着打开「全部 189」，分别选「待机呼吸」「犯困」「睡着」，确认人声随动作起播，关闭音效后没有延迟响起的声音。


## 大肥鱼

Android 的 `deepseek` 角色使用本机 Feiyu 项目的 `dafeiyu` 新版原始视频。使用 `runs/dafeiyu/prompts-extra.json`、`state.json`、`qc/` 和 `webm/`，与同项目旧版 `feiyu` 分开。源文件无音轨。播放器按角色选择动作包，只有小龙女播放 dragon-sound。

[手机目录](../../cloud/src/main/assets/fish-catalog.tsv) 固定纳入的动作 ID 和分组，[转换清单](fish-pack.tsv) 保存各段来源和输出摘要。常用动作 224 × 224，其余 192 × 192，均为 12 fps。转换时对 7 段有残余绿幕的素材校正透明边缘，并去掉元宵提灯后方残留的暗底。原始视频保留不变。

从本目录执行以下命令。第一条检查已打包的动作，第二条在有本地源时重建到新临时目录。

```sh
python3 build.py --fish --verify
out=$(mktemp -d)
python3 build.py --fish --source "$FEIYU_ROOT/productions/ai-pets-200" \
    --libwebp "$(brew --prefix webp)" --out "$out/fish" --manifest "$out/fish-pack.tsv"
cmp fish-pack.tsv "$out/fish-pack.tsv"
```
