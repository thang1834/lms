#!/usr/bin/env python3
"""One-off, idempotent repository configuration setup (21/12/2026).

Applies the standard repo configuration with the automation PAT:
English status labels, a v1.0.0 milestone, assignee/milestone backfill
for open issues, the production environment (main-only deployments),
Actions allowlist with required SHA pinning, Dependabot alerts and
security updates, private vulnerability reporting, secret scanning
with push protection, and CodeQL default setup for the repo languages.

Every step is independent: a failure (for example a PAT without admin
scope) is logged and the remaining steps still run. Nothing is deleted
and no alert is dismissed. Project #12 fields are not touched here
(the PAT has no Projects permission; that stays a browser task).
"""

import json
import os
import sys
import urllib.error
import urllib.request

REPO = "thang1834/lms"
API = "https://api.github.com"
TOKEN = os.environ.get("GH_TOKEN", "")

LABELS = [
    ("needs-decision", "d93f0b", "Waiting for an owner decision"),
    ("ready", "0e8a16", "Ready to start"),
    ("in-progress", "fbca04", "Work in progress"),
    ("waiting-ci", "c5def5", "Waiting for CI"),
    ("waiting-deploy", "5319e7", "Merged, waiting for deployment"),
    ("merged", "6f42c1", "Merged to main"),
    ("security", "b60205", "Security related"),
    ("performance", "1d76db", "Performance related"),
]

# Actions actually used by the workflows in this repo (audited 21/12/2026).
ACTION_PATTERNS = [
    "Swatinem/rust-cache@*",
    "aquasecurity/trivy-action@*",
    "dtolnay/rust-toolchain@*",
    "gitleaks/gitleaks-action@*",
    "ossf/scorecard-action@*",
    "rustsec/audit-check@*",
    "taiki-e/install-action@*",
    "zizmorcore/zizmor-action@*",
]

results = []


def call(method, path, body=None):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(
        API + path,
        data=data,
        method=method,
        headers={
            "Accept": "application/vnd.github+json",
            "Authorization": f"Bearer {TOKEN}",
            "X-GitHub-Api-Version": "2022-11-28",
        },
    )
    try:
        with urllib.request.urlopen(req) as resp:
            raw = resp.read()
            return resp.status, json.loads(raw) if raw else {}
    except urllib.error.HTTPError as exc:
        raw = exc.read()
        try:
            return exc.code, json.loads(raw) if raw else {}
        except json.JSONDecodeError:
            return exc.code, {"message": raw.decode(errors="replace")[:200]}


def step(name, method, path, body=None, ok=(200, 201, 204)):
    status, payload = call(method, path, body)
    good = status in ok
    results.append((name, good, status))
    print(f"{'OK ' if good else 'FAIL'} {name}: HTTP {status} "
          f"{'' if good else payload.get('message', '')}")
    return status, payload


def main():
    if not TOKEN:
        print("GH_TOKEN is empty; nothing to do")
        return 0

    for name, color, desc in LABELS:
        status, _ = call("GET", f"/repos/{REPO}/labels/{name}")
        if status == 200:
            print(f"OK  label {name}: already exists")
            results.append((f"label {name}", True, status))
        else:
            step(f"label {name}", "POST", f"/repos/{REPO}/labels",
                 {"name": name, "color": color, "description": desc})

    _, milestones = call("GET", f"/repos/{REPO}/milestones?state=all&per_page=100")
    milestone = next((m for m in milestones if m["title"] == "v1.0.0"), None)
    if milestone is None:
        _, milestone = step(
            "milestone v1.0.0", "POST", f"/repos/{REPO}/milestones",
            {"title": "v1.0.0",
             "description": "First production release: deploy, real browser/"
                            "payment/Tauri verification, provider decisions."})
    else:
        print("OK  milestone v1.0.0: already exists")
        results.append(("milestone v1.0.0", True, 200))

    # Backfill assignee + milestone on open issues (not pull requests).
    page = 1
    patched = 0
    while True:
        _, issues = call(
            "GET", f"/repos/{REPO}/issues?state=open&per_page=100&page={page}")
        if not issues:
            break
        for issue in issues:
            if "pull_request" in issue:
                continue
            patch = {}
            if not issue.get("assignees"):
                patch["assignees"] = ["thang1834"]
            if not issue.get("milestone") and milestone.get("number"):
                patch["milestone"] = milestone["number"]
            if patch:
                status, _ = call(
                    "PATCH", f"/repos/{REPO}/issues/{issue['number']}", patch)
                patched += status == 200
        page += 1
    print(f"OK  issue backfill: {patched} open issues patched")
    results.append(("issue backfill", True, 200))

    step("environment production", "PUT",
         f"/repos/{REPO}/environments/production",
         {"wait_timer": 0,
          "deployment_branch_policy": {
              "protected_branches": False,
              "custom_branch_policies": True}})
    _, policies = call(
        "GET", f"/repos/{REPO}/environments/production/deployment-branch-policies")
    names = [p["name"] for p in policies.get("branch_policies", [])]
    if "main" not in names:
        step("environment production branch policy main", "POST",
             f"/repos/{REPO}/environments/production/deployment-branch-policies",
             {"name": "main", "type": "branch"})
    else:
        print("OK  environment production branch policy main: exists")
        results.append(("environment branch policy", True, 200))

    step("actions allowlist + SHA pinning", "PUT",
         f"/repos/{REPO}/actions/permissions",
         {"enabled": True, "allowed_actions": "selected",
          "sha_pinning_required": True})
    step("actions selected patterns", "PUT",
         f"/repos/{REPO}/actions/permissions/selected-actions",
         {"github_owned_allowed": True, "verified_allowed": True,
          "patterns_allowed": ACTION_PATTERNS})

    step("dependabot alerts", "PUT", f"/repos/{REPO}/vulnerability-alerts")
    step("dependabot security updates", "PUT",
         f"/repos/{REPO}/automated-security-fixes")
    step("private vulnerability reporting", "PUT",
         f"/repos/{REPO}/private-vulnerability-reporting")
    step("secret scanning + push protection", "PATCH", f"/repos/{REPO}",
         {"security_and_analysis": {
             "secret_scanning": {"status": "enabled"},
             "secret_scanning_push_protection": {"status": "enabled"},
             "dependabot_security_updates": {"status": "enabled"}}})
    step("codeql default setup", "PATCH",
         f"/repos/{REPO}/code-scanning/default-setup",
         {"state": "configured", "query_suite": "default",
          "languages": ["rust", "javascript-typescript", "actions"]})

    failed = [name for name, good, _ in results if not good]
    print(f"\nSummary: {len(results) - len(failed)}/{len(results)} steps OK"
          + (f"; failed: {', '.join(failed)}" if failed else ""))
    return 0


if __name__ == "__main__":
    sys.exit(main())
