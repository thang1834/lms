#!/usr/bin/env python3
"""One-off bookkeeping catch-up for 2026-12-20 (audit 00:12, Walter approved).

Idempotent and guarded, safe to re-run from the workflow:

1. Logs the three bug/flake incidents that previously lived only in the
   CHANGELOG (CI red on PR #211, CI-report failure on PR #207, and the
   client-validation bug found by the E2E smoke in PR #198), comments the
   resolution evidence, and closes them as completed.
2. Closes feature issues whose implementation already merged to ``main``,
   but only when the live issue title still contains the expected keyword
   for that feature (so a wrong/stale issue number can never close an
   unrelated issue). An evidence comment is posted before closing.
3. Prints every remaining open issue so the Project #12 board sync debt
   (which needs the browser; the PAT has no Projects permission) stays
   visible in the workflow log.

Nothing is deleted. Already-closed issues are skipped.
"""

import json
import os
import re
import sys
import time
import unicodedata
import urllib.error
import urllib.request

API_ROOT = "https://api.github.com"
REPO = os.environ.get("GITHUB_REPOSITORY", "thang1834/lms")
TOKEN = os.environ.get("GH_TOKEN") or os.environ.get("TU_DONG_HOA_PAT", "")

# marker -> (title, body, resolution comment)
BUG_ISSUES = {
    "bug-ci-211-global-search": (
        "[Bug][CI] PR #211 đỏ frontend/e2e: thẻ đóng thừa trong GlobalSearch.vue",
        "## Hiện tượng\n\n"
        "CI của PR #211 (tính năng 61, tìm kiếm toàn cục) đỏ ở job `frontend` "
        "và `e2e`: `apps/web/app/components/GlobalSearch.vue` dính thẻ đóng thừa "
        "ở cuối tập tin làm `npm run build` vỡ (`Invalid end tag`).\n\n"
        "## Vì sao issue này tồn tại\n\n"
        "Sự cố trước đây chỉ được ghi trong `CHANGELOG.md`, không có bug issue "
        "theo quy ước của dự án (mọi lỗi/flake CI phải có issue, cách xử lý ghi "
        "ở comment trên issue đó). Issue này bù bookkeeping ngày 20/12/2026.\n",
        "Đã xử lý: bỏ phần thẻ đóng thừa trong `GlobalSearch.vue`, build web "
        "xanh trở lại và PR #211 đã gộp vào `main` (commit `ae3504c`). "
        "Đóng issue bù bookkeeping 20/12/2026.",
    ),
    "bug-ci-207-ci-report": (
        "[Bug][CI] Workflow Report CI result báo failure khi không còn PR mở (#207)",
        "## Hiện tượng\n\n"
        "Workflow `Report CI result` (`.github/workflows/ci-report.yml`) báo "
        "failure khi CI hoàn tất mà không còn PR mở cho branch đó (PR đã "
        "gộp/đóng trước khi CI xong): dòng `[ -n \"$PR\" ] && gh pr comment …` "
        "trả mã thoát 1 khi không có PR, kéo cả job đỏ dù CI chính xanh.\n\n"
        "## Vì sao issue này tồn tại\n\n"
        "Sự cố trước đây chỉ được ghi trong `CHANGELOG.md`, không có bug issue "
        "theo quy ước của dự án. Issue này bù bookkeeping ngày 20/12/2026.\n",
        "Đã xử lý trong PR #207 (commit `b3e2547`): workflow bỏ qua bước "
        "comment khi không còn PR mở thay vì trả mã thoát 1. "
        "Đóng issue bù bookkeeping 20/12/2026.",
    ),
    "bug-e2e-198-client-validation": (
        "[Bug][E2E] Validation phía client không chặn submit (phát hiện từ E2E #198)",
        "## Hiện tượng\n\n"
        "E2E smoke ở PR #198 phát hiện validation phía client không chặn submit "
        "trên toàn bộ form web: adapter `apps/web/app/utils/typedSchema.ts` trả "
        "về plain function, trong khi VeeValidate v4 chỉ nhận diện typed schema "
        "qua thuộc tính `__type`, nên form trống/sai vẫn submit được.\n\n"
        "## Vì sao issue này tồn tại\n\n"
        "Lỗi trước đây chỉ được ghi trong `CHANGELOG.md`, không có bug issue "
        "theo quy ước của dự án. Issue này bù bookkeeping ngày 20/12/2026.\n",
        "Đã xử lý trong PR #200 (commit `7d7c264`, khôi phục typed-schema "
        "adapter đúng chuẩn VeeValidate v4) và được chứng minh ngoài login bởi "
        "E2E form dashboard ở PR #201 (commit `6dbf51b`). "
        "Đóng issue bù bookkeeping 20/12/2026.",
    ),
}

# Feature number -> (merged PR evidence, title keywords, any of which must
# appear in the live issue title, accent-insensitive).
COMPLETED_FEATURES = {
    32: ("PR #212", ["crm", "lead", "tuyen sinh"]),
    33: ("PR #202/#203", ["hoc phi", "cong no", "tra gop"]),
    37: ("PR #217", ["nghi phep", "leave"]),
    38: ("PR #130", ["diem danh qr", "qr chong diem danh"]),
    40: ("PR #114/#116", ["2fa", "bao mat tai khoan"]),
    39: ("PR #219", ["360", "ho so hoc vien"]),
    41: ("PR #214", ["consent", "dong y", "quyen rieng tu"]),
    43: ("PR #218", ["thu vien tai lieu", "document library"]),
    45: ("PR #213", ["nps", "khao sat", "hai long"]),
    48: ("PR #220", ["loi nhuan", "profit"]),
    52: ("PR #215", ["phe duyet", "approval"]),
    53: ("PR #216", ["quy tac nghiep vu", "business rule"]),
    54: ("PR #210", ["cong viec noi bo", "sla", "internal task"]),
    55: ("PR #223", ["kpi", "cham cong ca hanh chinh", "staff"]),
    56: ("PR #224", ["tuyen dung", "recruitment"]),
    57: ("PR #225", ["lo trinh", "learning path"]),
    58: ("PR #226", ["cong dong", "forum", "su kien", "community"]),
    59: ("PR #227", ["ban le", "kho", "retail", "inventory"]),
    60: ("PR #228", ["the hoc vien", "student card", "ra vao"]),
    61: ("PR #211", ["tim kiem toan cuc", "global search"]),
    # Issue catalog numbers AI tutor as 67 (issue #57); requirements index
    # calls it feature 62. Guard keywords keep issue #64 (62 - school bus)
    # from ever matching.
    67: ("PR #242", ["ai tutor", "gia su ai", "tro ly ai"]),
    86: ("PR #221", ["huong dan", "ho tro", "support", "dao tao nguoi dung"]),
    88: ("PR #222", ["do luong", "product analytics", "su kien san pham"]),
    89: ("PR #209", ["chi phi van hanh", "operating cost"]),
    90: ("PR #101/#102", ["tai khoan hoc vien", "tao hang loat"]),
    91: ("PR #117/#122", ["nen tang", "goi dich vu", "platform"]),
    92: ("PR #188", ["thi an toan", "exam client"]),
    93: ("PR #187", ["giam sat phong thi", "proctoring"]),
    94: ("PR #177", ["ma tran de thi", "exam matrix"]),
    95: ("PR #178", ["thu muc", "ngan hang cau hoi", "folder"]),
    96: ("PR #180", ["nhom giao vien", "teacher group"]),
    97: ("PR #179", ["thung rac", "trash", "khoi phuc du lieu"]),
    98: ("PR #181", ["websocket", "thoi gian thuc", "realtime"]),
    99: ("PR #182", ["goi luyen thi", "practice pack"]),
    100: ("PR #183", ["in de giay", "offline"]),
    101: ("PR #184", ["kich hoat thiet bi", "phien ban toi thieu", "device"]),
    102: ("PR #185", ["captcha", "otp"]),
    103: ("PR #186", ["phan tich cau hoi", "item analysis"]),
}

# Issue numbers cited as the feature issue in CHANGELOG/api-specification.
# The title keyword guard above still has to pass before anything closes.
KNOWN_FEATURE_ISSUES = {
    22: 37,
    23: 39,
    26: 43,
    34: 55,
    35: 56,
    37: 58,
    38: 59,
    52: 86,
    54: 89,
    58: 88,
    61: 48,
    77: 91,
    164: 92,
    165: 93,
    166: 94,
    167: 95,
    168: 96,
    169: 97,
    170: 98,
    171: 99,
    172: 100,
    173: 101,
    174: 102,
    175: 103,
}

FEATURE_TITLE_PATTERN = re.compile(
    r"\[Tính năng (\d+)\]|Tính năng (\d+)\b|^(\d+)\s*[·\-–:]", re.IGNORECASE
)


def fold(text):
    """Lowercase and strip Vietnamese accents for keyword matching."""
    text = unicodedata.normalize("NFD", text.lower().replace("đ", "d"))
    return "".join(ch for ch in text if unicodedata.category(ch) != "Mn")


def github_request(method, path, payload=None):
    url = f"{API_ROOT}{path}"
    data = json.dumps(payload).encode("utf-8") if payload is not None else None
    for attempt in range(6):
        request = urllib.request.Request(url, data=data, method=method)
        request.add_header("Authorization", f"Bearer {TOKEN}")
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
                wait = int(retry_after) if retry_after else min(60, 5 * (2**attempt))
                print(f"Rate limited on {method} {path}; retrying in {wait}s")
                time.sleep(wait)
                continue
            return error.code, body
    raise RuntimeError(f"GitHub API kept rate limiting {method} {path}")


def list_issues(state):
    issues, page = [], 1
    while True:
        status, batch = github_request(
            "GET", f"/repos/{REPO}/issues?state={state}&per_page=100&page={page}"
        )
        if status != 200:
            raise RuntimeError(f"Listing {state} issues failed: HTTP {status} {batch}")
        issues.extend(i for i in batch if "pull_request" not in i)
        if len(batch) < 100:
            return issues
        page += 1


def ensure_label(name, color):
    status, body = github_request(
        "POST", f"/repos/{REPO}/labels", {"name": name, "color": color}
    )
    if status not in (201, 422):  # 422 = label already exists
        print(f"WARN ensure label {name}: HTTP {status} {body}")


def comment(number, body):
    status, resp = github_request(
        "POST", f"/repos/{REPO}/issues/{number}/comments", {"body": body}
    )
    if status != 201:
        raise RuntimeError(f"Commenting #{number} failed: HTTP {status} {resp}")


def close(number):
    status, resp = github_request(
        "PATCH",
        f"/repos/{REPO}/issues/{number}",
        {"state": "closed", "state_reason": "completed"},
    )
    if status != 200:
        raise RuntimeError(f"Closing #{number} failed: HTTP {status} {resp}")


def main():
    if not TOKEN:
        print("Missing GH_TOKEN/TU_DONG_HOA_PAT", file=sys.stderr)
        return 1

    for name, color in (("bug", "d73a4a"), ("ci", "fbca04"), ("e2e", "0e8a16")):
        ensure_label(name, color)

    all_issues = list_issues("all")
    by_number = {i["number"]: i for i in all_issues}
    print(f"Issues total (any state): {len(all_issues)}")

    # 1. Bug issues: create if missing, then resolution comment + close.
    for marker, (title, body, resolution) in BUG_ISSUES.items():
        existing = next(
            (i for i in all_issues if marker in (i.get("body") or "")), None
        )
        if existing is None:
            status, created = github_request(
                "POST",
                f"/repos/{REPO}/issues",
                {
                    "title": title,
                    "body": body + f"\n<!-- bookkeeping-marker: {marker} -->\n",
                    "labels": ["bug"],
                },
            )
            if status != 201:
                raise RuntimeError(f"Creating bug issue failed: HTTP {status} {created}")
            existing = created
            by_number[existing["number"]] = existing
            print(f"BUG created #{existing['number']} {existing['html_url']} {title}")
            time.sleep(2)
        else:
            print(f"BUG exists #{existing['number']} state={existing['state']} {title}")
        if existing["state"] == "open":
            comment(existing["number"], resolution)
            close(existing["number"])
            existing["state"] = "closed"
            print(f"BUG closed #{existing['number']} with resolution comment")

    # 2. Feature issues already implemented and merged.
    closed_now, skipped = [], []
    candidates = {}
    for issue_number, feature in KNOWN_FEATURE_ISSUES.items():
        candidates[issue_number] = feature
    for issue in all_issues:
        if issue["state"] != "open":
            continue
        match = FEATURE_TITLE_PATTERN.search(issue["title"])
        if not match:
            continue
        feature = int(next(g for g in match.groups() if g))
        if feature in COMPLETED_FEATURES:
            candidates.setdefault(issue["number"], feature)

    for issue_number in sorted(candidates):
        feature = candidates[issue_number]
        issue = by_number.get(issue_number)
        if issue is None:
            skipped.append((issue_number, feature, "issue not found"))
            continue
        if issue["state"] != "open":
            print(f"SKIP #{issue_number} feature {feature}: already {issue['state']}")
            continue
        evidence, keywords = COMPLETED_FEATURES[feature]
        folded_title = fold(issue["title"])
        if not any(keyword in folded_title for keyword in keywords):
            skipped.append(
                (issue_number, feature, f"title guard failed: {issue['title']!r}")
            )
            print(
                f"SKIP #{issue_number} feature {feature}: title guard failed "
                f"({issue['title']!r}); left open for manual review"
            )
            continue
        comment(
            issue_number,
            f"Đã triển khai và gộp vào `main` trong {evidence} "
            f"(tính năng {feature}). Chi tiết trong `CHANGELOG.md` và "
            f"`docs/03-backend-data/api-specification.md`. "
            f"Đóng issue bù bookkeeping 20/12/2026; phần kiểm chứng thật "
            f"(PostgreSQL/trình duyệt/dịch vụ ngoài, nếu có) vẫn theo dõi ở "
            f"issue giai đoạn tương ứng, không đóng theo issue này.",
        )
        close(issue_number)
        issue["state"] = "closed"
        closed_now.append((issue_number, feature, evidence))
        print(f"CLOSED #{issue_number} feature {feature} evidence {evidence}")
        time.sleep(1)

    # 3. Remaining open issues (board #12 sync still owed via browser).
    remaining = [i for i in by_number.values() if i["state"] == "open"]
    print(f"SUMMARY closed_now={len(closed_now)} skipped={len(skipped)}")
    for issue_number, feature, evidence in closed_now:
        print(f"  closed #{issue_number} feature {feature} ({evidence})")
    for issue_number, feature, reason in skipped:
        print(f"  skipped #{issue_number} feature {feature}: {reason}")
    print(f"REMAINING OPEN ISSUES: {len(remaining)}")
    for issue in sorted(remaining, key=lambda i: i["number"]):
        print(f"  open #{issue['number']} {issue['title']}")
    print(
        "NOTE Project #12 board sync is NOT done here: the automation PAT has "
        "no Projects permission, board sync remains owed via browser."
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
