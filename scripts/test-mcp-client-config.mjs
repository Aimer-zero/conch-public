import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import test from "node:test";
import { buildClientSnippet } from "../src/lib/mcpClientConfig.ts";

const url = "http://127.0.0.1:38921/mcp";
const token = "test-token-not-a-credential";
const auth = { Authorization: `Bearer ${token}` };

test("Codex produces native TOML with a real parsed Authorization header", () => {
  const snippet = buildClientSnippet("codex", url, token);
  const python = process.env.PYTHON || (process.platform === "win32" ? "python" : "python3");
  const result = spawnSync(python, ["-c", "import json, sys, tomllib; print(json.dumps(tomllib.loads(sys.stdin.read())))"], { input: snippet, encoding: "utf8" });
  assert.equal(result.status, 0, "Python 3.11+ is required to parse TOML");
  assert.deepEqual(JSON.parse(result.stdout).mcp_servers.conch, {
    url, http_headers: auth, tool_timeout_sec: 90,
  });
});

test("Gemini streamable HTTP uses httpUrl and does not bypass approvals", () => {
  assert.deepEqual(JSON.parse(buildClientSnippet("gemini", url, token)).mcpServers.conch, {
    httpUrl: url, headers: auth, timeout: 90000, trust: false,
  });
});

test("Cursor and VS Code preserve distinct JSON configuration structures", () => {
  assert.deepEqual(JSON.parse(buildClientSnippet("cursor", url, token)).mcpServers.conch, {
    url, headers: auth,
  });
  assert.deepEqual(JSON.parse(buildClientSnippet("generic", url, token)).servers.conch, {
    type: "http", url, headers: auth,
  });
});

test("Claude Code produces a POSIX-quoted HTTP command", () => {
  assert.equal(
    buildClientSnippet("claude", url, token),
    `claude mcp add --transport http conch '${url}' --header 'Authorization: Bearer ${token}'`,
  );
  assert.equal(
    buildClientSnippet("claude", url, "a'b"),
    `claude mcp add --transport http conch '${url}' --header 'Authorization: Bearer a'"'"'b'`,
  );
});

test("Existing stdio and headless client formats remain available", () => {
  assert.deepEqual(JSON.parse(buildClientSnippet("stdio", url, token)).mcpServers.conch.args,
    ["-y", "mcp-remote", url, "--header", `Authorization: Bearer ${token}`]);
  assert.deepEqual(JSON.parse(buildClientSnippet("headless", url, token)).mcpServers.conch.args, ["mcp-serve"]);
  assert.ok(buildClientSnippet("codex", "", "").includes("<YOUR_CONCH_MCP_TOKEN>"));
});
