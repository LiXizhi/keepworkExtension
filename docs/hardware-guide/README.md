# AIChat 硬件控制手册

[打开公开手册](https://cdn.keepwork.com/keepwork/cdn/aichat-hardware/index.html)

直接编辑 index.html。它是独立静态页面，包含正文、样式、按键热点和搜索，不需要构建桌面端。整本手册只维护这一个 H5。章节锚点 s00 到 s18 可供外部链接使用。第一章表格的行顺序与脚本里的 keys 数组对应。

配图复用 apps/aichat-rust/src/assets 中的 remote-control.png、bumi-robot.png、bumi-robot.svg。按原文件名上传到 keepwork/cdn/aichat-hardware/，先传图片再传 index.html。更新后从 CDN 检查文件哈希、按键热点、搜索和手机排版。更换公开地址时同步更新两个控制面板和 src-tauri/src/app/platform.rs 的固定链接。
