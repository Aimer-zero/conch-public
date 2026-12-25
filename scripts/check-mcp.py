#!/usr/bin/env python3
"""Read-only Conch MCP smoke test; never prints credentials or inventory data.

Run against a local desktop MCP endpoint, or launch an isolated headless binary
for CI. No database queries, shell commands, or broker message sampling.
"""
import argparse
import getpass
import http.client
import json
import os
from pathlib import Path
import queue
import subprocess
import sys
import tempfile
import threading
from urllib.parse import urlsplit

PROTOCOL = "2025-03-26"
MAX_RESPONSE = 2 * 1024 * 1024
REQUIRED_TOOLS = {
    "conch_inventory", "conch_system_triage", "conch_trace_diagnose",
    "conch_db_connections", "conch_db_query", "conch_redis_query", "conch_mq_inspect",
}
WRITE_TOOLS = {"conch_exec", "conch_db_execute", "conch_redis_execute"}


class CheckError(Exception):
    """A safe diagnostic message containing no raw service response."""


def rpc(method, request_id=None, params=None):
    message = {"jsonrpc": "2.0", "method": method}
    if request_id is not None:
        message["id"] = request_id
    if params is not None:
        message["params"] = params
    return message


def result_of(response, request_id, label):
    if not isinstance(response, dict) or response.get("id") != request_id or "error" in response:
        raise CheckError(f"{label}: invalid JSON-RPC result or server error")
    result = response.get("result")
    if not isinstance(result, dict):
        raise CheckError(f"{label}: missing result")
    return result


def check(transport, isolated=False):
    init = result_of(transport(rpc("initialize", 1, {
        "protocolVersion": PROTOCOL,
        "capabilities": {},
        "clientInfo": {"name": "conch-mcp-smoke", "version": "1.0"},
    })), 1, "initialize")
    if init.get("serverInfo", {}).get("name") != "conch" or "tools" not in init.get("capabilities", {}):
        raise CheckError("initialize: expected Conch with tools capability")
    instructions = init.get("instructions", "")
    if not isinstance(instructions, str) or not all(name in instructions for name in (
        "conch_inventory", "conch_system_triage", "conch_trace_diagnose"
    )):
        raise CheckError("initialize: missing operations workflow guidance")
    print("PASS initialize: Conch diagnostic entry points advertised")
    transport(rpc("notifications/initialized"))
    tools = result_of(transport(rpc("tools/list", 2, {})), 2, "tools/list").get("tools")
    if not isinstance(tools, list):
        raise CheckError("tools/list: missing tools array")
    names = {item.get("name") for item in tools if isinstance(item, dict)}
    missing = REQUIRED_TOOLS - names
    if missing:
        raise CheckError("tools/list: missing " + ", ".join(sorted(missing)))
    if isolated and names & WRITE_TOOLS:
        raise CheckError("tools/list: read-only fixture exposed write tools")
    print(f"PASS tools/list: {len(tools)} tools, all required diagnostic names present")
    for request_id, name in enumerate(("conch_inventory", "conch_db_connections", "conch_mq_inspect"), 3):
        result = result_of(transport(rpc("tools/call", request_id, {
            "name": name, "arguments": {},
        })), request_id, name)
        if result.get("isError") or not isinstance(result.get("content"), list) or not result["content"]:
            raise CheckError(f"{name}: tool failed; inspect Conch MCP logs locally for details")
        print(f"PASS {name}: returned a result (contents withheld)")
    error = result_of(transport(rpc("tools/call", 6, {
        "name": "conch_db_query", "arguments": {},
    })), 6, "invalid arguments")
    if error.get("isError") is not True:
        raise CheckError("invalid arguments: expected tool error, not a successful query")
    print("PASS invalid arguments: refused query without connection ID")


def http_transport(url, token):
    parsed = urlsplit(url)
    if (parsed.scheme != "http" or parsed.hostname not in ("127.0.0.1", "::1", "localhost")
            or parsed.username or parsed.password or parsed.query or parsed.fragment):
        raise CheckError("Use a local loopback HTTP endpoint, e.g. http://127.0.0.1:38921/mcp")
    if not token or any(ord(char) < 32 or ord(char) == 127 for char in token):
        raise CheckError("A valid Conch bearer token is required")
    # No redirects or proxy: the token is sent only to the chosen local listener.
    def send(message):
        conn = http.client.HTTPConnection(parsed.hostname, parsed.port or 80, timeout=30)
        try:
            conn.request("POST", parsed.path or "/mcp", body=json.dumps(message), headers={
                "Authorization": "Bearer " + token,
                "Content-Type": "application/json",
                "Accept": "application/json, text/event-stream",
                "MCP-Protocol-Version": PROTOCOL,
            })
            response = conn.getresponse()
            if response.status == 401 or response.status == 403:
                raise CheckError(f"HTTP {response.status}: check the token or MCP policy")
            if "id" not in message and response.status == 202:
                return None
            if response.status != 200:
                raise CheckError(f"HTTP {response.status}: check Conch endpoint and server status")
            data = response.read(MAX_RESPONSE + 1)
            if len(data) > MAX_RESPONSE:
                raise CheckError("MCP response exceeded smoke-test limit")
            return json.loads(data)
        except CheckError:
            raise
        except (OSError, http.client.HTTPException, ValueError):
            raise CheckError("Local MCP connection or JSON response failed; check the server is running") from None
        finally:
            conn.close()
    return send


def check_stdio(binary):
    with tempfile.TemporaryDirectory(prefix="conch-mcp-smoke-") as tmp:
        root = Path(tmp)
        kube = root / "kubeconfig"
        kube.write_text("apiVersion: v1\nkind: Config\nclusters: []\ncontexts: []\nusers: []\n")
        env = dict(os.environ, HOME=tmp, USERPROFILE=tmp, XDG_CONFIG_HOME=tmp,
                   XDG_DATA_HOME=tmp, APPDATA=tmp, LOCALAPPDATA=tmp, KUBECONFIG=str(kube),
                   CONCH_DATA_DIR=tmp)
        process = subprocess.Popen([
            str(Path(binary).resolve()), "mcp-serve", "--transport", "stdio",
            "--data-dir", tmp, "--envs", "dev", "--access-level", "readonly", "--no-local",
        ], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
           text=True, encoding="utf-8", env=env)
        received = queue.Queue()
        def read_lines():
            for line in process.stdout:
                received.put(line)
            received.put(None)
        threading.Thread(target=read_lines, daemon=True).start()

        def send(message):
            try:
                process.stdin.write(json.dumps(message) + "\n")
                process.stdin.flush()
                if "id" not in message:
                    return None
                line = received.get(timeout=30)
                if line is None or len(line) > MAX_RESPONSE:
                    raise CheckError("Headless MCP stopped or returned an oversized response")
                return json.loads(line)
            except (OSError, ValueError, queue.Empty):
                raise CheckError("Headless MCP response failed or timed out") from None
        try:
            check(send, isolated=True)
        finally:
            process.stdin.close()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--url", default="http://127.0.0.1:38921/mcp")
    mode.add_argument("--stdio", metavar="CONCH_BINARY", help="launch an isolated read-only headless instance")
    parser.add_argument("--token-env", default="CONCH_MCP_TOKEN", help="bearer token environment variable; otherwise prompt")
    args = parser.parse_args()
    try:
        if args.stdio:
            check_stdio(args.stdio)
        else:
            token = os.environ.get(args.token_env) or getpass.getpass("Conch MCP token: ")
            check(http_transport(args.url, token))
    except (CheckError, OSError, ValueError, EOFError) as error:
        print("FAIL:", error if isinstance(error, CheckError) else "Could not start or connect to MCP", file=sys.stderr)
        return 1
    print("MCP smoke test passed. Agent tool-choice behavior and live infrastructure diagnosis are separate tests.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
