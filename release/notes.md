## BPS 原生插件 v0.2.4

本版仅提供 BPS 上游适配。

- 在 **BPS 账号管理 → BPS 上游传输** 可以选择 WebSocket 或 HTTP/SSE，默认使用 WebSocket
- 在 **模型设置** 可以添加 `gpt-6.2-astra` 和 `gpt-6.2-sol`，插件按原模型 ID 请求 BPS
- 两个 GPT‑6.2 模型支持 `low`、`medium`、`high`、`xhigh` 和 `max`，默认 `medium`。两种传输均原样发送 `max`，并拒绝 `ultra`
- 支持按请求启用 BPS 文本搜索，保留搜索来源和引用，并支持 `parallel_tool_calls`

### 安装

下载与 **Codex Proxy RS 宿主** 匹配的安装包及 `.sha256`。

- Linux x86_64 `local.bps-0.2.4-x86_64-unknown-linux-gnu.tar.gz`
- Linux ARM64 `local.bps-0.2.4-aarch64-unknown-linux-gnu.tar.gz`

在宿主插件管理中上传安装包，或使用 GitHub 来源 `LanQin996/cpr-plugin-bps` 安装。GitHub 自动生成的 Source code 归档不是插件安装包。

声明兼容宿主 `>=3.33.0, <4.0.0`，需要清单 v2、RPC v7、management v2 和 upstream_adapter v5。

更新后选择并启用 v0.2.4，现有账号、分组选择和模型设置可以继续使用。

### 当前边界

- 本地测试使用模拟宿主和 BPS，真实账号的模型权限与 `max` 是否可用以 BPS 实际响应为准
- 生成请求需要完整历史
