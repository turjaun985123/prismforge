#!/usr/bin/env python3
"""Headless MCP stdio smoke for release binaries.

Usage: mcp-smoke.py <binary> [mcp-args...]
Spawns `<binary> mcp` (or given args, e.g. `--mcp` for the IDE
binary), then checks initialize, tools/list count, open_example
and render_preview (real PNG image content) over newline-delimited
JSON-RPC. Exits non-zero on any mismatch.
"""
import base64
import json
import subprocess
import sys

EXPECTED_TOOLS = 35


def main() -> int:
    if len(sys.argv) < 2:
        print("usage: mcp-smoke.py <binary> [mcp-args...]", file=sys.stderr)
        return 2
    binary = sys.argv[1]
    args = sys.argv[2:] or ["mcp"]
    proc = subprocess.Popen(
        [binary, *args],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )

    def request(req_id, method, params):
        proc.stdin.write(
            json.dumps(
                {"jsonrpc": "2.0", "id": req_id, "method": method, "params": params}
            )
            + "\n"
        )
        proc.stdin.flush()
        line = proc.stdout.readline()
        if not line:
            raise AssertionError(f"no response to {method}; stderr: {proc.stderr.read()}")
        msg = json.loads(line)
        assert msg.get("id") == req_id, f"{method}: bad id in {msg}"
        assert "result" in msg, f"{method}: error response {msg}"
        return msg["result"]

    try:
        init = request(
            1,
            "initialize",
            {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": {"name": "release-smoke", "version": "0"},
            },
        )
        assert init["protocolVersion"] == "2025-03-26", init
        proc.stdin.write(
            json.dumps({"jsonrpc": "2.0", "method": "notifications/initialized"}) + "\n"
        )
        proc.stdin.flush()

        tools = request(2, "tools/list", {})["tools"]
        names = [t["name"] for t in tools]
        assert len(names) == EXPECTED_TOOLS, f"{len(names)} tools: {names}"
        for needed in ("open_example", "render_preview", "screenshot_ide"):
            assert needed in names, f"missing tool {needed}"

        opened = request(
            3,
            "tools/call",
            {"name": "open_example", "arguments": {"name": "warp"}},
        )
        assert opened["isError"] is False, opened

        preview = request(
            4,
            "tools/call",
            {"name": "render_preview", "arguments": {"width": 320, "height": 180}},
        )
        assert preview["isError"] is False, preview
        content = preview["content"][0]
        assert content["type"] == "image", content
        assert content["mimeType"] == "image/png", content
        png = base64.b64decode(content["data"])
        assert png[:8] == b"\x89PNG\r\n\x1a\n", "preview is not a PNG"
        assert len(png) > 1000, f"preview PNG suspiciously small: {len(png)} bytes"
    finally:
        proc.stdin.close()
        proc.wait(timeout=30)
    print(f"mcp smoke ok: {binary} {' '.join(args)} ({EXPECTED_TOOLS} tools)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
