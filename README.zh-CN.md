<h1 align="center">
  <img src="src-tauri/icons/conch.svg" width="56" height="56" align="absmiddle" alt=""> Conch
</h1>

<p align="center">
  <strong>SSH 终端、Kubernetes、Docker 和数据库，都在一个窗口里。</strong>
</p>

<p align="center">
  <a href="README.md">English</a> &nbsp;·&nbsp;
  <a href="https://github.com/Aimer-zero/conch-public/releases/tag/v3.0.0-rc.1">3.0 RC1</a> &nbsp;·&nbsp;
  <a href="#离线体验">离线体验</a> &nbsp;·&nbsp;
  <a href="https://github.com/Aimer-zero/conch-public/issues">反馈问题</a>
</p>

<p align="center">
  <a href="https://github.com/Aimer-zero/conch-public/releases/download/v3.0.0-rc.1/Conch-3.0.0-rc.1-macos-arm64.zip"><strong>↓&nbsp;macOS&nbsp;ARM64</strong></a> &nbsp;
  <a href="https://github.com/Aimer-zero/conch-public/releases/download/v3.0.0-rc.1/Conch-3.0.0-rc.1-windows-x64-setup.exe"><strong>↓&nbsp;Windows&nbsp;x64</strong></a> &nbsp;
  <a href="#从源码运行">Linux&nbsp;源码</a>
</p>

<p align="center">
  <a href=".github/assets/conch-desktop-zh.png">
    <img src=".github/assets/conch-desktop-zh.png" alt="Conch 慢请求追踪工作区，左侧是导航，中间是登录请求时间线，右侧是 MySQL 行锁证据。" width="100%">
  </a>
  <br>
  <sub>慢请求追踪 · 开发版预览</sub>
</p>

> **当前下载为 3.0.0-rc.1 候选版**，上图的排版调整仅在开发版可用。macOS 版适用于 Apple 芯片，使用临时签名，未经公证。Windows 版未签名，已解包校验，尚未实机安装。[核对 SHA-256](https://github.com/Aimer-zero/conch-public/releases/download/v3.0.0-rc.1/SHA256SUMS.txt)

## 离线体验

**一次登录用了 800 毫秒，慢在哪儿？** 你可以用内置示例自己查，无需连接服务器或配置模型。

打开 **AI 运维 → 慢请求追踪 → 载入 800ms 示例**。窗口较窄时，先展开「全栈诊断」。

网关记录的 800 毫秒包含所有下游调用。网关自身只用了 18 毫秒。选中 `UPDATE user_sessions`，右侧就能看到等待的表、索引和阻塞事务。这次请求有 **737 毫秒** 用在了等待 MySQL 行锁上。

同一时段还有一条查询跑了 10.42 秒。它没有这次登录的 Trace ID，单凭时间重合，无法认定它拖慢了登录。

<details>
<summary>放大查看每一步的耗时</summary>

<p align="center">
  <a href=".github/assets/waterfall-zh.png">
    <picture>
      <source media="(max-width: 600px)" srcset=".github/assets/waterfall-zh-compact.png">
      <img src=".github/assets/waterfall-zh.png" alt="开发版慢请求追踪，网关总耗时 800 ms，自身只占 18 ms。MySQL 等待行锁耗时 737 ms，占整个请求的 92.1%。" width="100%">
    </picture>
  </a>
</p>

</details>

## 日常运维

| 场景 | 在 Conch 里怎么做 |
| --- | --- |
| 对照服务器配置 | 导入 `~/.ssh/config`，核对主机指纹，在分屏终端里查看配置。用双栏 SFTP 比较和同步本地与远端目录。 |
| 查容器重启原因 | 在 Kubernetes 中对照 Pod 事件、退出原因和上一次运行的容器日志。Docker 容器也可以直接查看日志。 |
| 排查数据库与缓存 | 连接 MySQL、PostgreSQL、SQLite、ClickHouse、MongoDB 或 Redis。各引擎提供的查询和诊断工具不同。 |
| 排查服务异常 | 对照 HTTP 探测结果、消息积压、日志与指标。可接入 Prometheus、Loki 和 Elasticsearch。 |
| 巡检一组主机 | 比较各节点的检查结果。批量变更时，先在一台主机上执行并验证健康状态，再继续其余节点。 |
| 远程协助 | 选择允许检查的 SSH 会话或数据库连接，设置只读诊断和有效期，随时断开协助。 |

集群视图取决于账号权限和已安装的组件。部分操作需要 `kubectl` 或 Helm。用量与成本视图依赖指标源或价格配置。

## AI 与 MCP

日常运维无需配置 AI。你可以接入自己的模型，也可以让 MCP 客户端在授权范围内调用 Conch。

桌面端 MCP 默认不自动启动，初始权限为只读，变更提案默认关闭。访问生产环境需要单独授权。

<details>
<summary>查看诊断工具和数据范围</summary>

- `conch_inventory` 列出当前获准访问的资源。
- `conch_group_triage` 并发检查一组主机，找出异常节点。
- `conch_system_triage` 联合排查主机、集群、数据库和基础设施。

批准变更前，请核对目标环境、资源和实际命令。凭据由系统凭据存储或本地加密保险库管理。主机信息、历史和对话可能保存在未加密的本地 SQLite 数据库中。

启用模型后，提示词、选中的上下文、截图和工具结果可能发送给模型提供方。分享前请检查敏感信息。

</details>

### 接入外部 AI 并验证 MCP

以下接入改进适用于当前源码开发版，尚不包含在已发布的 RC1 安装包中。

打开「设置 → MCP → 外部客户端一键接入」，选择对应格式：Codex（TOML）、Claude Code（POSIX 命令）、Cursor（JSON）、Gemini CLI（Streamable HTTP JSON）或 VS Code（JSON）。将生成的配置合并到客户端已有配置，再重新连接。不要覆盖其他 MCP 服务器或分享 Bearer Token。也支持 Headless 和 stdio 桥接示例，按操作系统调整可执行文件路径。本机回环地址只能由能够访问该电脑的客户端连接。

在源码目录使用 Python 3.11+，无需模型即可检查连接、工具发现与只读调用：

```bash
python3 scripts/check-mcp.py --url http://127.0.0.1:38921/mcp
```

脚本会安全提示输入令牌（或读取环境变量 `CONCH_MCP_TOKEN`），检查 initialize、工具列表、资产目录、数据库及 MQ 连接列表，以及缺少必要参数的查询是否被拒绝。不会打印凭据或连接数据，不会查询业务记录、执行 Shell 命令或采样消息。如已构建 headless 可执行程序，可运行 `python3 scripts/check-mcp.py --stdio /path/to/conch`，使用隔离临时目录和只读权限，不读写常用应用数据。

连接后建议先通过 `conch_inventory` 发现资产，再使用 `conch_system_triage` 排查跨层故障，或 `conch_trace_diagnose` 追踪具体慢请求。MongoDB 使用 `conch_db_query` 的只读 JSON 接口，Redis 使用 `conch_redis_query`，RabbitMQ 使用 `conch_mq_inspect` 查看队列统计。RabbitMQ 消息读取后重新入队仍会改变队列状态，因此只读 MCP 不允许对其采样消息。

外部 AI 如何选择工具取决于客户端。可对比一次显式 MCP 调用与新会话自然语言故障排查时的 Conch 调用日志。协议自检通过不代表已经验证真实故障诊断准确率或所有客户端。

## 从源码运行

准备 Node.js 22.12 或更高版本、pnpm 10.18.3、稳定版 Rust 和对应平台的 [Tauri 2 构建依赖](https://v2.tauri.app/start/prerequisites/)。

```bash
git clone https://github.com/Aimer-zero/conch-public.git
cd conch-public
pnpm install --frozen-lockfile
pnpm desktop:dev
```

**Conch Development** 使用独立的应用标识、数据库和凭据空间。`pnpm dev` 只启动前端，SSH 等桌面功能需要 Rust 后端。

<details>
<summary>检查代码和构建桌面应用</summary>

```bash
pnpm check
pnpm build
cargo clippy --locked --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings
pnpm tauri build
```

前端产物位于 `dist/`。如需单独构建远程协助组件，可在 Bash 环境下运行 `./scripts/build-assist-bins.sh`。

</details>

## 许可证

Conch 自有源码采用 [Mozilla Public License 2.0](LICENSE)。第三方组件保留各自的许可证。

分发可执行文件时，请告知接收者如何获取对应版本中受 MPL 约束的源码及其修改。详见 [MPL 第 3 条](https://www.mozilla.org/en-US/MPL/2.0/#responsibilities)。

Copyright 2026 Conch Contributors
