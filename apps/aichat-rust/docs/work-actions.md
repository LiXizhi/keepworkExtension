# AI 角色宠物工作动作

在浏览器里打开同目录的 [工作动作图册](work-actions.html)，选一个角色即可浏览其 100 种工作。可按基础动作、通用扩展和角色专属筛选，输入中文名称、英文动作名或关键词搜索。长动作图册每页 6 项，可暂停或逐帧查看手势和道具。

Rust 桌面 0.2.194 在角色进入思考或工具执行状态时，读取当前会话最近一条用户消息，按中英文关键词选择工作动作。分类器只检索当前角色可用的动作，优先采用较长的匹配短语；短语长度相同时优先采用角色专属匹配。未命中目录时继续检查基础任务的常见中英文说法，仍无法识别时显示原思考动作。系统启用减少动态效果时显示工作图首帧。

## 六秒工作场景

长动作保存在 `assets/work-scenes/<角色>/<工作>.webp`。每个静态透明图集有 12 列、8 行，逐行读取 96 个画格。桌面播放器按经过时间定位画格，每秒 16 帧，在第 6 秒回到第 1 帧。系统启用减少动态效果时显示静止首帧，图册仍支持手动逐帧查看。

九个角色各由一个 GPT-6.2 Astra Medium 会话制作。每个场景使用角色参考图和具体工作物，连续描绘准备、操作、工作物变化及复位。桌面版每格 256 × 256，部分原画每格 128 × 128，经放大打包。移动端在构建时使用 libwebp 的 `cwebp` 把每格缩为 128 × 128，以降低安装体积和解码内存，保留相同的帧序与时长。

在应用目录执行 `python scripts/inspect-work-scenes.py --complete` 核对完整目录、图集及固定摘要。更新原画后使用 `--record` 对新图检查 96 格的透明通道、可见内容及重复帧，随后执行 `node scripts/sync-work-gallery.cjs` 同步离线目录。

## 原有四帧素材与制作

每个角色有 100 张透明横向图集，其中 20 张基础动作使用 PNG，60 张通用扩展和 20 张角色专属动作使用 WebP。每张包含 4 帧 256 × 256 画面，240 毫秒换帧，完整循环为 0.96 秒。成品位于 `assets/work-actions/<角色>/`。

使用内置 ImageGen，以项目中各角色从视频提取的 `assets/ainiang/<角色>/poster.png` 为外观参考，为每个角色生成 25 张透明 4 × 4 源图。每行是同一角色操作同一道具的四个连续姿势。既有视频素材的来源记录见 [角色实验说明](ainiang-experiment.md)。本批工作图为新生成的衍生图。

## 生成提示词

基础动作的五张源图使用下列模板。将 `{rows}` 替换为表中同组四行的英文动作描述，依序编号。除首张外，末尾还要求 “Use generous gaps around every sprite. Keep every tool inside its grid cell.”

> Produce a professional 2D chibi game animation sprite sheet with exactly FOUR rows and FOUR columns, 16 equal square cells. Reference is the exact character identity, preserve hairstyle, face, outfit, color scheme and head ornaments. Each ROW is a 4-frame continuous loop of the SAME pet working with the SAME tool at a fixed camera and consistent scale. Frame progression: anticipation, reaching out, tool contacts target, returning. Character actively looks at and handles the tool. Carefully frame a full-body or seated isolated cutout centered in each cell, ample transparent gutters, no overlap, no labels, no panels, no borders. All cells centered on regular uniform grid. Charming polished anime figurine shading and dark contours like the reference. Rows from top: {rows}. Transparent background.

| 源图组 | 动作文件名 | 行提示词 |
| --- | --- | --- |
| 0 | coding | typing on a little mechanical keyboard beside a terminal with colorful syntax lines |
| 0 | debugging | examining a broken circuit and red bug under a big magnifying glass |
| 0 | testing | ticking checks on a test checklist beside a small green test monitor |
| 0 | review | pointing a red pencil at the highlighted changes on a split code diff |
| 1 | architecture | connecting colored boxes on a small upright system blueprint with a pen |
| 1 | deployment | pressing a launch console as a tiny model rocket lifts off |
| 1 | painting | painting a colorful sunset with a brush and easel, holding a palette |
| 1 | composing | playing piano keys with a sheet of musical notes on the stand |
| 2 | research | turning pages of an open reference book next to a stack of books |
| 2 | woodworking | pushing a hand plane along a wooden board, curling a shaving |
| 2 | writing | writing with a fountain pen in an open manuscript |
| 2 | editing | marking corrections on a manuscript with a red pencil |
| 3 | translation | comparing bilingual phrase cards A and 文 in both hands |
| 3 | analysis | pointing a stylus at a large multicolored bar chart |
| 3 | spreadsheet | entering figures on a calculator next to a green spreadsheet grid |
| 3 | slides | using a pointer on a presentation easel with slide thumbnails |
| 4 | video | cutting and splicing a movie film strip beside a film reel |
| 4 | planning | arranging colored sticky notes on a weekly planner board |
| 4 | design | arranging colorful swatches next to a small interface mockup |
| 4 | math | writing an equation and triangle on a little chalkboard |

### 通用扩展与角色专属动作

第 5 至 19 组使用通用扩展目录，第 20 至 24 组使用对应角色的专长目录。在各自目录的顺序中，每四个条目的英文 `motion` 组成一张源图的四行提示词。角色定位是本项目的美术与交互设定。[完整角色目录、动作提示与匹配词](../assets/work-catalog.json)

> Produce a polished 2D anime chibi desktop pet animation sprite sheet exactly FOUR rows by FOUR columns, 16 equal cells in a square. Use the attached single reference as exact character identity (face, hair silhouette and ornaments, eye color, costume). Each ROW is one 4-frame continuous loop of the SAME pet actively working with the SAME recognizable tool, constant camera, size and footing. Columns: prepare, reach, make contact and visibly operate tool, recoil. Make hands and prop animate meaningfully. Full body seated or standing, center each self-contained character and tools inside cell. Generous transparent gutters and outer margin. Use crisp beautiful anime figurine shading, readable at tiny scale. No frame borders, headings, watermarks, cell labels or background. True transparent alpha. The four ROWS top to bottom must depict exactly: {rows}.

## 图集打包

将源图命名为 `<角色>-<源图组>.png` 后，在应用目录执行 `python scripts/pack-work-actions.py <源图目录>`。脚本按透明间隔分割图行和帧，同一动作使用统一缩放比例和底线。运行 `node --test tests/ainiang-integration.test.cjs` 检查实际图集及播放状态。

图册可直接在本地浏览器离线打开。修改 `assets/work-catalog.json` 后，在应用目录执行 `node scripts/sync-work-gallery.cjs` 更新图册内嵌目录。
