# 白饭 Android 个人语音中继

101 起，Mac 端的个人豆包实时通话、文字播报和 USB 重连脚本与 Android 客户端一起维护。此目录沿用原有的配对数据库、语音配置、服务端证书和 19761 端口。普通包无需启动它。个人语音验收包的应用 ID 为 `com.baifan.mobile.v5qa`。

## 运行前

本目录使用 Python 3.11 以上及 Android SDK Platform-Tools。在已有可用环境时，将 `BAIFAN_PYTHON` 设为该环境的 Python 绝对路径。新环境可在本目录安装。

```sh
python3 -m venv .venv
.venv/bin/python -m pip install -r requirements.txt
./relayctl test
```

离线测试使用临时目录、OpenSSL 生成的一次性本机测试证书、回环随机端口和内存模拟服务。它不需要原设备、原配对或个人配置。仅运行 USB 模拟测试可用 `./relayctl test -k test_usb`。

保留以下原有的本机文件。所有私有文件仅限当前用户读写，语音状态目录权限为 0700。无需搬迁配对数据或重新签发证书。

| 本机路径 | 用途 |
|---|---|
| `~/.config/baifan/doubao-voice.env` | 每行一个 `名称=值`，包含 `DOUBAO_SPEECH_API_KEY` 和 `DOUBAO_SPEAKER_ID`。音色须与本机验收包一致。 |
| `~/.config/baifan/voice-relay/` | `server.crt`、`server.key` 和已有的 `pairings.sqlite3`。只有 Mac 使用私钥。 |
| `../../.toolchains/personal-voice/` | 验收版构建专用的 `speaker.id`、`res/raw/baifan_voice.crt` 公有证书及 `res/raw/dragon_yuanqi.mp3` 试听。USB 脚本也用此公有证书校验中继。 |

不要将 API Key、证书、私钥、设备序列号、配对信息、试听或本机环境提交到 Git。用原签名覆盖升级已配对的验收包，保留账号和应用数据。

## 使用 USB

在已授权调试的手机上安装验收包 101 或更新版。把环境变量 `ANDROID_SERIAL` 设为该手机在 `adb devices -l` 中的序列号，或传入 `--serial`。保持 Mac 唤醒、USB 连接并联网。

```sh
./relayctl usb --watch --start-relay
```

脚本复用已运行且通过验收包证书校验的本机服务，仅在需要时启动临时中继。它只连接选定的 USB 手机，不接管占用中的转发端口。默认 ADB 端口 5037。使用其他本机服务时可追加 `--adb-port 5047`。每 4 秒检查一次 USB，最长运行 8 小时。仅检查并尝试恢复一次转发用 `./relayctl usb`，需要中继已运行。

中继只监听 `127.0.0.1:19761`。已配对设备继续用原配对，手机可经 USB 回到同一 TLS 身份。新配对时在另一个终端运行 `./relayctl code`，在手机右上角头像的「伙伴声音」里选择「配对个人语音」，使用地址 `127.0.0.1` 和屏幕上的一次性配对码。代码 10 分钟内有效，重新生成会作废旧码。谨防在录屏或日志里泄露配对码。

USB 脚本不会开麦、授权看屏或读取聊天。启用个人声线后，通话音频、所需的对话上下文、工具结果或选择播报的文字会发给个人豆包项目，可能产生用量费用。看屏图像由手机按授权直接交给图文服务。

结束通话后按 Control-C 或另开终端运行 `./relayctl usb --stop`。这只会停止本工具的自动重连及由它启动的临时中继。USB 转发会随设备断开而清除。若需独立管理手工启动的中继，可运行 `./relayctl status`、`./relayctl serve --trial` 或 `./relayctl stop`。停止服务保留配对。仅在需要撤销**全部**配对时使用 `./relayctl revoke`。
