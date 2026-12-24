<p align="center">
  <img src="src-tauri/icons/conch.svg" width="72" height="72" alt="Conch">
</p>

# Conch 3.0

[English](README.md) · **简体中文** · [从源码运行](#从源码运行) · [MPL-2.0](LICENSE)

Conch 是一款运行在 macOS、Windows 和 Linux 上的桌面运维工具。你可以在同一个窗口里连接服务器、查看 Kubernetes 事件、追踪请求，再打开数据库检查锁等待。

日常操作无需配置 AI。需要协助时，可以接入自己的模型，或通过 MCP 让外部客户端在授权范围内查询资源。

## 先看一次慢请求

启动应用，打开 **AI 运维 → 慢请求追踪 → 载入 800ms 示例**。示例使用内置数据，不需要服务器账号、集群或模型密钥。

一条登录请求花了 800 毫秒。数据库里同时有一条跑了 10 秒多的 SQL，它是不是登录慢的原因？

1. 在时间线上选中 `UPDATE user_sessions`。这一步等待行锁用了 **737 毫秒**，占整个请求耗时的 92%。
2. 查看同一时段的其他 SQL。那条更慢的查询缺少本次请求的 Trace ID，不能仅凭时间重合判定它阻塞了登录。
3. 回到请求链路，查看等待的表、索引和阻塞事务。排查真实请求时，可以从这里决定下一步要查哪个连接。

## 连接自己的环境

| 要做的事 | 从哪里开始 |
| --- | --- |
| 登录服务器，修改配置 | 新建 SSH 连接或导入 `~/.ssh/config`。核对主机指纹后，用分屏终端和双栏 SFTP 对照文件。 |
| 排查容器反复重启 | 在 Docker 查看容器日志，或在 Kubernetes 选择集群和命名空间，对照 Pod 事件、退出原因和上一次运行的日志。 |
| 找到慢查询与锁等待 | 连接 MySQL、PostgreSQL、SQLite、ClickHouse、MongoDB 或 Redis，按引擎查看可用的查询和诊断工具。 |
| 追查服务异常 | 将 HTTP 探测、消息积压、日志和指标放在一起看。可按需接入 Prometheus、Loki 和 Elasticsearch。 |
| 检查多台主机 | 按主机组批量巡检，比较异常节点。变更前设置健康检查和回滚命令，先在一台主机上验证。 |

集群视图受当前账号权限和已安装组件限制。部分操作依赖 `kubectl` 或 Helm。资源用量与成本视图需要相应的指标源或价格配置。

## AI、MCP 与本地数据

- **先限定范围。** 启用 MCP 后，可以用 `conch_inventory` 查看获准访问的资源，用 `conch_group_triage` 巡检主机组，用 `conch_system_triage` 联合排查主机、集群、数据库和基础设施。
- **核对变更目标。** 只读检查可按策略自动执行。审批变更时，请核对目标主机、集群、命名空间和实际命令。连接本身也应使用最小权限账号。
- **保护本地数据。** 凭据由系统凭据存储或本地加密保险库管理。主机信息、历史和对话可能保存在未加密的本地 SQLite 数据库中。
- **留意发出的内容。** 启用模型后，提示词、选中的上下文、截图和工具结果可能发送给模型提供方。分享前请检查敏感信息，尤其是截图。

## 从源码运行

准备 Node.js 22.12 或更高版本、pnpm 10.18.3、稳定版 Rust 和对应系统的 [Tauri 2 构建依赖](https://v2.tauri.app/start/prerequisites/)。在源码根目录运行下面两条命令。

```bash
pnpm install --frozen-lockfile
pnpm desktop:dev
```

开发版以 **Conch Development** 启动，与正式版使用不同的应用标识、数据库和凭据空间。`pnpm dev` 只启动前端，SSH 等桌面功能需要 Rust 后端。

<details>
<summary>检查源码与构建前端</summary>

```bash
pnpm check
pnpm build
cargo clippy --locked --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings
```

前端产物位于 `dist/`。桌面应用的本地构建命令是 `pnpm tauri build`。如需独立运行远程协助组件，可在支持 Bash 的环境下执行 `./scripts/build-assist-bins.sh`。

</details>

## 许可证

Copyright 2026 Conch Contributors

Conch 自有源码采用 [Mozilla Public License 2.0](LICENSE)（`MPL-2.0`）。第三方组件保留各自的许可证。

向他人分发可执行文件时，请告知接收者如何获取该版本中受 MPL 约束的源码，包括对这些文件所做的修改。详见 [MPL 第 3 条](https://www.mozilla.org/en-US/MPL/2.0/#responsibilities)。
