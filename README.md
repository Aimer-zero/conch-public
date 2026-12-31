<h1 align="center">
  <img src="src-tauri/icons/conch.svg" width="56" height="56" align="absmiddle" alt=""> Conch
</h1>

<p align="center">
  <strong>SSH, Kubernetes, Docker, and databases in one desktop workspace.</strong>
</p>

<p align="center">
  <a href="README.zh-CN.md">简体中文</a> &nbsp;·&nbsp;
  <a href="https://github.com/Aimer-zero/conch-public/releases/tag/v3.0.0-rc.3">3.0 RC3</a> &nbsp;·&nbsp;
  <a href="#try-it-offline">Try it offline</a> &nbsp;·&nbsp;
  <a href="https://github.com/Aimer-zero/conch-public/issues">Feedback</a>
</p>

<p align="center">
  <a href="https://github.com/Aimer-zero/conch-public/releases/download/v3.0.0-rc.3/Conch-3.0.0-rc.3-macos-arm64.dmg"><strong>↓&nbsp;macOS&nbsp;ARM64</strong></a> &nbsp;
  <a href="https://github.com/Aimer-zero/conch-public/releases/download/v3.0.0-rc.3/Conch-3.0.0-rc.3-windows-x64-setup.exe"><strong>↓&nbsp;Windows&nbsp;x64</strong></a> &nbsp;
  <a href="#run-from-source">Linux&nbsp;source</a>
</p>

<p align="center">
  <a href=".github/assets/conch-desktop-en.png">
    <img src=".github/assets/conch-desktop-en.png" alt="The Conch desktop workspace with navigation, the login request timeline, and MySQL lock evidence." width="100%">
  </a>
  <br>
  <sub>Slow Trace · Built-in 800 ms sample</sub>
</p>

> **3.0 RC3 pre-release** · [macOS ZIP](https://github.com/Aimer-zero/conch-public/releases/download/v3.0.0-rc.3/Conch-3.0.0-rc.3-macos-arm64.zip) · [Verify SHA-256](https://github.com/Aimer-zero/conch-public/releases/download/v3.0.0-rc.3/SHA256SUMS.txt)
>
> The Apple Silicon app is ad hoc signed and has not been notarized by Apple. The Windows installer is unsigned. We verified its contents but have not tested installation on Windows.

## Try it offline

**Why did a login take 800 ms?** Try the built-in trace without a server connection or a model key.

Open **AI Ops → Slow Trace → Load 800ms Sample**. In a narrow window, expand **System Triage** first.

The gateway spans the full 800 ms, but only 18 ms belong to the gateway itself. Select `UPDATE user_sessions` to see where **737 ms** went. The statement was waiting for a MySQL row lock. The panel on the right identifies the table, index, and blocking transaction.

Another query ran for 10.42 seconds during the same period. It has no matching trace ID. Timing alone cannot tell you whether it delayed this login.

<details>
<summary>View the timing breakdown up close</summary>

<p align="center">
  <a href=".github/assets/waterfall-en.png">
    <picture>
      <source media="(max-width: 600px)" srcset=".github/assets/waterfall-en-compact.png">
      <img src=".github/assets/waterfall-en.png" alt="Slow Trace sample. The gateway spans 800 ms but accounts for just 18 ms itself. A MySQL row lock takes 737 ms, or 92.1% of the request." width="100%">
    </picture>
  </a>
</p>

</details>

## Everyday tasks

| Task | What to do in Conch |
| --- | --- |
| Check server configuration | Import `~/.ssh/config`, verify host fingerprints, and open split terminals. Compare and sync local and remote directories with dual-pane SFTP. |
| Connect through a bastion | Open **New Host → JumpServer Web**, sign in and select an authorized asset and account. You can grant read-only MCP access from the terminal toolbar. Typing in the terminal or disconnecting revokes the grant. |
| Investigate a restart | Check pod events and exit reasons alongside logs from the previous container in Kubernetes. For Docker, open the container logs directly. |
| Inspect a database or cache | Connect to MySQL, PostgreSQL, SQLite, ClickHouse, MongoDB, or Redis. Query and diagnostic tools vary by engine. |
| Investigate a service outage | Compare HTTP probes, queue backlogs, logs, and metrics. Connect Prometheus, Loki, or Elasticsearch as needed. |
| Check a group of servers | Compare results across hosts. For a rolling change, run it on one host and check its health before proceeding. |
| Get remote help | Share signed-in SSH sessions or eligible MySQL and Redis connections for a limited time. Read-only SSH commands and repeated sampling are optional. Change proposals require separate opt-in and approval for each command by the person sharing the session. |

Cluster views depend on your permissions and installed components. Some actions require `kubectl` or Helm. Usage and cost views depend on metrics or pricing data.

## AI and MCP

The core tools work without AI. Switch to **Agent** in a terminal to ask for guidance or run diagnostics. The Agent pauses if it lacks execution evidence or a change still needs verification.

External AI clients can use MCP to access the resources you authorize. The desktop MCP HTTP server starts manually by default. Initial access is read-only, change proposals are disabled, and production access requires a separate opt-in.

<details>
<summary>Diagnostic tools and data access</summary>

- `conch_inventory` lists resources the client can access.
- `conch_group_triage` checks a group of hosts in parallel and highlights outliers.
- `conch_system_triage` checks hosts, clusters, databases, and infrastructure together.

Before approving changes, check the target environment, resources, and command. Conch stores credentials in the system credential store or an encrypted local vault. Host details, history, and conversations may reside in an unencrypted local SQLite database.

When you use a model, prompts, selected context, screenshots, and tool results may go to your model provider. Check for sensitive information before sharing.

</details>

<details>
<summary>Connect an external AI client over MCP</summary>

1. Open Settings → MCP and choose the environments to share. For HTTP, start the local server.
2. Select Codex, Claude Code, Gemini CLI, Cursor or VS Code and merge the generated settings into the client configuration. Keep the HTTP bearer token private. The headless CLI uses a local process and needs no HTTP token.
3. Reconnect and call `conch_inventory` to check scope. For a slow request, try `conch_trace_diagnose`.

Read-only clients can check RabbitMQ backlog but cannot sample messages. Remote desktop input requires full MCP access and consent from the person sharing the desktop.

</details>

## Run from source

Install Node.js 22.12 or later, pnpm 10.18.3, stable Rust, and the [Tauri 2 prerequisites for your platform](https://v2.tauri.app/start/prerequisites/).

```bash
git clone https://github.com/Aimer-zero/conch-public.git
cd conch-public
pnpm install --frozen-lockfile
pnpm desktop:dev
```

**Conch Development** uses a separate application identifier, database, and credential store. The `pnpm dev` command starts only the frontend. Desktop features like SSH need the Rust backend.

<details>
<summary>Check the code and build the desktop app</summary>

```bash
pnpm check
pnpm build
cargo clippy --locked --all-targets --manifest-path src-tauri/Cargo.toml -- -D warnings
pnpm tauri build
```

The frontend build goes into `dist/`. To build the remote assistance tools separately, run `./scripts/build-assist-bins.sh` in Bash.

</details>

## Community links

[LINUX DO](https://linux.do/)

## License

Conch is available under the [Mozilla Public License 2.0](LICENSE). Third-party components retain their own licenses.

When distributing executables, tell recipients how to obtain the corresponding MPL-covered source, including your modifications to those files. See [MPL section 3](https://www.mozilla.org/en-US/MPL/2.0/#responsibilities).

Copyright 2026 Conch Contributors
