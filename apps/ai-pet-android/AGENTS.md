# 白饭 Android 开发

101 起，同一 Git 工作树的 `cloud/src/main` 维护普通版与 V5 个人验收版。语音中继在 `tools/personal-voice`。版本以 `cloud/build.gradle.kts` 为准。开发和打包请遵循 [README.md](README.md) 的统一构建流程。

- 只使用主工程构建。不要回到工作区 `work/` 下的旧副本、冻结源码或补丁叠加脚本继续开发。
- 本地调试签名、个人试听、音色标识和中继证书保存在已忽略的本机目录。普通版和发布构建保持个人功能关闭。
- 两种配置共用 Gradle 输出目录。按顺序执行 `bash scripts/build-baifan.sh` 和真机检查，回读系统包名、版本与 SHA-256。保持用户原有配对和授权。
