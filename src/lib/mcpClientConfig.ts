// Client-specific syntax only. All clients share Conch's MCP implementation.
export type ClientTab = "claude" | "cursor" | "codex" | "gemini" | "generic" | "headless" | "stdio";

const DEFAULT_URL = "http://127.0.0.1:38921/mcp";
const DEFAULT_TOKEN = "<YOUR_CONCH_MCP_TOKEN>";

function posixQuote(value: string): string {
  return "'" + value.replace(/'/g, "'\"'\"'") + "'";
}

function jsonConfig(value: object): string {
  return JSON.stringify(value, null, 2);
}

// JSON basic-string escapes are valid TOML escapes for these URL/header strings.
// TOML additionally forbids an unescaped DEL control character.
function tomlString(value: string): string {
  return JSON.stringify(value).replace(/\u007f/g, "\\u007f");
}

export function buildClientSnippet(tab: ClientTab, url: string, token: string): string {
  const endpoint = url || DEFAULT_URL;
  const authorization = `Bearer ${token || DEFAULT_TOKEN}`;
  const headers = { Authorization: authorization };

  switch (tab) {
    case "claude":
      return `claude mcp add --transport http conch ${posixQuote(endpoint)} --header ${posixQuote(`Authorization: ${authorization}`)}`;
    case "cursor":
      return jsonConfig({ mcpServers: { conch: { url: endpoint, headers } } });
    case "codex":
      return [
        "[mcp_servers.conch]",
        `url = ${tomlString(endpoint)}`,
        `http_headers = { Authorization = ${tomlString(authorization)} }`,
        // System triage may take 75s and Remote Assist inspection up to 85s.
        "tool_timeout_sec = 90",
      ].join("\n");
    case "gemini":
      return jsonConfig({
        mcpServers: { conch: { httpUrl: endpoint, headers, timeout: 90000, trust: false } },
      });
    case "generic":
      // VS Code's mcp.json uses "servers", not the Codex TOML or Cursor JSON format.
      return jsonConfig({ servers: { conch: { type: "http", url: endpoint, headers } } });
    case "headless":
      return jsonConfig({
        mcpServers: {
          conch: {
            command: "/Applications/Conch.app/Contents/MacOS/conch",
            args: ["mcp-serve"],
          },
        },
      });
    case "stdio":
      return jsonConfig({
        mcpServers: {
          conch: {
            command: "npx",
            args: ["-y", "mcp-remote", endpoint, "--header", `Authorization: ${authorization}`],
          },
        },
      });
  }
}
