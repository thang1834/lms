#!/usr/bin/env python3
"""Create GitHub issues for catalogued LMS features that do not exist yet.

Idempotent: an existing issue whose title carries the same feature number
("[Tinh nang 92] ..." or the legacy "92 - ..." style) suppresses creation,
so the workflow can run on every catalog change without duplicates.
"""

import json
import os
import re
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

API_ROOT = "https://api.github.com"
CATALOG_PATH = Path(__file__).resolve().parent.parent / ".github" / "issue-catalog" / "features.json"
FEATURE_NUMBER_PATTERN = re.compile(r"\[Tính năng (\d+)\]|^(\d+)\s*[·\-]")

LABEL_COLORS = {
    "giai-doan": "5319e7",
    "uu-tien": "d93f0b",
    "nhom": "0e8a16",
}


def github_request(method, path, token, payload=None):
    """Call the GitHub REST API with backoff on rate limiting."""
    url = f"{API_ROOT}{path}"
    data = json.dumps(payload).encode("utf-8") if payload is not None else None
    for attempt in range(6):
        request = urllib.request.Request(url, data=data, method=method)
        request.add_header("Authorization", f"Bearer {token}")
        request.add_header("Accept", "application/vnd.github+json")
        request.add_header("X-GitHub-Api-Version", "2022-11-28")
        if data is not None:
            request.add_header("Content-Type", "application/json")
        try:
            with urllib.request.urlopen(request, timeout=30) as response:
                body = response.read().decode("utf-8")
                return response.status, json.loads(body) if body else None
        except urllib.error.HTTPError as error:
            body = error.read().decode("utf-8", errors="replace")
            rate_limited = error.code in (403, 429) and (
                "rate limit" in body.lower() or error.headers.get("Retry-After")
            )
            if rate_limited and attempt < 5:
                retry_after = error.headers.get("Retry-After")
                wait_seconds = int(retry_after) if retry_after else min(60, 5 * (2**attempt))
                print(f"Rate limited on {method} {path}; retrying in {wait_seconds}s")
                time.sleep(wait_seconds)
                continue
            return error.code, body
    raise RuntimeError(f"GitHub API kept rate limiting {method} {path}")


def existing_feature_numbers(repo, token):
    """Return feature numbers already present in issue titles (any state)."""
    numbers = set()
    page = 1
    while True:
        status, issues = github_request(
            "GET", f"/repos/{repo}/issues?state=all&per_page=100&page={page}", token
        )
        if status != 200:
            raise RuntimeError(f"Listing issues failed: HTTP {status} {issues}")
        for issue in issues:
            if "pull_request" in issue:
                continue
            match = FEATURE_NUMBER_PATTERN.search(issue["title"])
            if match:
                numbers.add(int(match.group(1) or match.group(2)))
        if len(issues) < 100:
            return numbers
        page += 1


def ensure_label(repo, token, name):
    """Create a label when missing; an existing label is left untouched."""
    prefix = name.split(":", 1)[0]
    status, body = github_request(
        "POST",
        f"/repos/{repo}/labels",
        token,
        {"name": name, "color": LABEL_COLORS.get(prefix, "ededed")},
    )
    if status not in (201, 422):  # 422 means the label already exists.
        raise RuntimeError(f"Creating label {name} failed: HTTP {status} {body}")


def issue_body(feature):
    return (
        f"## Tính năng {feature['number']}\n\n"
        f"{feature['description']}\n\n"
        f"- **Giai đoạn:** {feature['phase']}\n"
        f"- **Ưu tiên:** {feature['priority']}\n"
        f"- **Nền tảng:** {feature['platform']}\n"
        f"- **Vai trò:** {feature['roles']}\n\n"
        "Nguồn: kế hoạch tính năng 92–103 tham khảo hệ thi trực tuyến GEO của "
        "chủ dự án (chỉ rút ý tưởng, không sao chép mã nguồn). Chi tiết trong "
        "`docs/01-product/requirements.md` mục 10 và "
        "`docs/01-product/functional-requirements-index.md`.\n\n"
        "Issue này được tạo tự động bởi workflow `tao-issue` từ "
        "`.github/issue-catalog/features.json`."
    )


def main():
    token = os.environ.get("GH_TOKEN") or os.environ.get("TU_DONG_HOA_PAT")
    repo = os.environ.get("GITHUB_REPOSITORY", "thang1834/lms")
    if not token:
        print("Missing GH_TOKEN/TU_DONG_HOA_PAT", file=sys.stderr)
        return 1

    catalog = json.loads(CATALOG_PATH.read_text(encoding="utf-8"))
    features = catalog["features"]
    existing = existing_feature_numbers(repo, token)
    print(f"Catalog: {len(features)} features; already issued: {sorted(existing)}")

    created, skipped = [], []
    for feature in features:
        number = feature["number"]
        if number in existing:
            skipped.append(number)
            print(f"Skip feature {number}: issue already exists")
            continue
        labels = [
            f"giai-doan:{feature['phase']}",
            f"uu-tien:{feature['priority']}",
            f"nhom:{feature['group']}",
        ]
        for label in labels:
            ensure_label(repo, token, label)
        status, body = github_request(
            "POST",
            f"/repos/{repo}/issues",
            token,
            {
                "title": f"[Tính năng {number}] {feature['title']}",
                "body": issue_body(feature),
                "labels": labels,
            },
        )
        if status != 201:
            raise RuntimeError(f"Creating issue for feature {number} failed: HTTP {status} {body}")
        created.append((number, body["number"], body["html_url"]))
        print(f"Created feature {number}: issue #{body['number']} {body['html_url']}")
        time.sleep(2)  # Stay clear of the secondary rate limit.

    print(f"Summary: created {len(created)}, skipped {len(skipped)}")
    for number, issue_number, url in created:
        print(f"  feature {number} -> #{issue_number} {url}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
