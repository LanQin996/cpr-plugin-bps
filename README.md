# CPR BPS 原生插件

Rust 原生插件，使用宿主受管的 WebSocket 或 HTTP/SSE 直接连接 BPS。**不依赖 Go、`bps-local`、本地 HTTP 服务或其他桥接进程。**

```text
Responses 客户端 → Codex Proxy RS → 本插件 → BPS（WebSocket / HTTP/SSE）
                      │              │
                  Key / ACL / 租约   请求编码、工具转换、OAuth
                  计量 / 代理        事件校验、历史回放
```

## 实现范围

- HTTP `POST` + SSE 与 WebSocket `response.create` 可切换，共用 Excel 客户端 profile 和 OAuth 认证
- 优先复用宿主已有 OpenAI OAuth 账号，无需重新登录，沿用原账号代理和宿主凭据刷新
- 安装即启用，管理页面提供宿主账号选择、模型设置、取消接入和上游传输切换
- 独立 BPS 设备授权、PKCE 验证和 OAuth 文件导入作为可选备用方式
- 多账号：按所选账号和模型接入，不改变现有 Key 权限
- Responses 文本、完整历史、加密推理状态、配置更新、HTTPS 图片输入
- function/custom/namespace 工具目录、`run_officejs` 信封、原生 `update_plan` 适配
- 按请求启用 BPS 原生文本网页搜索，保留搜索事件、来源和引用；支持 `parallel_tool_calls`
- 工具调用只交回客户端，不执行 OfficeJS、Shell 或任何工具代码
- 工具终态校验、按 Key/账号/凭据版本/会话隔离的有界原生回放缓存
- `json_object` / `json_schema`：先缓冲最终文本，再校验和重建事件；不是上游 constrained decoding
- 流式 SSE 与 `stream:false` 最终 JSON、用量/缓存/推理 Token、唯一终态与连接回收
- BPS 控制帧、私有 cursor 过滤；握手拒绝、流内失败、断连与取消不自动重放

## 兼容要求

- 宿主声明范围：`>=3.33.0, <4.0.0`；还需支持清单 v2、RPC v7、`upstream_adapter` v5、`model_catalog` v2
- SDK 和打包 CLI 固定于 `codex-proxy-rs` 提交 `9b4a042be5c96e66e635d5af76047e9e3cbee462`
- GitHub Release 安装包平台为 Linux x86_64、Linux aarch64，以包内 target 为准
- Windows 可编译和测试源码，但当前官方宿主打包合同不支持 Windows 安装包

Issue #278 发布时的 `v3.14.0` 不等于当前插件合同。本插件没有宣称兼容早期 RPC。

## 安装和配置

安装包从本仓库的 [GitHub Releases](https://github.com/LanQin996/cpr-plugin-bps/releases/latest) 下载，不是 Actions 附件或 GitHub 自动生成的 Source code。也可在宿主中选择 GitHub 来源 `LanQin996/cpr-plugin-bps` 安装。

1. 安装与宿主运行平台匹配的 `.tar.gz` 并接受完整信任，空配置即可启用。
2. 打开插件的 **BPS 账号管理** 页面，点击 **选择分组和账号**。
3. 同时勾选多个分组和任意单账号，按 **分组成员 ∪ 单账号** 的并集启用。可以选择分组 A 的全部账号，再单独选择分组 B 的 b1，不会启用 b2，重复账号只计算一次。
4. 确认“最终生效”的账号列表和数量，点击 **应用选择**，无需重新登录、创建占位账号或填写 JSON。
5. 取消某个分组不会清除独立勾选的单账号。清空选择并应用可恢复所有宿主账号的原通道，原登录状态保持不变，独立 BPS 账号不受影响。

单账号列表包含无分组账号，显示“无分组”标记。未填写账号名称时依次显示邮箱、账号 ID，不要求先创建分组。账号成员关系使用宿主账号管理页返回的 `groups`，与宿主页面保持一致。

分组选择按保存时的成员展开，只接入启用的 OpenAI OAuth 账号，不修改宿主账号或分组的启用状态。新增、移出分组的账号不会在后台自动接管，分组成员变化后刷新页面并重新应用选择。保存前后端重新读取目录并计算并集，模型设置保留已接入账号的原值。

修改配置并保存成功后，插件通过一次只读状态查询让宿主重新打开管理页。未更改配置时重复保存沿用当前会话。自动刷新未完成时，可以点击宿主页面右上角的刷新按钮。保存冲突会显示在原表单中。

复用模式每次生成从宿主读取当前所选账号的 OAuth，核对凭据 revision，不将 Token 复制到插件状态，不修改宿主 AT/RT。宿主按原有机制刷新凭据，账号代理和 Key 权限继续由宿主控制。插件只读取账号目录供选择，执行时才读取该账号的凭据，不读取本机 Codex 文件或浏览器登录信息。

宿主 OAuth 可以尝试 BPS，但 BPS 是否接受其 app/scope、账号和模型权限仍以真实返回为准。授权被拒绝时显示上游原因，不自动跳转登录或覆盖原账号。切换到 BPS 后建议新建会话，不能复用原通道的 `previous_response_id`。

### BPS 上游传输

要验证某个账号的模型权限，请在 **BPS 账号管理 → 目标账号 → 测试** 选择已配置的模型，按需填写测试消息和推理强度，再点 **发送测试**。推理强度留空时不向 BPS 发送该字段。回复或错误会显示在弹窗内，无需提供 API Key。此操作通过所选账号的代理发一次真实的 HTTP/SSE 请求，会消耗额度，不修改配置，也不验证 WebSocket、客户端 Key 权限或宿主选号。

在 **BPS 账号管理 → BPS 上游传输** 选择 **WebSocket** 或 **HTTP / SSE**，再点 **保存传输**。设置覆盖当前插件实例的所有 BPS 账号。也可在实例配置中设置 `"transport": "http_sse"` 或 `"transport": "websocket"`，缺省使用 WebSocket，以兼容已有实例。

两种传输使用相同的账号、代理、模型、历史和工具协议。客户端仍调用宿主 `/v1/responses`，可按需选择流式 SSE 或 `stream:false`。HTTP/SSE 使用 JSON POST，按需读取上游事件流。WebSocket 使用由宿主管理的 Upgrade，并为每次生成附加独立的请求 ID 和 resume token。

传输固定于本次执行，插件不会在失败后切换传输或重放。HTTP 200 和 WebSocket 101 表示连接已建立，生成仍需要有效的 Responses 终态。上游 HTTP 拒绝保留实际状态，SSE 流内失败、无终态断流和取消均按失败处理。

### 独立 BPS 授权（可选）

需要独立 Excel/BPS OAuth 时，选择 **独立 BPS 授权 → 获取设备码**，然后在浏览器完成授权。插件会自动检查授权结果、创建宿主占位账号并接入。也可选择 **导入文件**，直接选择独立 BPS OAuth JSON，不需要粘贴 JSON 或填写账号 ID。

独立账号名称可选，默认模型预填原项目示例 `gpt-6-astra`，不是权限探测结果。两种模式都可在“模型设置”填写自己有权使用的模型，每行一个。最多接入 256 个账号，其中独立 OAuth 最多 16 个，每个账号最多 16 个模型。相同凭据来源和模型列表的账号共用适配声明，最多 16 种组合，注册和目录各不超过 64 KiB。

已接入的账号可在 **模型设置** 中添加 `gpt-6.2-astra` 和 `gpt-6.2-sol`。这两个模型支持 `low`、`medium`、`high`、`xhigh` 和 `max`，默认 `medium`。插件原样发送模型 ID 和 `max` 档，`ultra` 会被拒绝。账号权限和 BPS 是否接受 `max` 以实际响应为准。

授权成功会自动保存当前插件配置并重新打开管理页。如果授权已保存但接入未完成，点击“继续接入”可恢复，不会重新创建已记录的宿主账号。创建结果未知时只查询匹配操作的账号，不盲目重复创建。

升级自 v0.1.0 时保留已有账号映射和 OAuth。新建或尚未配置的实例使用 `{}` 即可启用，然后从页面接入。原来的 CLI 登录仍可管理已接入账号。

自动创建的宿主账号使用不可解析的 `bps-plugin.invalid` 占位地址，真实 OAuth 只放在插件私有状态。账号参与宿主选号、ACL 和租约，BPS 出站由本插件执行。不要对占位账号运行原生连通性测试或模型探测。停用或卸载插件前，先停用相关账号并排空请求。

Key 的现有分组权限不会自动放宽。如果某个 Key 仅绑定固定账号组，仍需通过宿主常规权限管理将 BPS 账号纳入可用组。保持默认 `upstream` / `reject` 绑定，适配模型目录不支持带 Key/账号组条件的适配器绑定。

### 代理

生成请求经 `host.upstream.websocket.*` 或 `host.upstream.http.*`，优先使用所选宿主账号的代理，未绑定代理时使用部署默认出口。代理失败不回退直连。设备授权使用部署默认出口。

## CLI 登录（可选）

将下面的 `INSTANCE_ID` 替换为宿主实际插件实例 ID。多个账号时加 `--account YOUR_HOST_ACCOUNT_ID`，只有一个时可省略。

```bash
codex-proxy-rs plugin INSTANCE_ID login-start --account YOUR_HOST_ACCOUNT_ID
```

打开输出的授权 URL，输入设备码并在浏览器批准。按输出的轮询间隔执行：

```bash
codex-proxy-rs plugin INSTANCE_ID login-poll --account YOUR_HOST_ACCOUNT_ID
codex-proxy-rs plugin INSTANCE_ID status --account YOUR_HOST_ACCOUNT_ID
```

`login-poll` 每次查询一次，待批准时可再次执行；授权流程 15 分钟有效。不输出 Access Token 或 Refresh Token，也不读取浏览器凭据、Codex 的 `auth.json` 或系统凭据库。

也可以通过 `import-oauth --oauth '<JSON>'` 导入已授权的独立 BPS OAuth 文档。参数是 **JSON 内容，不是文件路径**；不要将真实文档写进脚本、Git 或共享日志，优先使用设备授权以避免 Shell 历史暴露。支持顶层 `access_token` 或 `tokens.access_token`，不能同时出现；不接受 API Key 代替 OAuth。

```bash
codex-proxy-rs plugin INSTANCE_ID logout --account YOUR_HOST_ACCOUNT_ID
```

独立 BPS OAuth 保存在插件私有 `oauth` 状态命名空间，按宿主账号隔离并使用版本 CAS。宿主备份也可能包含这些敏感数据，应按凭据保护。独立授权模式和参考项目一样，**不自动使用 Refresh Token 刷新**，AT 到期后需重新授权或导入。复用宿主账号模式使用宿主当前凭据和刷新机制，不使用上述独立 OAuth 状态。`status` 只检查本地元数据，不证明 BPS 生成权限。

## 请求示例

客户端调用宿主，不直接访问 BPS：

```bash
curl -N "$CPR_BASE_URL/v1/responses" \
  -H "Authorization: Bearer $CPR_API_KEY" \
  -H 'Content-Type: application/json' \
  -d '{"model":"YOUR_AUTHORIZED_MODEL_ID","input":"只回复 OK","stream":true,"reasoning":{"effort":"medium"}}'
```

不支持 `previous_response_id` / `item_reference`；每轮提交完整历史。进程内回放缓存上限为 1024 条 / 16 MiB，重启后可以从完整的客户端工具调用和结果重建传输历史。回放绑定 Key、账号、宿主凭据版本、BPS OAuth 版本与 Token 摘要。会话使用 `session_id`、`prompt_cache_key` 和首项历史共同划分；没有稳定会话标识且首项完全相同的请求无法区分为两个会话，调用方应提供稳定标识。

其他限制：

- BPS 内部接口及模型权限可能变化；OAuth 成功、WS 握手 101、HTTP 200 都不是生成成功，必须检查终态
- `tool_choice` 支持 `auto` / `none`。声明 `{"type":"web_search","external_web_access":true}` 或省略 `external_web_access` 可启用 BPS 服务端文本搜索。插件保留上游提供的搜索事件、来源、引用和后续请求提交的搜索历史
- `external_web_access:false` 按搜索关闭处理。域名过滤、地理位置、非默认搜索上下文和图片搜索会返回参数错误。搜索关闭时，上游若返回搜索事件或搜索结果项，插件会终止转发
- `parallel_tool_calls:true` 允许本轮返回多个独立客户端工具调用。未指定时沿用串行模式，每轮最多返回一个客户端工具调用。其余已知但未接入的托管工具会在协议提示中说明
- 图片仅支持无嵌入凭据的 HTTPS URL；不支持 data/base64、文件 ID、原始图片托管
- GPT-6.2 的 reasoning 档位为 `low`、`medium`、`high`、`xhigh`，超出范围的档位会报错。其他模型沿用插件已有映射，`minimal` / `none` 归为 `low`，`max` / `ultra` 等归为 `xhigh`
- BPS 上游不接受的客户端字段按参考项目白名单处理；不承诺 temperature、service_tier 等字段生效
- 不支持 background、WebSocket 预热、自动重连或断点续传；每次生成独立发起 HTTP 请求或建立 WebSocket
- 单个上游事件不超过约 16 MiB，编码后的事件还受宿主 RPC 分块和信用窗口限制；默认 SDK 单块预算 1 MiB
- 用量只提交上游已知数值，未知保持未知；费用由宿主价格配置计算，不代表 BPS 官方账单

## 开发与打包

使用 Rust **1.99.1**、Node.js **24+**、pnpm **10.33.2**，依赖分别由 `Cargo.lock` 和 `frontend/pnpm-lock.yaml` 固定，无 Go 构建步骤。

```bash
cargo fmt --check
cargo clippy --all-targets --all-features --locked -- -D warnings
cargo test --locked
pnpm --dir frontend install --frozen-lockfile
pnpm --dir frontend build
pnpm --dir frontend exec playwright install chromium
pnpm --dir frontend test
```

使用 Python 3.11+ 和同提交的官方 CLI 打包，不手写包摘要或平台元数据：

```bash
rustup target add x86_64-unknown-linux-gnu
python scripts/package.py --target x86_64-unknown-linux-gnu --install-cli
```

上述普通构建需要对应平台的链接工具。在 Windows 上交叉构建 Linux，另准备 `cargo-zigbuild` 和 Zig（也可使用 Python `ziglang` 包）：

```bash
cargo install cargo-zigbuild --locked
python -m pip install ziglang
python scripts/package.py --target x86_64-unknown-linux-gnu --zig --install-cli
```

`--zig` 使用 glibc 2.28 基线；输出在 `dist/`，包括 `.tar.gz` 和 `.sha256`。脚本不会安装插件到宿主，也不会修改宿主账号、启用配置或发布 Release。CI 配置提供三个平台的原生构建任务；本地交叉编译不等于已在对应系统运行验证。

构建后可运行 `python scripts/verify_packages.py`，核对归档摘要、包内资源、二进制架构及其与当前默认 `target/` 构建产物的一致性。

### 发布到 GitHub

普通 main / PR 构建只做检查和上传 Actions 附件，不创建 Release。推送与 `Cargo.toml`、`plugin.json` 版本一致的 `v<version>` 标签，才会触发 `.github/workflows/release.yml`：

1. 校验标签与源码版本，分别检查、测试和构建两个 Linux 平台
2. 校验两个 `.tar.gz`、两个 `.sha256` 和包内架构、摘要
3. 创建草稿并上传完整附件，全部成功后公开 Release

无预发行后缀的标签发布为正式版并设置 Latest；含后缀的标签发布为预发行版。手动重跑时必须选择已有版本标签，不能选择 main。已公开版本不会被覆盖；只有未公开的草稿允许补传附件。发布说明位于 `release/notes.md`。

## 源码入口

| 路径 | 职责 |
| --- | --- |
| `plugin.json` / `src/lib.rs` | 能力、私有状态和 `PluginBuilder` 注册 |
| `src/auth.rs` | 设备授权、PKCE、导入、有效期和状态 CAS |
| `src/management/` | 页面接口、可恢复自动建号和本实例配置发布 |
| `frontend/` | Vue 管理页、公开宿主桥、主题组件与模拟预览 |
| `src/adapter.rs` / `src/sse.rs` | 两种 BPS 传输、认证头、SSE 增量解码与连接生命周期 |
| `src/protocol/` | BPS 请求、工具信封、历史、结构化输出和终态转换 |
| `src/events.rs` | Responses wire、标准事实、用量和失败 |
| `tests/` | 纯协议与真实插件子进程的模拟宿主测试 |
| `scripts/package.py` | 编译和官方 CLI 打包 |

移植来源及原有许可说明见 `NOTICE` 和 `licenses/bps-local.txt`。参考源码保存在本地忽略目录 `.references/`，不参与构建或运行。

测试中的宿主和 BPS 数据均为模拟夹具，不使用真实账号。真实 BPS 授权、模型生成、目标宿主安装和费用验证仍需在实际部署中验收。

页面采用官方 `@codex-proxy/ui` v0.8.0 和宿主桥 v2。`pnpm --dir frontend dev` 提供本地模拟预览，明确标记模拟数据，正式安装包不会安装模拟宿主。浏览器测试覆盖宿主账号接入与取消、空状态、设备码、文件导入、模型设置、退出、错误和深色窄屏布局。
