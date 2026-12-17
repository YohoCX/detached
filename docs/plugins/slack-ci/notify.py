import json
import os
import sys
import urllib.request


def main() -> int:
    webhook = os.environ.get("SLACK_WEBHOOK_URL", "").strip()
    if not webhook:
        print("SLACK_WEBHOOK_URL is not set", file=sys.stderr)
        return 1

    ev = json.load(sys.stdin)
    p = ev["pipeline"]
    jobs = ", ".join(j["name"] for j in p.get("failedJobs", [])) or "unknown"
    sha = ev.get("sha", "")[:7]
    text = (
        f":red_circle: *{ev.get('repoName', '')}* `{ev.get('branch', '')}` "
        f"(`{sha}`) failed in {jobs}: <{p.get('url', '')}|#{p['id']}>"
    )
    req = urllib.request.Request(
        webhook,
        data=json.dumps({"text": text}).encode(),
        headers={"Content-Type": "application/json"},
    )
    with urllib.request.urlopen(req, timeout=10):
        print(
            json.dumps(
                {
                    "notice": {
                        "level": "info",
                        "title": f"Notified Slack for #{p['id']}",
                        "url": p.get("url") or None,
                    }
                }
            )
        )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
