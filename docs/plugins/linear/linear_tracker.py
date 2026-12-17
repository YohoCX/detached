#!/usr/bin/env python3
"""Detached tracker plugin for Linear over stdio JSON-RPC 2.0 (stdlib only, uses LINEAR_API_KEY)."""

from datetime import datetime
import json
import os
import sys
import urllib.error
import urllib.request

API_URL = os.environ.get("LINEAR_API_URL", "https://api.linear.app/graphql")
DEFAULT_QUERY = os.environ.get("LINEAR_DEFAULT_QUERY", "assignee:me state:open")

ISSUE_FIELDS = """
id identifier title description url updatedAt priorityLabel
state { id name type }
assignee { name }
creator { name }
team { key }
labels { nodes { name } }
"""


def gql(query, variables=None):
    key = os.environ.get("LINEAR_API_KEY", "").strip()
    if not key:
        raise RuntimeError("LINEAR_API_KEY is not set")
    payload = json.dumps({"query": query, "variables": variables or {}}).encode("utf-8")
    req = urllib.request.Request(
        API_URL,
        data=payload,
        headers={
            "Authorization": key,
            "Content-Type": "application/json",
            "Accept": "application/json",
        },
        method="POST",
    )
    try:
        with urllib.request.urlopen(req, timeout=25) as resp:
            body = json.loads(resp.read().decode("utf-8"))
    except urllib.error.HTTPError as e:
        detail = e.read().decode("utf-8", errors="replace").strip()
        raise RuntimeError(f"Linear HTTP {e.code}: {detail or e.reason}") from None
    except urllib.error.URLError as e:
        raise RuntimeError(f"Linear request failed: {e.reason}") from None
    if body.get("errors"):
        msgs = [e.get("message", "GraphQL error") for e in body["errors"]]
        raise RuntimeError("; ".join(msgs))
    return body.get("data") or {}


def to_category(state_type):
    if state_type in ("triage", "backlog", "unstarted"):
        return "todo"
    if state_type == "started":
        return "inProgress"
    if state_type in ("completed", "canceled"):
        return "done"
    return "unknown"


def unix_ts(iso):
    if not iso:
        return 0
    try:
        return int(datetime.fromisoformat(iso.replace("Z", "+00:00")).timestamp())
    except ValueError:
        return 0


def format_issue(node, comments=None):
    state = node.get("state") or {}
    labels = [n["name"] for n in (node.get("labels") or {}).get("nodes") or [] if n.get("name")]
    return {
        "key": node["identifier"],
        "summary": node.get("title") or "",
        "status": state.get("name") or "",
        "statusId": state.get("id") or "",
        "statusCategory": to_category(state.get("type")),
        "issueType": labels[0] if labels else "Issue",
        "priority": node.get("priorityLabel") or None,
        "assignee": (node.get("assignee") or {}).get("name"),
        "reporter": (node.get("creator") or {}).get("name"),
        "project": (node.get("team") or {}).get("key") or "",
        "description": node.get("description") or "",
        "comments": comments or [],
        "webUrl": node.get("url") or "",
        "updated": unix_ts(node.get("updatedAt")),
    }


def parse_filter(raw):
    text = (raw or "").strip() or DEFAULT_QUERY
    flt = {}
    free = []
    for tok in text.split():
        low = tok.lower()
        if low == "assignee:me":
            flt["assignee"] = {"isMe": {"eq": True}}
        elif low == "state:open":
            flt["state"] = {"type": {"nin": ["completed", "canceled"]}}
        elif low in ("state:done", "state:closed"):
            flt["state"] = {"type": {"in": ["completed", "canceled"]}}
        elif low.startswith("team:") or low.startswith("project:"):
            val = tok.split(":", 1)[1]
            if val:
                flt["team"] = {"key": {"eqIgnoreCase": val}}
        else:
            free.append(tok)
    if free:
        flt["title"] = {"containsIgnoreCase": " ".join(free)}
    return flt


def verify():
    data = gql("{ viewer { name email } }")
    v = data.get("viewer") or {}
    user = v.get("name") or v.get("email") or ""
    return {"ok": bool(user), "user": user}


def projects():
    data = gql("{ teams { nodes { key name } } }")
    nodes = (data.get("teams") or {}).get("nodes") or []
    return {
        "projects": [
            {"key": t["key"], "name": t["name"], "issueTypes": ["Issue"]} for t in nodes
        ]
    }


def search(params):
    limit = max(1, min(int(params.get("limit") or 50), 100))
    cursor = params.get("cursor") or None
    flt = parse_filter(params.get("query"))
    data = gql(
        f"""
        query($first: Int!, $after: String, $filter: IssueFilter) {{
          issues(first: $first, after: $after, filter: $filter, orderBy: updatedAt) {{
            nodes {{ {ISSUE_FIELDS} }}
            pageInfo {{ hasNextPage endCursor }}
          }}
        }}
        """,
        {"first": limit, "after": cursor, "filter": flt},
    )
    conn = data.get("issues") or {}
    info = conn.get("pageInfo") or {}
    return {
        "issues": [format_issue(n) for n in conn.get("nodes") or []],
        "nextCursor": info.get("endCursor") if info.get("hasNextPage") else None,
    }


def fetch_issue(key):
    data = gql(
        f"""
        query($id: String!) {{
          issue(id: $id) {{
            {ISSUE_FIELDS}
            team {{ id key states {{ nodes {{ id name type position }} }} }}
            comments {{ nodes {{ id body createdAt user {{ name }} }} }}
          }}
        }}
        """,
        {"id": key},
    )
    node = data.get("issue")
    if not node:
        raise RuntimeError(f"Issue {key} not found")
    return node


def issue(params):
    node = fetch_issue(params["key"])
    comments = [
        {
            "id": c["id"],
            "author": (c.get("user") or {}).get("name") or "",
            "body": c.get("body") or "",
            "created": unix_ts(c.get("createdAt")),
        }
        for c in (node.get("comments") or {}).get("nodes") or []
    ]
    states = sorted(
        ((node.get("team") or {}).get("states") or {}).get("nodes") or [],
        key=lambda s: s.get("position", 0),
    )
    transitions = [
        {
            "id": s["id"],
            "name": s["name"],
            "toStatus": s["name"],
            "toStatusId": s["id"],
            "toCategory": to_category(s.get("type")),
        }
        for s in states
    ]
    return {"issue": format_issue(node, comments), "transitions": transitions}


def boards(params):
    project = (params.get("project") or "").strip()
    data = gql("{ teams { nodes { id key name } } }")
    nodes = (data.get("teams") or {}).get("nodes") or []
    out = []
    for t in nodes:
        if project and t["key"].lower() != project.lower():
            continue
        out.append({"id": t["id"], "name": t["name"], "kind": "kanban", "project": t["key"]})
    return {"boards": out}


def board(params):
    team_id = params["board"]
    data = gql(
        f"""
        query($id: String!) {{
          team(id: $id) {{
            states {{ nodes {{ id name type position }} }}
            activeCycle {{ id name startsAt endsAt }}
            issues(first: 100, orderBy: updatedAt) {{
              nodes {{ {ISSUE_FIELDS} }}
            }}
          }}
        }}
        """,
        {"id": team_id},
    )
    team = data.get("team")
    if not team:
        raise RuntimeError(f"Team {team_id} not found")
    states = sorted(
        (team.get("states") or {}).get("nodes") or [],
        key=lambda s: s.get("position", 0),
    )
    columns = [
        {"name": s["name"], "statuses": [s["id"], s["name"]], "min": None, "max": None}
        for s in states
    ]
    cycle = team.get("activeCycle")
    sprint = (
        {
            "id": cycle["id"],
            "name": cycle.get("name") or "Active cycle",
            "startDate": cycle.get("startsAt"),
            "endDate": cycle.get("endsAt"),
        }
        if cycle
        else None
    )
    issues = [format_issue(n) for n in (team.get("issues") or {}).get("nodes") or []]
    return {"sprint": sprint, "columns": columns, "issues": issues}


def transition(params):
    node = fetch_issue(params["key"])
    want = (params.get("to") or "").strip().lower()
    states = ((node.get("team") or {}).get("states") or {}).get("nodes") or []
    match = next(
        (s for s in states if s["id"].lower() == want or s["name"].lower() == want),
        None,
    )
    if not match:
        names = ", ".join(s["name"] for s in states)
        raise RuntimeError(f"Unknown state {params.get('to')!r}. Available: {names}")
    gql(
        """
        mutation($id: String!, $stateId: String!) {
          issueUpdate(id: $id, input: { stateId: $stateId }) { success }
        }
        """,
        {"id": node["id"], "stateId": match["id"]},
    )
    return {
        "key": node["identifier"],
        "status": match["name"],
        "statusCategory": to_category(match.get("type")),
    }


def comment(params):
    body = (params.get("body") or "").strip()
    if not body:
        raise RuntimeError("Comment body cannot be empty")
    node = fetch_issue(params["key"])
    data = gql(
        """
        mutation($issueId: String!, $body: String!) {
          commentCreate(input: { issueId: $issueId, body: $body }) {
            success
            comment { id }
          }
        }
        """,
        {"issueId": node["id"], "body": body},
    )
    cid = ((data.get("commentCreate") or {}).get("comment") or {}).get("id") or ""
    return {"id": cid, "key": node["identifier"]}


def assign(params):
    node = fetch_issue(params["key"])
    to = params.get("to")
    if to == "me":
        viewer = (gql("{ viewer { id name } }").get("viewer")) or {}
        assignee_id = viewer.get("id")
        assignee_name = viewer.get("name")
    elif to == "none":
        assignee_id = None
        assignee_name = None
    else:
        raise RuntimeError(f"Unsupported assignee target {to!r}")
    gql(
        """
        mutation($id: String!, $assigneeId: String) {
          issueUpdate(id: $id, input: { assigneeId: $assigneeId }) { success }
        }
        """,
        {"id": node["id"], "assigneeId": assignee_id},
    )
    return {"key": node["identifier"], "assignee": assignee_name}


def create(params):
    project = (params.get("project") or "").strip()
    summary = (params.get("summary") or "").strip()
    description = params.get("description") or ""
    if not project or not summary:
        raise RuntimeError("project and summary are required")
    teams = (gql("{ teams { nodes { id key } } }").get("teams") or {}).get("nodes") or []
    team = next((t for t in teams if t["key"].lower() == project.lower()), None)
    if not team:
        raise RuntimeError(f"Unknown Linear team {project!r}")
    data = gql(
        """
        mutation($teamId: String!, $title: String!, $description: String) {
          issueCreate(input: { teamId: $teamId, title: $title, description: $description }) {
            success
            issue { identifier url state { name } }
          }
        }
        """,
        {"teamId": team["id"], "title": summary, "description": description or None},
    )
    created = (data.get("issueCreate") or {}).get("issue") or {}
    return {
        "key": created.get("identifier") or "",
        "status": (created.get("state") or {}).get("name") or "",
        "webUrl": created.get("url") or "",
    }


HANDLERS = {
    "tracker/verify": lambda _: verify(),
    "tracker/projects": lambda _: projects(),
    "tracker/search": search,
    "tracker/issue": issue,
    "tracker/boards": boards,
    "tracker/board": board,
    "tracker/transition": transition,
    "tracker/comment": comment,
    "tracker/assign": assign,
    "tracker/create": create,
}


def main():
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            req = json.loads(line)
        except json.JSONDecodeError:
            continue
        if "id" not in req:
            continue
        req_id = req["id"]
        method = req.get("method", "")
        params = req.get("params") or {}
        try:
            handler = HANDLERS.get(method)
            if not handler:
                raise RuntimeError(f"Unknown method {method}")
            reply = {"jsonrpc": "2.0", "id": req_id, "result": handler(params)}
        except Exception as e:
            reply = {"jsonrpc": "2.0", "id": req_id, "error": {"code": -32000, "message": str(e)}}
        sys.stdout.write(json.dumps(reply) + "\n")
        sys.stdout.flush()


if __name__ == "__main__":
    main()
