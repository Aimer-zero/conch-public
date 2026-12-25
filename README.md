<h1 align="center">
  <img src="src-tauri/icons/conch.svg" width="56" height="56" align="absmiddle" alt=""> Conch
</h1>

<p align="center">
  <strong>SSH, Kubernetes, Docker, and databases in one desktop workspace.</strong>
</p>

<p align="center">
  <a href="README.zh-CN.md">简体中文</a> &nbsp;·&nbsp;
  <a href="https://github.com/Aimer-zero/conch-public/releases/tag/v3.0.0-rc.1">3.0 RC1</a> &nbsp;·&nbsp;
  <a href="#try-it-offline">Try it offline</a> &nbsp;·&nbsp;
  <a href="https://github.com/Aimer-zero/conch-public/issues">Feedback</a>
</p>

<p align="center">
  <a href="https://github.com/Aimer-zero/conch-public/releases/download/v3.0.0-rc.1/Conch-3.0.0-rc.1-macos-arm64.zip"><strong>↓&nbsp;macOS&nbsp;ARM64</strong></a> &nbsp;
  <a href="https://github.com/Aimer-zero/conch-public/releases/download/v3.0.0-rc.1/Conch-3.0.0-rc.1-windows-x64-setup.exe"><strong>↓&nbsp;Windows&nbsp;x64</strong></a> &nbsp;
  <a href="#run-from-source">Linux&nbsp;source</a>
</p>

<p align="center">
  <a href=".github/assets/conch-desktop-en.png">
    <img src=".github/assets/conch-desktop-en.png" alt="The Conch desktop workspace with navigation, the login request timeline, and MySQL lock evidence." width="100%">
  </a>
  <br>
  <sub>Slow Trace · Development preview</sub>
</p>

> **Downloads are for 3.0.0-rc.1.** The screenshots show a newer waterfall layout. The Apple Silicon app has an ad hoc signature and has not been notarized. The Windows installer is unsigned. We checked its contents but have not tested installation on Windows. [Verify SHA-256](https://github.com/Aimer-zero/conch-public/releases/download/v3.0.0-rc.1/SHA256SUMS.txt)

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
      <img src=".github/assets/waterfall-en.png" alt="Development preview of Slow Trace. The gateway spans 800 ms but accounts for just 18 ms itself. A MySQL row lock takes 737 ms, or 92.1% of the request." width="100%">
    </picture>
  </a>
</p>

</details>

## Everyday tasks

| Task | What to do in Conch |
| --- | --- |
| Check server configuration | Import `~/.ssh/config`, verify host fingerprints, and open split terminals. Compare and sync local and remote directories with dual-pane SFTP. |
| Investigate a restart | Check pod events and exit reasons alongside logs from the previous container in Kubernetes. For Docker, open the container logs directly. |
| Inspect a database or cache | Connect to MySQL, PostgreSQL, SQLite, ClickHouse, MongoDB, or Redis. Query and diagnostic tools vary by engine. |
| Investigate a service outage | Compare HTTP probes, queue backlogs, logs, and metrics. Connect Prometheus, Loki, or Elasticsearch as needed. |
| Check a group of servers | Compare results across hosts. For a rolling change, run it on one host and check its health before proceeding. |
| Get remote help | Choose which SSH sessions or database connections to share, set a time limit, and allow read-only diagnostics. Disconnect at any time. |

Cluster views depend on your permissions and installed components. Some actions require `kubectl` or Helm. Usage and cost views depend on metrics or pricing data.

## AI and MCP

The core tools work without AI. You can connect your own model or give an MCP client access to selected resources.

The desktop MCP server starts manually by default. Initial access is read-only, change proposals are disabled, and production access requires a separate opt-in.

<details>
<summary>Diagnostic tools and data access</summary>

- `conch_inventory` lists resources the client can access.
- `conch_group_triage` checks a group of hosts in parallel and highlights outliers.
- `conch_system_triage` checks hosts, clusters, databases, and infrastructure together.

Before approving changes, check the target environment, resources, and command. Conch stores credentials in the system credential store or an encrypted local vault. Host details, history, and conversations may reside in an unencrypted local SQLite database.

When you use a model, prompts, selected context, screenshots, and tool results may go to your model provider. Check for sensitive information before sharing.

</details>

### Connect an external AI agent and verify MCP

These setup improvements apply to the current source/development build, not the previously published RC1 installer.

In **Settings → MCP → External client setup**, select the actual client format: Codex (TOML), Claude Code (POSIX CLI command), Cursor (JSON), Gemini CLI (Streamable HTTP JSON) or VS Code (JSON). Merge the generated entry into your existing client configuration and reconnect. Do not overwrite other MCP servers or share the bearer token. Headless and stdio bridge examples are also available; adjust executable paths for your OS. A loopback address is only reachable from a client running on, or explicitly connected to, this machine.

To verify connection, tool discovery and read-only calls independently of any model, run from the source checkout with Python 3.11+:

```bash
python3 scripts/check-mcp.py --url http://127.0.0.1:38921/mcp
```

The script prompts for the bearer token (or reads `CONCH_MCP_TOKEN`), checks initialize, tools/list, inventory, database and MQ connection lists and a deliberately incomplete query. It does not print credentials or connection data, query records, execute shell commands or sample messages. For CI or local tests with an existing headless build, `python3 scripts/check-mcp.py --stdio /path/to/conch` uses an isolated temporary data directory and read-only mode.

Once connected, ask an agent to use `conch_inventory` to identify authorized assets, then `conch_system_triage` (a cross-layer incident) or `conch_trace_diagnose` (a particular slow request). MongoDB uses `conch_db_query` with read-only JSON, Redis uses `conch_redis_query`, and RabbitMQ uses `conch_mq_inspect` for statistics. RabbitMQ message retrieval changes queue state even when requeued, so message sampling is not exposed by this read-only MCP path.

Tool choice depends on the client. Compare the server logs for an explicit MCP call and a fresh-session natural-language incident prompt. A successful protocol smoke test is not a claim of live diagnosis accuracy or testing every client.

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

## License

Conch is available under the [Mozilla Public License 2.0](LICENSE). Third-party components retain their own licenses.

When distributing executables, tell recipients how to obtain the corresponding MPL-covered source, including your modifications to those files. See [MPL section 3](https://www.mozilla.org/en-US/MPL/2.0/#responsibilities).

Copyright 2026 Conch Contributors
