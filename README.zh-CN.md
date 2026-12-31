<h1 align="center">
  <img src="src-tauri/icons/conch.svg" width="56" height="56" align="absmiddle" alt=""> Conch
</h1>

<p align="center">
  <strong>SSH 终端、Kubernetes、Docker 和数据库，都在一个窗口里。</strong>
</p>

<p align="center">
  <a href="README.md">English</a> &nbsp;·&nbsp;
  <a href="https://github.com/Aimer-zero/conch-public/releases/tag/v3.0.0-rc.3">3.0 RC3</a> &nbsp;·&nbsp;
  <a href="#离线体验">离线体验</a> &nbsp;·&nbsp;
  <a href="https://github.com/Aimer-zero/conch-public/issues">反馈问题</a>
</p>

<p align="center">
  <a href="https://github.com/Aimer-zero/conch-public/releases/download/v3.0.0-rc.3/Conch-3.0.0-rc.3-macos-arm64.dmg"><strong>↓&nbsp;macOS&nbsp;ARM64</strong></a> &nbsp;
  <a href="https://github.com/Aimer-zero/conch-public/releases/download/v3.0.0-rc.3/Conch-3.0.0-rc.3-windows-x64-setup.exe"><strong>↓&nbsp;Windows&nbsp;x64</strong></a> &nbsp;
  <a href="#从源码运行">Linux&nbsp;源码</a>
</p>

<p align="center">
  <a href=".github/assets/conch-desktop-zh.png">
    <img src=".github/assets/conch-desktop-zh.png" alt="Conch 慢请求追踪工作区，左侧是导航，中间是登录请求时间线，右侧是 MySQL 行锁证据。" width="100%">
  </a>
  <br>
  <sub>慢请求追踪 · 内置 800 毫秒示例</sub>
</p>

> **3.0 RC3 候选版** · [macOS ZIP](https://github.com/Aimer-zero/conch-public/releases/download/v3.0.0-rc.3/Conch-3.0.0-rc.3-macos-arm64.zip) · [核对 SHA-256](https://github.com/Aimer-zero/conch-public/releases/download/v3.0.0-rc.3/SHA256SUMS.txt)
>
> macOS 版适用于 Apple 芯片，使用临时签名，未经 Apple 公证。Windows 安装包未签名，已解包核验，尚未在 Windows 上实机安装。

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
      <img src=".github/assets/waterfall-zh.png" alt="慢请求追踪示例，网关总耗时 800 ms，自身只占 18 ms。MySQL 等待行锁耗时 737 ms，占整个请求的 92.1%。" width="100%">
    </picture>
  </a>
</p>

</details>

## 日常运维

| 场景 | 在 Conch 里怎么做 |
| --- | --- |
| 对照服务器配置 | 导入 `~/.ssh/config`，核对主机指纹，在分屏终端里查看配置。用双栏 SFTP 比较和同步本地与远端目录。 |
| 通过堡垒机连接 | 打开「新建主机 → JumpServer Web」，登录后选择获授权的资产和账号。可在终端工具栏单独开启 MCP 只读访问，手动输入或断开连接即撤销。 |
| 查容器重启原因 | 在 Kubernetes 中对照 Pod 事件、退出原因和上一次运行的容器日志。Docker 容器也可以直接查看日志。 |
| 排查数据库与缓存 | 连接 MySQL、PostgreSQL、SQLite、ClickHouse、MongoDB 或 Redis。各引擎提供的查询和诊断工具不同。 |
| 排查服务异常 | 对照 HTTP 探测结果、消息积压、日志与指标。可接入 Prometheus、Loki 和 Elasticsearch。 |
| 巡检一组主机 | 比较各节点的检查结果。批量变更时，先在一台主机上执行并验证健康状态，再继续其余节点。 |
| 远程协助 | 选择已登录的 SSH 会话或允许共享的 MySQL、Redis 连接，设置有效期。可单独开启 SSH 只读命令和连续采样。变更提案需另行开启，由被协助方逐条审批。 |

集群视图取决于账号权限和已安装的组件。部分操作需要 `kubectl` 或 Helm。用量与成本视图依赖指标源或价格配置。

## AI 与 MCP

日常运维无需配置 AI。在终端切换到 **Agent**，可以咨询操作步骤或让它执行排查。缺少执行证据或变更尚未验证时，Agent 会暂停并提示你核实。

外部 AI 客户端可通过 MCP 在授权范围内调用 Conch。桌面端 MCP HTTP 服务默认手动启动，初始权限为只读，变更提案默认关闭。访问生产环境需要单独授权。

<details>
<summary>查看诊断工具和数据范围</summary>

- `conch_inventory` 列出当前获准访问的资源。
- `conch_group_triage` 并发检查一组主机，找出异常节点。
- `conch_system_triage` 联合排查主机、集群、数据库和基础设施。

批准变更前，请核对目标环境、资源和实际命令。凭据由系统凭据存储或本地加密保险库管理。主机信息、历史和对话可能保存在未加密的本地 SQLite 数据库中。

启用模型后，提示词、选中的上下文、截图和工具结果可能发送给模型提供方。分享前请检查敏感信息。

</details>

<details>
<summary>如何通过 MCP 接入外部 AI 客户端</summary>

1. 打开「设置 → MCP」，选择允许访问的环境。使用 HTTP 时，先启动本地服务。
2. 选择 Codex、Claude Code、Gemini CLI、Cursor 或 VS Code，将配置合入对应客户端。HTTP 配置含访问令牌，请勿分享。无窗口 CLI 通过本机进程连接，无需 HTTP 令牌。
3. 重新连接，调用 `conch_inventory` 核对授权范围。查询慢请求可用 `conch_trace_diagnose`。

只读模式下可以查看 RabbitMQ 积压，不能采样队列消息。远程桌面输入需要 MCP 完全访问权限及对方授权。

</details>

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

## 友情链接

[LINUX DO](https://linux.do/)

## 许可证

Conch 自有源码采用 [Mozilla Public License 2.0](LICENSE)。第三方组件保留各自的许可证。

分发可执行文件时，请告知接收者如何获取对应版本中受 MPL 约束的源码及其修改。详见 [MPL 第 3 条](https://www.mozilla.org/en-US/MPL/2.0/#responsibilities)。

Copyright 2026 Conch Contributors
