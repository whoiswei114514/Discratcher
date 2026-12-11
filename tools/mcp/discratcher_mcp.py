#!/usr/bin/env python3
"""Zero-dependency Python 3 stdio <-> Discratcher Streamable-HTTP MCP bridge."""

from __future__ import annotations

import json
import os
import sys
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any

APP_IDENTIFIER = "dev.popcornboom.discratcher"
DEFAULT_MCP_URL = "http://127.0.0.1:47821/mcp"
REQUEST_TIMEOUT_SEC = 300.0


def _bridge_json_paths() -> list[Path]:
    paths: list[Path] = []
    appdata = os.environ.get("APPDATA")
    if appdata:
        paths.append(Path(appdata) / APP_IDENTIFIER / "bridge.json")
    home = Path.home()
    if sys.platform == "darwin":
        paths.append(home / "Library" / "Application Support" / APP_IDENTIFIER / "bridge.json")
    else:
        xdg = os.environ.get("XDG_DATA_HOME")
        base = Path(xdg) if xdg else home / ".local" / "share"
        paths.append(base / APP_IDENTIFIER / "bridge.json")
    return paths


def resolve_mcp_url() -> str:
    """Resolve the Discratcher MCP endpoint dynamically."""
    env_url = os.environ.get("DISCRATCHER_MCP_URL", "").strip()
    if env_url:
        return env_url

    for path in _bridge_json_paths():
        try:
            if not path.is_file():
                continue
            data = json.loads(path.read_text(encoding="utf-8"))
            if isinstance(data, dict):
                mcp_url = data.get("mcpUrl")
                if isinstance(mcp_url, str) and mcp_url.strip():
                    return mcp_url.strip()
                port = data.get("port")
                if isinstance(port, int) and port > 0:
                    return f"http://127.0.0.1:{port}/mcp"
        except Exception:
            continue

    return DEFAULT_MCP_URL


def _write_line(payload: dict[str, Any]) -> None:
    sys.stdout.write(json.dumps(payload, ensure_ascii=False, separators=(",", ":")) + "\n")
    sys.stdout.flush()


def _error_response(req_id: Any, code: int, message: str) -> dict[str, Any]:
    return {
        "jsonrpc": "2.0",
        "id": req_id,
        "error": {
            "code": code,
            "message": message,
        },
    }


def forward_message(raw_line: str, mcp_url: str | None = None) -> dict[str, Any] | None:
    """Parse one JSON-RPC line and forward it via HTTP POST to Discratcher."""
    try:
        msg = json.loads(raw_line)
    except json.JSONDecodeError as exc:
        return _error_response(None, -32700, f"Parse error: {exc}")

    has_id = isinstance(msg, dict) and "id" in msg
    req_id = msg.get("id") if isinstance(msg, dict) else None

    target_url = mcp_url or resolve_mcp_url()
    body = raw_line.encode("utf-8")
    req = urllib.request.Request(
        target_url,
        data=body,
        method="POST",
        headers={
            "Content-Type": "application/json; charset=utf-8",
            "Accept": "application/json, text/event-stream",
        },
    )

    try:
        with urllib.request.urlopen(req, timeout=REQUEST_TIMEOUT_SEC) as resp:
            status = getattr(resp, "status", resp.getcode())
            resp_bytes = resp.read()
            if status == 202 or not resp_bytes.strip():
                return None
            parsed = json.loads(resp_bytes.decode("utf-8"))
            return parsed if isinstance(parsed, dict) else None
    except urllib.error.HTTPError as exc:
        if not has_id:
            return None
        detail = ""
        try:
            detail = exc.read().decode("utf-8", errors="replace").strip()
        except Exception:
            detail = str(exc)
        return _error_response(
            req_id,
            -32001,
            f"Discratcher bridge HTTP {exc.code} at {target_url}: {detail or exc.reason}",
        )
    except (urllib.error.URLError, OSError, TimeoutError) as exc:
        if not has_id:
            return None
        return _error_response(
            req_id,
            -32000,
            f"Discratcher app is not running or bridge unreachable ({target_url}): {exc}. Launch Discratcher and verify the Local Bridge / MCP service is running in Settings.",
        )
    except Exception as exc:
        if not has_id:
            return None
        return _error_response(req_id, -32603, f"Bridge forwarding failed: {exc}")


def main() -> int:
    if hasattr(sys.stdin, "reconfigure"):
        sys.stdin.reconfigure(encoding="utf-8")
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8")

    for line in sys.stdin:
        stripped = line.strip()
        if not stripped:
            continue
        reply = forward_message(stripped)
        if reply is not None:
            _write_line(reply)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
