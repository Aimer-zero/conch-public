"""Tests for the smoke client using an in-process fake MCP transport."""
import importlib.util
import http.server
import json
import threading
from pathlib import Path
import unittest

spec = importlib.util.spec_from_file_location("check_mcp", Path(__file__).with_name("check-mcp.py"))
smoke = importlib.util.module_from_spec(spec)
spec.loader.exec_module(smoke)


class FakeServer:
    def __init__(self, missing=None, inventory_error=False, write=False):
        self.missing = missing
        self.inventory_error = inventory_error
        self.write = write
        self.calls = []

    def __call__(self, request):
        method = request["method"]
        params = request.get("params", {})
        self.calls.append((method, params))
        if method == "notifications/initialized":
            return None
        if method == "initialize":
            result = {"serverInfo": {"name": "conch"}, "capabilities": {"tools": {}},
                      "instructions": "conch_inventory conch_system_triage conch_trace_diagnose"}
        elif method == "tools/list":
            names = smoke.REQUIRED_TOOLS - {self.missing}
            if self.write:
                names |= {"conch_exec"}
            result = {"tools": [{"name": name} for name in sorted(names)]}
        else:
            name = params["name"]
            failed = name == "conch_db_query" or (name == "conch_inventory" and self.inventory_error)
            result = {"content": [{"type": "text", "text": "fixture data not for logs"}],
                      "isError": failed}
        return {"jsonrpc": "2.0", "id": request["id"], "result": result}


class SmokeTests(unittest.TestCase):
    def test_readonly_contract(self):
        fake = FakeServer()
        smoke.check(fake, isolated=True)
        self.assertEqual([p.get("name") for method, p in fake.calls if method == "tools/call"],
                         ["conch_inventory", "conch_db_connections", "conch_mq_inspect", "conch_db_query"])
        self.assertTrue(all(p.get("arguments") == {} for m, p in fake.calls if m == "tools/call"))

    def test_missing_tool_is_reported(self):
        with self.assertRaisesRegex(smoke.CheckError, "conch_redis_query"):
            smoke.check(FakeServer(missing="conch_redis_query"))

    def test_failed_inventory_does_not_pass(self):
        with self.assertRaisesRegex(smoke.CheckError, "conch_inventory"):
            smoke.check(FakeServer(inventory_error=True))

    def test_isolated_readonly_rejects_advertised_write_tools(self):
        with self.assertRaisesRegex(smoke.CheckError, "write tools"):
            smoke.check(FakeServer(write=True), isolated=True)

    def test_http_transport_round_trip_and_bearer_header(self):
        fake = FakeServer()
        headers_seen = []
        class Handler(http.server.BaseHTTPRequestHandler):
            def do_POST(self):
                headers_seen.append(self.headers.get("Authorization"))
                request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                result = fake(request)
                if result is None:
                    self.send_response(202)
                    self.end_headers()
                    return
                payload = json.dumps(result).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)

            def log_message(self, *_args):
                pass

        with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                port = server.server_address[1]
                smoke.check(smoke.http_transport(f"http://127.0.0.1:{port}/mcp", "fixture-token"),
                            isolated=True)
                self.assertEqual(headers_seen, ["Bearer fixture-token"] * 7)
            finally:
                server.shutdown()
                thread.join(timeout=5)

    def test_http_rejects_nonlocal_or_unsafe_endpoint(self):
        for url in ("http://example.com/mcp", "http://127.0.0.1@evil.invalid/mcp",
                    "http://127.0.0.1/mcp?token=x", "https://example.com/mcp"):
            with self.assertRaises(smoke.CheckError):
                smoke.http_transport(url, "fixture-token")


if __name__ == "__main__":
    unittest.main()
