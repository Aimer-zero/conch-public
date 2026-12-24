<p align="center">
  <img src="src-tauri/icons/conch.svg" width="72" height="72" alt="Conch">
</p>

# Conch 3.0

**English** · [简体中文](README.zh-CN.md) · [Run from source](#run-from-source) · [MPL-2.0](LICENSE)

Conch is a desktop workspace for operating servers, Kubernetes clusters, and databases on macOS, Windows, and Linux. Follow a slow request from a service to a database lock, inspect a pod restart, or compare files across servers in the same window.

You can use the core tools without an AI account. To add an assistant, connect your own model or give an external client scoped access through MCP.

## Investigate a slow login

Open **AI Ops → Slow Trace → Load 800ms Sample**. The built-in sample works without a server, cluster, or model key.

A login took 800 ms. A SQL query ran for over 10 seconds at the same time. Did it hold up the login?

1. Select `UPDATE user_sessions` on the timeline. A row lock held up this operation for **737 ms**, about 92% of the request.
2. Check concurrent SQL activity. The longer query has no matching trace ID. Timing alone cannot establish that it blocked this request.
3. Return to the trace and inspect the table, index, and blocking transaction. On a live system, use that evidence to decide which connection to inspect next.

## Connect your environment

| Task | Where to start |
| --- | --- |
| Work on a server | Create an SSH connection or import `~/.ssh/config`. Verify the host fingerprint, then compare files using split terminals and dual-pane SFTP. |
| Investigate container restarts | Read Docker logs or select a Kubernetes cluster and namespace. Compare pod events and exit reasons with logs from the previous container. |
| Inspect database activity | Connect to MySQL, PostgreSQL, SQLite, ClickHouse, MongoDB, or Redis. Query and diagnostic tools vary by engine. |
| Trace a service failure | Compare HTTP probes, queue backlogs, logs, and metrics. Connect Prometheus, Loki, or Elasticsearch as needed. |
| Check a fleet | Inspect a host group and compare outliers. For changes, configure a health check and rollback command, then verify the first host before proceeding. |

Cluster views depend on your permissions and installed controllers. Some actions require `kubectl` or Helm. Usage and cost views depend on available metrics and pricing data.

## AI, MCP, and local data

- **Choose the scope first.** With MCP enabled, use `conch_inventory` to list authorized resources, `conch_group_triage` to inspect a host group, or `conch_system_triage` to investigate hosts, clusters, databases, and infrastructure together.
- **Review the target.** Policy may allow read-only checks to run automatically. Before approving a change, check the host, cluster, namespace, and command. Use least-privilege accounts for the underlying connections.
- **Protect local data.** Conch uses the system credential store or an encrypted local vault for secrets. Host metadata, history, and conversations may reside in unencrypted local SQLite databases.
- **Check what you share.** Prompts, selected context, screenshots, and tool results may reach the model provider you configure. Review sensitive details, especially in images.

## Run from source

Install Node.js 22.12 or later, pnpm 10.18.3, stable Rust, and the [Tauri 2 prerequisites for your platform](https://v2.tauri.app/start/prerequisites/). From the repository root, run the following commands.

```bash
pnpm install --frozen-lockfile
pnpm desktop:dev
```

**Conch Development** uses a separate application identifier, database, and credential namespace from the installed release. The `pnpm dev` command starts only the frontend. Desktop features such as SSH need the Rust backend.

<details>
<summary>Check the source and build the frontend</summary>

```bash
pnpm check
pnpm build
cargo clippy --locked --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings
```

The frontend build writes to `dist/`. Run `pnpm tauri build` to build the desktop app locally. To build the standalone remote assistance binaries, run `./scripts/build-assist-bins.sh` in a Bash environment.

</details>

## License

Copyright 2026 Conch Contributors

Conch source code is available under the [Mozilla Public License 2.0](LICENSE) (`MPL-2.0`). Third-party components retain their respective licenses.

When distributing an executable, tell recipients how to obtain the corresponding MPL-covered source, including changes to those files. See [Section 3 of the MPL](https://www.mozilla.org/en-US/MPL/2.0/#responsibilities).
