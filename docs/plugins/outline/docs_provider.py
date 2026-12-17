#!/usr/bin/env python3
"""Stdlib-only JSON-RPC 2.0 stdio [docs] provider for Outline."""

from __future__ import annotations

from datetime import datetime
import json
import os
import re
import sys
import urllib.error
import urllib.request

DEFAULT_API_URL = "https://app.getoutline.com/api"
TIMEOUT_SECS = 20
TAGS = re.compile(r"</?b>")


def api_base() -> str:
    return (os.environ.get("OUTLINE_API_URL") or DEFAULT_API_URL).rstrip("/")


def web_origin(base: str) -> str:
    return base[:-4] if base.endswith("/api") else base


def full_url(path: str | None, origin: str) -> str | None:
    if not path:
        return None
    if path.startswith(("http://", "https://")):
        return path
    return f"{origin}/{path.lstrip('/')}"


def parse_ts(value: str | None) -> int | None:
    if not value:
        return None
    try:
        return int(datetime.fromisoformat(value.replace("Z", "+00:00")).timestamp())
    except ValueError:
        return None


def outline_post(endpoint: str, payload: dict) -> dict:
    key = os.environ.get("OUTLINE_API_KEY", "").strip()
    if not key:
        raise RuntimeError("OUTLINE_API_KEY is not set")
    url = f"{api_base()}/{endpoint}"
    req = urllib.request.Request(
        url,
        data=json.dumps(payload).encode("utf-8"),
        headers={
            "Authorization": f"Bearer {key}",
            "Content-Type": "application/json",
            "Accept": "application/json",
        },
        method="POST",
    )
    try:
        with urllib.request.urlopen(req, timeout=TIMEOUT_SECS) as resp:
            return json.loads(resp.read().decode("utf-8"))
    except urllib.error.HTTPError as e:
        raise RuntimeError(f"Outline API {endpoint} failed with HTTP {e.code}") from None
    except urllib.error.URLError as e:
        raise RuntimeError(f"Outline API {endpoint} unreachable: {e.reason}") from None


def handle_search(params: dict) -> dict:
    query = str(params.get("query") or "").strip()
    limit = max(1, min(int(params.get("limit") or 10), 50))
    if not query:
        return {"hits": []}
    data = outline_post("documents.search", {"query": query, "limit": limit})
    origin = web_origin(api_base())
    hits = []
    for entry in data.get("data") or []:
        doc = entry.get("document") or {}
        doc_id = doc.get("id")
        title = doc.get("title")
        if not doc_id or not title:
            continue
        col = (doc.get("collection") or {}).get("name") if isinstance(doc.get("collection"), dict) else None
        ctx = entry.get("context")
        snippet = TAGS.sub("", ctx).strip() if isinstance(ctx, str) and ctx.strip() else None
        hits.append(
            {
                "id": doc_id,
                "title": title,
                "collection": col,
                "url": full_url(doc.get("url"), origin),
                "snippet": snippet,
                "updated": parse_ts(doc.get("updatedAt")),
            }
        )
    return {"hits": hits[:limit]}


def handle_get(params: dict) -> dict:
    doc_id = str(params.get("id") or "").strip()
    if not doc_id:
        raise RuntimeError("Missing document id")
    data = outline_post("documents.info", {"id": doc_id})
    doc = data.get("data") or {}
    if not doc.get("id"):
        raise RuntimeError(f"Document {doc_id} not found")
    origin = web_origin(api_base())
    col = (doc.get("collection") or {}).get("name") if isinstance(doc.get("collection"), dict) else None
    return {
        "id": doc["id"],
        "title": doc.get("title") or doc_id,
        "collection": col,
        "url": full_url(doc.get("url"), origin),
        "markdown": doc.get("text") or "",
        "updated": parse_ts(doc.get("updatedAt")),
    }


def main() -> None:
    for stream in (sys.stdin, sys.stdout):
        if hasattr(stream, "reconfigure"):
            stream.reconfigure(encoding="utf-8")
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            msg = json.loads(line)
        except json.JSONDecodeError:
            continue
        if "id" not in msg:
            continue
        req_id = msg["id"]
        method = msg.get("method")
        params = msg.get("params") or {}
        try:
            if method == "docs/search":
                reply = {"jsonrpc": "2.0", "id": req_id, "result": handle_search(params)}
            elif method == "docs/get":
                reply = {"jsonrpc": "2.0", "id": req_id, "result": handle_get(params)}
            else:
                reply = {
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": {"code": -32601, "message": f"Unknown method {method}"},
                }
        except Exception as e:
            reply = {
                "jsonrpc": "2.0",
                "id": req_id,
                "error": {"code": -32000, "message": str(e)},
            }
        sys.stdout.write(json.dumps(reply) + "\n")
        sys.stdout.flush()


if __name__ == "__main__":
    main()
