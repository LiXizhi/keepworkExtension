# Baifan Cloud Tunnel (`apps/cloud-tunnel`)

零知识端到端加密（E2EE）反向隧道与 iOS ActivityKit 灵动岛 APNs 推送中转服务（Node 22+ 零外部依赖）。

## 安全架构

- **Mac 主动出站**：Mac 侧 `mobile-relay` 通过出站 WSS（`/v1/tunnel/mac`）连接本服务；`keepwork-mcp` 严格只监听 `127.0.0.1:8089`，无需公网入站端口。
- **双密钥域隔离（HKDF-SHA256）**：手机与 Mac 本地共享 `pairingToken`，通过 RFC 5869 HKDF 分别派生 `authKey`（仅用于向隧道鉴权）和 `e2eeKey`（用于 AES-256-GCM 负载加密）。云端只验证 `sha256(authKey)`，**永远无法解密请求、响应、命令、截图或聊天内容**。
- **灵动岛脱敏推送**：`/v1/push/apns/live-activity` 仅转发脱敏后的状态摘要（角色名、阶段、简短标题、待审批数量），不含路径、命令或凭证。

## 本地运行与测试

```bash
node --test apps/cloud-tunnel/tests/*.test.cjs
PORT=8787 HOST=127.0.0.1 node apps/cloud-tunnel/src/cli.cjs
```

## Fly.io 部署示例

```bash
cd apps/cloud-tunnel
fly launch --copy-config --no-deploy
# 如需启用 iOS 灵动岛后台 APNs 推送，设置 Apple .p8 凭据：
fly secrets set APNS_KEY_ID="..." APNS_TEAM_ID="..." APNS_BUNDLE_ID="com.keepwork.baifan.dev" APNS_KEY_PEM="$(cat AuthKey.p8)"
fly deploy
```
