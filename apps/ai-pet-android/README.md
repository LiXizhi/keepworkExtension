# 白饭 Android

从 **0.2.294（101）** 起，白饭军团与白饭 V5 验收共用此工作树的 `cloud/src/main`、Rust 核心和一个版本定义。当前版本以 [cloud/build.gradle.kts](cloud/build.gradle.kts) 为准。个人语音的 Mac 端在 [tools/personal-voice](tools/personal-voice/README.md)。

| 安装入口 | 应用 ID | 使用方式 |
|---|---|---|
| 白饭军团 | `com.baifan.mobile` | 内置音色与已开通的专属音色 ID，使用普通语音网关 |
| 白饭 V5 验收 | `com.baifan.mobile.v5qa` | 元气小龙女与大肥鱼可使用不同的个人豆包音色，共用 Mac 配对，仅限本机测试 |

### 0.2.355（162）小家与悬浮

- **小家**　点左上角房子，人像双箭头切换伙伴，双滑杆进入「个人设置」。右上角「…」是「更多」。时钟打开历史记录，公文包进入工作区和会话，向内双箭头进入悬浮，星光打开陪伴工具。
- **语音**　点伙伴头顶的白色气泡开聊。绿色声波表示在听，三颗紫点表示思考，紫色气泡表示正在说话。轻点角色可打断回答。黄色问号邀请看屏，红色感叹号提示有新消息或任务。
- **悬浮**　拖动角色换位置，轻点展开或收起控制，长按打开快捷操作。点房子返回小家，点带 × 的双窗口停止悬浮。共享时，控制栏中带方块的显示器只停止共享，单独的方块会在确认后结束语音和共享。详见[图形操作说明](docs/cloud-companion.md#进入陪伴首页)。

### 大肥鱼个人声线

登录「白饭 V5 验收」，点小家左上角房子，选「切换伙伴 → 大肥鱼」。再点「房子 → 个人设置 → 伙伴声音 → 绑定专属音色 ID」，填写个人豆包项目中已有的另一个 3.0 音色，保存后点「联网试听」。需运行支持大肥鱼的[个人中继](tools/personal-voice/README.md#大肥鱼个人声线)。[更换音色与恢复 Vivi](docs/cloud-companion.md#大肥鱼声线)。

### 136 完整伙伴历史和 Mac 语音文字归档

在「小家 → 更多 → 历史记录 → 伙伴」查看本会话已定稿的语音文字和键盘聊天。点「更早」「较新」翻页，右上角搜索会查找本会话的全部手机记录。手机端不再按 100 条淘汰历史。升级前已经被淘汰的记录无法找回。

自动保存到 Mac 需要配对[手机工作中继 0.3.7 或更新版本](../mobile-relay/README.md#手机语音文字归档relay-037)。在「伙伴」页点「Mac 归档」，核对电脑名，点「开启归档」。之后新定稿的语音问答会自动同步，掉线时暂存手机。用访达的「前往文件夹」打开 `~/.keepwork-mcp/voice-archive/` 即可查看本机明文 JSON 文件。详见[完整记录和归档范围](docs/cloud-companion.md#完整记录和-mac-归档)。

### 109 长时间语音和 Mac 新会话

点一次头顶的白色气泡即可多轮交谈。授权接续电脑后也能和普通聊天一样，开麦安静 3 分钟或通话满 30 分钟都不会定时挂断。个人语音安静约 9 分半时会尝试提前接续。手动静音或暂停 3 分钟仍会释放连接，断网或来电后请点头顶的暂停符号继续。开麦会持续传输音频，可能产生费用，聊完请点控制栏的独立方块结束语音。详见[长时间语音对话](docs/cloud-companion.md#长时间语音对话)。

已配对的 Mac 需要支持会话目标校验。在「小家 → 更多 → 工作」选择工作区和「＋ 新会话」，再输入电脑任务并确认派发。首次派发才会在 Mac 创建会话。详见[从手机在 Mac 上新建会话](docs/cloud-companion.md#从手机在-mac-上新建会话)。

### 133 悬浮通话中看视频

可以先问「视频里有什么？」。如果画面分成两块且主体清晰，伙伴会尝试分别说出两处的内容。再问「视频下方有什么？」时，会重新读取提问时的下方画面。想看画中画可以明确问「视频上方的小窗里有什么？」。

个人声线通话里，如果问题已经识别完成、回答还没播出来，环境声不会单独取消正常转写的回答。插话没有被识别时，可以轻点角色打断。补识别接管时仍保留声音打断。

在视频所在应用里开启单应用共享，等看屏就绪后，直接问「视频右上角的英文单词是什么？」或「视频里的人在做什么？」。每次只读取提问时的视频画面，播放一段时间后可再次提问。若要看清一条字幕，先暂停在对应画面。手机不会把整段视频或播放器音轨传给视觉服务。

可以问「请看手机屏幕，视频右上角按钮上的英文是什么？」或「视频右上角的按钮是什么颜色？」。手机能定位到唯一按钮时，会尝试直接判断颜色或读取清晰的常用英文标签。字形不确定时，交给原视觉服务读取按钮局部。问「视频上方的小窗里有什么」时，手机可只提交包含小窗的上部画面。复杂场景仍需等待读图。没有听清时，重说完整的问题即可。

播放时可以问「视频上方的人在做什么？」或「视频下方的游戏角色是什么姿势？」。应用按当前一帧回答，动作可能只能看出姿势。明确指定上方或下方的人物时，优先读取对应区域。对深色背景上轮廓清楚的单个浅色火柴人，手机会尝试判断站姿或上身倾斜方向。遇到多人、遮挡或姿势不明确时，交给原视觉服务判断。换画面后再问，会重新取图。V5 可以在同一次共享中短暂复用已播完的固定色名、按钮英文和四种姿势短语的发音，详见[语音看屏说明](docs/cloud-companion.md)。

若手机量出了线条角色的姿势，但画面下部还有疑似头像，会尝试用同一帧核对人数、遮挡和腿部支撑。无法确认时可暂停视频，让完整角色露出后再问。

选择共享范围时，悬浮通话控件暂时收起，角色移到角落。系统选择器可能隐藏角色。取消授权会恢复原来的悬浮布局。

### 悬浮通话中看屏

普通语音接通后，点「更多 → 悬浮」，打开要看的应用。说「帮我看看手机屏幕」，点头顶的问号查看授权说明。也可轻点角色展开控制，点带上箭头的显示器。系统弹窗中只共享需要的应用，回到该应用后等语音看屏就绪，再问具体问题。

从 142 版起，共享时默认只显示 200 × 200 物理像素的悬浮角色。视频播放和暂停时大小一致，可用空间不足时按短边缩小。可以拖动它让开画面。轻点角色展开控制，再点收起，也可等约 6 秒自动收起。长按打开「更多」。点「停止共享」恢复平时的角色大小、位置和快捷入口，原通话继续。

143 支持问「这段视频讲了什么故事」，也可以试试「给刚才的视频配句台词」。伙伴依据本次共享中看清的镜头回答，最多对照前后两次观察。只有一个清楚的画面时，只能讲这一幕，不能据此还原整段剧情。竖屏视频会保留更多画面细节，用于辨认动作和道具。

从 144 起，V5 个人声线通话可在授权页勾选「本次共享开启视频预读」，每次共享默认关闭。只在看公开视频时开启，系统弹窗请选单个应用。开启后，检测到连续说话就可能把一帧发给 Keepwork 做中性画面分析，可能误触发或增加费用。只追问上次内容也可能触发预读。确认是本轮配词、剧情或比较等问题时，才采用预读结果。问按钮、字幕或指定区域时还会另按问题取图。

145 也能把预读用于「视频里有什么」等整幅画面问题。可追问「这段视频里他们在干嘛」「画面里他们手上拿着什么」「这段视频笑点在哪儿」。白饭根据提问时的画面和最近一次有效观察作答，无法看到两帧之间的全部情节。

161 在看视频时，如果手机已写出本轮工具结果，独立合成在出声前失败，原通话仍可用同一轮实时语音回答。首段可播放的音频到达时再次核对共享、会话和问题，并使用视频实时语音的动态缓冲。接手资格最多保留 8 秒，不延长收音等待，不重发合成。只有手机能播报的固定看不清提示沿用单路视频的 5.5 秒首包上限。没有工具请求时，无法靠这条路径补出声音。

160 看视频时会区分手掌托着、手臂环抱和靠着或挂在物体上的姿势。看不清接触时可能提示没看清。带明确支点、举手、合掌等动作的同一镜头可连续换三句配词。只在这次共享的画面记忆有效期内轮换，不保存台词作为下一次识别的依据。

停共享后用本机补识别续聊时，若已得到合格的文字答案但语音合成在开始播报前失败，仍会在原对话显示一次文字。切换目标、重新共享、取消或静音后不会补发。搭配个人中继 159.1，如果这句只有一路合成且服务明确拒绝请求，手机会提示核对音色权限和额度。不会自动重发请求或更换声线。

159 看视频时能区分合掌与举手、食物与餐具、手中和前景的物品。问「给这个镜头配句台词」时，优先根据明确的手势或递接动作接话。多次提问可以比较两次看到的动作。画面识别仍按次取帧，无法确认两帧间发生了什么。

158 读视频时会提示视觉服务从一组常见动作里选词。看不准姿势时可以按镜头朝向描述。画面前景的物品和主体手中的物品分开判断。连续配词时可以说「给这个镜头配句台词」，再说「给刚才的视频换句台词」。同一画面上的当前问句和回忆问句共用说法轮换记录，按配音、标题和吐槽分别记录一个标记，不保存台词或延长画面记忆。

157 读视频时只让视觉服务选一个动作和一件相关物品。可以分辨拿起、取出、放下、吃着和咬着等动作。动词与物品写在一起时，整项必须可识别，且不能和物品栏冲突。吃或咬必须对应食物，附近的包装不作进食依据。配音可以接住两次观察中相同食物的动作变化。没有足够证据时仍提示没看清。

156 可以问「视频里这两个玩偶怎么排列的」「视频里这两个玩偶谁在上面」。只看出上下位置时不会推断接触，能区分上下两者各自的颜色时才按颜色回答谁在上面。问单个主体却看见多个同类时会询问指的是哪一个。未看清的镜头或指代不明的结果不留作下一次回忆。手机一旦选定固定提示，这一轮就不再放行实时服务另生成的字幕和语音。

155 可以问「视频里的玩偶在做什么」「视频里这只猫在干嘛」「刚才的视频里这只玩偶在干嘛」。单个主体需要能和画面对上。同一镜头中有几个玩偶时，可以问「这几个玩偶在做什么」。手机区分主动拿取、被人托着和物品在附近。坐、躺等姿势可以带出直接支撑身体的物件，单凭座椅不会猜出具体地点。看屏语音的预缓冲到期时，若已积累至少 250 毫秒音频，可直接在播放线程起播，较短的音频仍会等待主线程协调。

154 询问整段视频的当前画面时，视觉服务只收到固定的画面问题。角色的互动与道具分开描述，例如背靠背、面对面坐着或并排坐着，不根据相邻两帧编造起因。看屏时若实时语音先于个人声线独立合成返回，手机会根据这一路上一次的供音情况独立调节缓冲。缓冲只在本次回答开始前等待，音频够用立即播放。

153 在暂停画面下追问剧情、笑点、吐槽或配词，如果上次只看出“室外有人”这类笼统信息，手机会用这次问题的画面重新核对。仍然看不出动作或笑点时会说明。只问刚才那一幕时沿用原来的回忆规则。识别到潜水镜等装备时，只有画面另有明确的动作证据才会说角色在潜水。

152 直接问头饰或手里物品时，只要求辨认主体和指定位置的物品。问多人动作也可以不报地点。只读到头饰的结果不能代替后来对整幅画面的提问。剧情题仍可保留确切的地点、姿势和互动，比如坐在沙发上或并排躺着。伙伴可以描述看见了眼泪，不能据此推断人物为什么哭。

151 区分手里拿着和怀里抱着，能描述更多玩偶、动物、餐具和所在位置。物品名称没把握时，视觉服务可以只报确切的类别或姿势。问「给刚才的视频换句台词」时，手机只根据上一条有效观察来配词。连续追问同一种创作时会交替选用可用的说法，不续期，也不保存之前的台词。

150 直接问「视频里他们头上有什么」或「手里拿着什么」时，白饭会优先观察相应部位。只看见附近有道具，不能据此推断谁拿着它。若已经预读，则只使用那次观察，不额外上传一张。问上一帧时，手机并行准备语音连接和查找已核实的观察，播报前仍核对通话和共享范围。

149 区分了同一场景中的多个角色和分屏画面。回答可以提及围巾、圆盘等道具，并区分坐、站、躺等姿态。暂停后再次提问仍会采样。如果整帧像素、尺寸和共享范围一致，且上一条观察足以回答新问题，手机可以省去重复压图和上传。询问未观察到的细节时仍需重新读图。每次共享的预读选项仍默认关闭。

通过个人中继播报已核验的视频回答时，如果实时语音也在等待，独立合成首包的常规等待时间为 4.5 秒。中继已发出音频开始标记、首包仍在传输时，可等到该标记后最多 800 毫秒。不会重复合成或延长播放中断的等待时间。

听到说话时可并行准备个人声线连接。直读视频回答根据收到音频的间隔和上次欠载调整预缓冲，最多等 40 至 240 毫秒，短句收齐即播。慢速合成流的空闲上限在 6 到 8.5 秒间调整，首段起总计最多 18 秒。实际响应时间从提问结束算到手机播放头开始前进。

个人语音在接通后保持相同的收音节奏。换页后直接问当前页的问题，等伙伴答完再换下一页。点「停止共享」后可以在原通话里提问。若提示「还没听清」，可直接重说，无需重新共享。语音请求只会显示看屏邀请，授权仍由你确认。

V5 已配对的 Mac 可选用[离线补识别](tools/personal-voice/README.md#离线补识别)。如果只收到临时文字或没有收到最终转写，Mac 可以补识别当前一句。换页后说「请重新看手机屏幕」并说明想看什么。等待读图时，单独的「开始识别」通知不会打断正在准备的回答。看屏邀请仍需手动确认。共享中只补读明确的画面事实，停止共享后可以用白饭文字服务回答漏听的新问题，再由当前声线播报。普通版的语音网关保持原样。

### 104 的界面与动作

- 「基地」和「山城」各有独立入口和占位画面。162 版从小家左上角房子进入，只有这两页保留底栏。按系统返回键回到小家。
- 通过「更多 → 悬浮」进入桌宠。悬浮聊天不显示双方对话，保留通话、共享和必要操作。启用快捷切换时，待机轻点悬浮角色，语音中未共享时长按角色，点文件夹选工作区，点对话图标选会话。尚未配对时进入连接说明。可在「房子 → 个人设置 → 悬浮外观」调整快捷切换和收起时的双入口。
- 点「房子 → 切换伙伴」选择大肥鱼。主页和悬浮态都会播放该伙伴的离线动作。在「房子 → 个人设置 → 动作图册」可直接体验任一动作包，不会切换当前伙伴。大肥鱼有 75 段透明动画，小龙女保留 189 段动画和对应音效。Android 9 起支持动画 WebP，旧系统沿用原有兼容路径。
- 设备回归可在原检查命令中指定 `ui.py --checks tabs fishpreview` 和 `overlay.py --checks targets`。连同原有参数一起用。切换伙伴会影响会话与草稿，自动切换检查 `--emulator --checks fish` 只在离线测试模拟器执行。

### 构建与接续开发

本目录下运行 `bash scripts/build-baifan.sh`。脚本在一个工作树中依次打包普通版和个人验收版，执行 Lint、独立 JVM 验证和 APK 内容检查。结果写到 `build/baifan/`，可传入独立输出目录。构建期间会校验输入文件是否变动。两次打包时素材清单的生成时间可能不同。实际安装时以对应输出目录的 SHA-256 为准。

1. 需要项目 JDK、Android SDK、NDK、Gradle 离线缓存、Rust 工具链及原始调试签名。个人验收版还需要 [本机配置](tools/personal-voice/README.md)。只构建普通版可运行 `bash scripts/build-cloud.sh -PbaifanTarget=regular`。
2. 所有功能在当前工程维护。修改版本只改 `cloud/build.gradle.kts` 中的一组 `versionCode` 和 `versionName`。个人资源仅加入指定的 debug 构建，普通版不读取个人音色 ID。历史 APK、冻结目录、旧打包脚本仅用于对照。
3. 升级时覆盖安装相同 ID 和签名的包。两种应用的登录、授权及个人配对各自独立。不要卸载已配对的应用、清空其数据或用旧包覆盖新版本。
4. [红米 UI 检查](scripts/redmi/ui.py)支持两种配置。语音与看屏端到端检查见[单应用测试卡](scripts/redmi/screen/README.md)。真机时间段只运行一个测试，实测前后核对包名与安装文件，结束时确认已挂断并停止共享。
5. 红米上体验全部功能请打开「白饭 V5 验收」。点「房子 → 个人设置」查看版本，在「伙伴声音」核对个人语音。需保持 Mac 语音中继运行。开麦前或普通语音通话中，都可以从首页「更多 → 看手机屏幕」选择单个应用。动作演示在「更多 → 陪伴工具 → 动作体验」。

## Kotlin 离线开发工程

Version **0.1.0-dev.4**. This standalone Kotlin project implements backend-independent M0 work. It is not a production client, launch catalog, account login, voice service, or billing integration. It imports no sibling app code.

## Components

- `core/`: pure Kotlin voice owner, monotonic lease expiry, session/turn/fencing identities with per-admission local epochs, admission checks, deliberate interruption recovery, mute, idempotent cleanup, simulated lease authority and deterministic audio/transport drivers.
- `core/`: synthetic catalog, account-bound selection, independent home region/language, six locale identifiers (`zh-CN`, `en-US`, `es-ES`, `ko-KR`, `ja-JP`, `fr-FR`) and transient bounded/reduced-motion presentation.
- `app/`: minimal native Activity with explicitly labeled offline controls. It can demonstrate fake start, reply, spoken interruption, network loss, transport restoration, deliberate resume, mute and stop. No audio bytes, credentials, history, raw microphone data or user content are persisted. A non-exported development `specialUse` foreground service owns a real small draggable overlay after explicit Show. It can remain on Home and has in-app, pet-tap and notification Stop controls. Overlay/foreground-service/notification permissions are declared; no network, microphone, billing or boot permission is present. See [service ownership and current evidence](docs/service-overlay-validation.md). The native development UI now has six selectable, independently persisted locales and an original geometric seven-pose pet with synthetic mouth controls. ASR/TTS remain unimplemented. See [presentation validation](docs/presentation-locales-validation.md).
- `scripts/prepare-shared-fixtures.mjs`: reads shared JSON fixtures and translates five explicitly supported voice scenarios to test-only TSV. Unknown scenarios/events/checkpoints fail. The wrong-account migration scenario is explicitly excluded because this app has no migration implementation.

All audio/transport ports are nonblocking, nonthrowing, non-reentrant contracts and called by a serialized owner. Future platform drivers must marshal callbacks onto the owner and convert hardware errors into pause/end events, never throw through cleanup. The current fake ports contain no hardware or consumer endpoint access.

## Run the core

Use JDK 17, Gradle **8.11.1**, Node 22+, and the pinned Kotlin Gradle plugin **2.2.10**:

```sh
./gradlew :core:check --no-daemon
```

Run from this directory. `check` prepares shared fixtures and runs the scenario executable as `:core:coreTest`; it is intentionally dependency-light and does not use JUnit. `:core:test` alone is not the scenario runner. Android plugin resolution is excluded by default so JVM checks do not need an Android SDK.

If Maven resolution is unavailable, the already downloaded Gradle distribution contains a Kotlin **2.0.20** compiler usable for a distinct portable compilation check:

```sh
JAVA_HOME="$PWD/.toolchains/jdk-17.0.21+9/Contents/Home" scripts/check-core-portable.sh
```

The fallback compiles the same production Kotlin sources and test sources, then runs them on the JVM; it does **not** compile Android code or verify the pinned Kotlin 2.2.10 Gradle configuration. Set `AI_PET_GRADLE_LIBS` if the Gradle 8.11.1 `lib` directory is elsewhere. Toolchains and generated outputs are ignored; no system-wide JDK/SDK install or account changes are needed.

## Native Android build

Use Python 3.11+, Node 22+ and JDK 17. The explicit setup installs pinned official SDK archives into the ignored app-local toolchain directory:

```sh
python3 scripts/setup-android-sdk.py
scripts/build-android.sh
```

Android plugin **8.9.2**, Gradle **8.11.1**, Kotlin **2.2.10**, JDK **17**; development minimum API **26**, compile/target API **35**, application ID `com.keepwork.aipet.dev`, versionCode **5**. These are development pins, not a statement of current Play submission eligibility. Production identifiers, signing, target SDK/store qualification remain release gates.

Version 0.1.0-dev.6 includes the offline work-animation gallery. Open **Work animation gallery** at the top of the home screen to browse nine characters with 100 six-second animations each, with 96 frames played at 16 fps. The gallery content is in Chinese. Android Back or the native Back button returns to the previous screen.

Gradle prepares the bundled gallery with the repository's `scripts/prepare-ai-pet-work-gallery.cjs` before packaging. The default output is in `app/build/generated/work-gallery/`. To reuse a dedicated gallery cache, pass `-PworkGalleryDir=/absolute/path/to/gallery-cache` to the build script. The exporter verifies the source artwork and uses cwebp (libwebp) to prepare compact 128-pixel frames for phones.

The build entry point runs core scenarios, debug packaging and Android lint, checks prerequisites, and prints the APK path on success. Tool downloads are separate from the build. Optional emulator setup and runtime evidence are described in [native validation](docs/native-validation.md).

Compatibility was checked against primary documentation on 2026-11-13: [AGP 8.9 requirements](https://developer.android.com/build/releases/agp-8-9-0-release-notes), [Kotlin Gradle/AGP compatibility](https://kotlinlang.org/docs/gradle-configure-project.html). Native microphone integration must separately satisfy [Android foreground-service type and permission rules](https://developer.android.com/develop/background-work/services/fgs/service-types).

## Runtime verification on this Mac

After the app-local emulator/system image and initialized `AiPetOfflineApi35` AVD exist, use the verified hardware-renderer profile from this directory:

```sh
python3 scripts/owned_emulator.py start --gpu host --boot-seconds 180
# Only after startup succeeds; stop the owned device even if smoke fails:
(
  trap 'python3 scripts/owned_emulator.py stop' EXIT
  python3 scripts/smoke-emulator.py --attach
)
```

The launcher requires actual hardware GLES in the emulator log and rejects a software fallback. It uses only the owned AVD, emulator ports 5584/5585 and dedicated adb 5039; it does not wipe initialized data or change global AVD settings. Evidence is written under `build/native-evidence/runs`. The optional `python3 scripts/targeted-runtime-checks.py --budget-seconds 300` checks font/Stop and removal/reopen behavior on the retained instance before full smoke. Other platforms can use their supported emulator renderer, but must verify the actual renderer and rerun acceptance; this Mac's auto/software profiles previously produced System UI ANRs. See [diagnosis and exact evidence](docs/runtime-diagnostics.md).

## Lifecycle policy and shared contract mapping

Capture starts only after an explicit start, a matching asynchronous grant, and fresh permission/entitlement/audio-focus/service-start eligibility checks. Lock/background affects presentation only. Phone calls, competing recording, audio-focus loss and network interruption discard playback and pause capture. Restoring transport cannot resume capture. Deliberate resume rechecks native eligibility and the still-live local lease. Muting persists across interruption/resume. End, sign-out, permission revoke, allowance exhaustion, takeover and expiry release audio and the lease, and cancel the owned turn. Late grants are released without disturbing an already active duplicate grant.

Output must match the exact session, fencing generation, current turn and per-admission local epoch (preventing stale output when a different account reuses synthetic identifiers); sequence must increase. Spoken interruption cancels the superseded turn and clears playback before accepting the next turn. A simulated second device needs explicit takeover. The old lease is immediately rejected by the fake authority and stops locally when notified or when its monotonic deadline is reached. The development fixture duration (30 seconds) and shell polling (500 ms while the process is scheduled) are **not** frozen production watchdog budgets or device timing measurements.

The shared `contracts/ai-pet/fixtures/voice-lifecycle-scenarios.json` is consumed at test time. Its five voice scenarios pass through an explicit adapter. The agreed terminal expiry/revoke semantics require fresh explicit admission; the harness asserts native `ENDED` directly against the updated shared checkpoints, without normalization. A fresh explicit start and new lease are required; reconnect and `resume` cannot revive it.

`Lease.fence` corresponds conceptually to shared `leaseGeneration`, and `TurnKey.turn` to `turnGeneration`; Kotlin uses monotonic local expiry, whereas a future service adapter must validate authoritative expiry and derive a bounded monotonic deadline. These are local domain objects, not JSON DTOs. Home-region/device/usage-admission fields and canonical authentication, catalog eligibility/rights, stream codecs, error envelopes, entitlement and release settlement mapping still need verified service contracts. Do not serialize these local classes as if they were the shared schema.

## Evidence and remaining gates

- Pinned Gradle **8.11.1** / Kotlin **2.2.10** / scoped Temurin JDK **17.0.21**: `:core:check` **BUILD SUCCESSFUL**, 23 local scenario groups (including 100 concurrent revoke/output races) + all 5 shared voice scenarios passed.
- Pure Kotlin source compiled and executed on a scoped JDK 17 using the Gradle-bundled Kotlin 2.0.20 compiler: **23 deterministic local scenario groups + all 5 shared voice scenarios passed**.
- Native Android dev.4 debug APK built successfully; lint has 0 errors / 6 development warnings. Final APK full runtime smoke **passed on 2026-11-15**, using verified Apple M5 hardware GLES on the isolated API 35 emulator: six locale selections/persistence, seven poses/preview controls, normal/2x font final Stop, Home/drag, all three overlay Stop paths, revoke/restore and force-stop/reopen without resurrection. Separate early-session checks also passed real reopen interaction and timed Stop acceptance. See [presentation validation](docs/presentation-locales-validation.md) and [renderer/diagnostic evidence](docs/runtime-diagnostics.md). Original tested device settings were restored and read back; owned emulator/adb process and ports verified closed. No physical device tested.
- Real microphone, production-qualified foreground service and cross-app overlay/input behavior, echo cancellation, audio routes, lock/background OS scheduling, interruption latency/power, process-death recovery and permissions: not implemented/device-gated. The shell uses fake resources and ends them on Activity destruction; it is not evidence of native continuous voice.
- Login/recovery, official licensed catalog/assets, history sync/migration/deletion, remote authority/fencing, usage settlement, store billing, regional and six-language service quality: external-gated.
- No production deployment, signing, distribution, real-account copy, microphone use or consumer service connection occurred.

### KeepWork Extension 移动版

**小龙女陪伴和悬浮桌宠**　白饭从 0.2.283（90）起在 Android 9 及以上接入 189 个本地动作和同名音轨。选择小龙女，在「房子 → 个人设置 → 伙伴声音」设置动作声音。默认「低频」，也可选「仅互动」或「关闭」。普通文字按用户当轮原话选动作，少数短句可发声。用键盘发送「表演机械舞」可点播指定动作。拖动时只在松手后尝试发声。语音对话、听写、屏幕共享和专注时，动作声音保持安静。

经典 V2 悬浮中的小龙女与 V5 共用角色大小。默认根据最小屏幕宽度自动选取 160–240 dp，可在「房子 → 个人设置 → 悬浮外观」手调 120–400 dp，点「重置」恢复自动选择。

**逐条试听**　在「个人设置 → 动作图册 → 小龙女动作体验」或「更多 → 陪伴工具 → 动作体验」试播全部 189 个动作。右上角「音效」独立于日常声音，默认关闭并记住选择。155 个动作说短句，34 个使用哈欠、呼噜、轻笑等非语言人声，全部采用同一 Chibi 音色。单播结束后停在末帧，保留原片动作，取消额外的整身循环缩放。详见[分阶段方案与体验方法](../../docs/baifan-dragon-motion.md)。

从 0.2.282（89）起，在 V5「房子 → 个人设置 → 伙伴声音」对比本地动画原声和豆包试听。普通版默认萌丫头，个人验收版支持已配对的元气小龙女。详细步骤见[小龙女声线](docs/cloud-companion.md#小龙女声线)。

`:cloud` 构建 ARM64 Android 8+ 的 KeepWork Extension。应用 ID 由 `brand.config.json` 决定。云端版支持跨应用悬浮、麦克风前台服务、应用内语音、手机屏幕共享和电脑配对。同名会话按稳定短码区分。共享通话就绪后，可从快捷操作直接打开键盘或停止共享。打开键盘暂停语音和自动采样，保留共享授权。角色大小可调至 400 dp，窄屏按可用空间显示。可在「房子 → 个人设置 → 语音与隐私」开启「扬声器外放增强」，下次通话生效。支持的设备会在每段增强回复开始时短暂缓冲，降低来包不均引起的停顿，短句收完即播。增强模式实际通过手机扬声器播放时，不再仅凭麦克风音量自动停播。可轻点角色立即停止，口头插话需等待服务端识别。断线重连收到同一版会话时清除断线提示，保留失败切换的重试入口和未确认操作的提醒。请核对电脑名称和两端的六位数字，手机唤醒并返回应用时会重新检查有效期，过期或连接中断后请重新申请。登录提示会显示原目标，目标变化后需重新核对。列表首次定位当前项，刷新时保持可见行。同名工作区和同名会话均有稳定短码，旧的切换和中断按钮不会操作新目标。电脑截断的消息标明为片段。图鉴按随包的本地地址读取场景。镜像或图标地址填写错误时保留原来的下载设置。图标配置源切换后保留当前图标，旧计划与迟到的旧配置失效。带编号的下一轮语音会忽略上轮迟到的播放片段。审批显示原电脑的策略，回执编号冲突时保留待确认状态。记忆预览过滤敏感内容并去除首尾空白。语音回复播放兼容 24 kHz 的 PCM16 与 Float32 音频分片。跨区后若语音服务启动请求被系统拒绝，手动重试保留原静音选择。「个人设置」顶部显示应用名称、版本号和构建号，空间不足时换行。清除本会话或接续电脑新回复后，旧记忆确认和仍在排队的保存失效。旧的接续按钮不能暂停新通话。更改接续授权、调整角色记忆权限、清空会话或采纳电脑新回复后，正在核对登录或等待进入前台的旧语音请求失效，需重新点语音气泡。手动切换目标也会取消排队的旧请求。取消登录后忽略旧页面的结果。从后台回到登录页时重新核对。带有效期的登录过期后，需重新登录才能继续语音和文字对话。权限按操作申请。详见[悬浮对话使用与验收](docs/cloud-companion.md)。原生工作区和内置 KeepWork Chat 共用应用私有目录。创建、读取、编辑与列举文件经过产品 `apps/aichat-rust/src-tauri` 的移动入口与嵌入式 Rust MCP。聊天页面通过发往指定 HTTPS 顶层来源的 WebMessagePort 使用工具，文档导航会关闭旧端口。

在「小家 → 更多 → 工作」先选工作区，再选会话或新建，接入成功后打开对应的工作会话。本机文件和电脑配对可从「房子 → 个人设置」进入。普通语音开始后持续倾听，安静时不会自动断开。应用不会因无操作自动待命。「夜间待命」仅在「更多 → 陪伴工具」中手动开启。

从 0.2.296（103）起，普通语音通话中说「帮我看看手机屏幕」，点头顶的问号，也可直接点「更多 → 看手机屏幕」。在系统弹窗选择应用，等语音看屏就绪后回到该应用提问。取消授权或停止共享都可继续原通话。清除本机语音和文字记录需在空闲时核对目标并确认。语音收音时每 1 秒在本机内存更新一张截图，只在伙伴需要看屏时上传一张。旧截图被替换、满 2.5 秒或停止共享时自动清除，不写入文件或相册。共享期间发送陪伴文字会附带一张新截图。详见[手机屏幕共享](docs/cloud-companion.md#手机屏幕共享)。

动作目录随包安装，点击工作名称后才下载对应图集。客户端校验 SHA-256 后写入系统缓存，按最近使用时间淘汰，容量上限 96 MiB。系统清理缓存后再次点击会重新下载。

在现有 JDK 17、Gradle 8.11.1、Android SDK 35 构建环境中安装 NDK 27.2.12479018 和 Rust 的 aarch64-linux-android 标准库目标，再执行 `scripts/build-cloud.sh`。输出为 `cloud/build/outputs/apk/debug/cloud-debug.apk`。
