#!/usr/bin/env python3
"""One-off bookkeeping for the 2026-12-22 "all di" batch (Walter approved).

Idempotent and guarded, safe to re-run from the workflow:

1. Replaces the one-line auto-generated body of each merged feature PR
   (35/51/63/69/73/75/79 -> PR #279-#285) with the full prepared
   description in ``scripts/bookkeeping_bodies_2026_12_23/pr<feature>.md``,
   and sets assignee ``thang1834``, milestone ``v1.0.0`` and the English
   labels ``backend``/``frontend``/``docs``/``ci`` (existing labels and
   assignees are preserved). A PR is only touched when it is merged and
   its head branch names the expected feature.
2. Posts one specific evidence comment on each feature issue from the
   explicit verified mapping below (slice numbers differ from catalog
   numbers in some issue titles, e.g. slice 63 is catalog 68), guarded by
   an accent-folded keyword check on the issue title so a wrong issue can
   never receive the comment, and adds the ``enhancement`` label. Issue
   state is left untouched: closed issues stay closed, the open one stays
   open for the external-provider, legal and pricing decisions. A hidden
   marker makes the comment idempotent.
3. Prints a verification summary. Project #12 board sync is NOT done
   here: the automation PAT has no Projects permission, so moving the
   features/PRs to Done on the board remains owed via the browser.

Nothing is deleted and no issue state is changed.
"""

import json
import os
import sys
import time
import unicodedata
import urllib.error
import urllib.request
from pathlib import Path

API_ROOT = "https://api.github.com"
REPO = os.environ.get("GITHUB_REPOSITORY", "thang1834/lms")
TOKEN = os.environ.get("GH_TOKEN") or os.environ.get("TU_DONG_HOA_PAT", "")
BODIES_DIR = Path(__file__).parent / "bookkeeping_bodies_2026_12_23"
MARKER = "bookkeeping-all-di-2026-12-23"

# slice feature -> (merged PR, verified issue number, title keywords
# (accent-folded) guarding that issue, issue comment). Issue numbers
# verified against the live repo on 2026-12-23; titles look like
# "68 · Cham noi/..." so slice and catalog numbers can differ.
FEATURES = {
    35: (
        279,
        20,
        ["zalo", "sms", "kenh thong bao", "notification channel"],
        "Đã triển khai phạm vi tự chứa và gộp vào `main` trong PR #279 "
        "(migration `0117`): sổ cấu hình kênh Zalo OA/SMS/Email theo trung "
        "tâm, định tuyến theo nhóm thông báo, giờ yên lặng/hạn mức và thử "
        "gửi nội bộ trên outbox; không gửi thật, không gọi nhà cung cấp và "
        "không lưu secret (chỉ tên tham chiếu cấu hình). Issue giữ mở cho "
        "phần chờ Walter chốt: nhà cung cấp Zalo OA/SMS/email thật, giờ yên "
        "lặng và ngưỡng nhắc mặc định; outbox vẫn `QUEUED` tới khi nối "
        "nhà cung cấp.",
    ),
    51: (
        280,
        30,
        ["tro ly ai", "tro ly van hanh", "operations assistant", "ai van hanh"],
        "Đã triển khai phạm vi tự chứa và gộp vào `main` trong PR #280 "
        "(migration `0118_operations_assistant`, 18 endpoint, OpenAPI "
        "923→941): 6 loại quy tắc tất định trên dữ liệu nội bộ sinh đề "
        "xuất chờ duyệt (pending→approved→applied/reject kèm lý do, "
        "fingerprint chống trùng); không AI ngoài, không tự sửa nghiệp vụ, "
        "không chạy lịch tự động. Issue giữ mở cho phần chờ Walter chốt: "
        "nhà cung cấp AI, 6 loại quy tắc cùng ngưỡng/cửa sổ mặc định, "
        "four-eyes và trần 200 findings/lần chạy.",
    ),
    63: (
        281,
        67,
        ["cham noi", "speaking", "ai review"],
        "Đã triển khai phạm vi tự chứa và gộp vào `main` trong PR #281: sổ "
        "phiên chấm nói/AI review theo rubric tiêu chí/điểm/nhận xét và "
        "vòng đời phiên, tham chiếu ghi âm dạng hash; không nhận dạng "
        "giọng nói, không AI ngoài, không lưu file âm thanh. Issue giữ mở "
        "cho phần chờ Walter chốt: nhà cung cấp nhận dạng giọng nói/AI "
        "chấm, chi phí và dữ liệu được phép gửi ra ngoài.",
    ),
    69: (
        282,
        44,
        ["chatbot", "tuyen sinh"],
        "Đã triển khai phạm vi tự chứa và gộp vào `main` trong PR #282 "
        "(migration `0120_admissions_chatbot`): FAQ theo trung tâm và sổ "
        "hội thoại nội bộ, khớp từ khoá cục bộ trả câu FAQ đã duyệt, "
        "chuyển người thật khi không khớp; không AI ngoài, không widget "
        "công khai, không gửi ra ngoài. Issue giữ mở cho phần chờ Walter "
        "chốt: nhà cung cấp AI/widget công khai và kênh tiếp nhận thật.",
    ),
    73: (
        283,
        73,
        ["tong dai", "ghi am", "call center", "call-center"],
        "Đã triển khai phạm vi tự chứa và gộp vào `main` trong PR #283: sổ "
        "cuộc gọi tư vấn (hướng gọi, nhân viên, thời lượng, kết quả, tham "
        "chiếu ghi âm + hash, hạn lưu); không tổng đài thật, không lưu "
        "file ghi âm, audit không ghi số điện thoại đầy đủ. Issue giữ mở "
        "cho phần chờ Walter chốt: nhà cung cấp tổng đài/ghi âm thật và "
        "hạn lưu ghi âm.",
    ),
    75: (
        284,
        47,
        ["ocr", "quet giay to", "document ocr"],
        "Đã triển khai phạm vi tự chứa và gộp vào `main` trong PR #284: sổ "
        "hồ sơ giấy tờ và lượt OCR (loại giấy tờ, tham chiếu file + hash, "
        "trường trích xuất chờ người duyệt/sửa, vòng đời); không engine "
        "OCR thật, không lưu file thật, trường nhạy cảm không vào audit. "
        "Issue giữ mở cho phần chờ Walter chốt: engine OCR/nhà cung cấp, "
        "danh mục trường trích xuất và nơi lưu file thật.",
    ),
    79: (
        285,
        42,
        ["nhuong quyen", "white-label", "white label", "franchise"],
        "Đã triển khai phạm vi tự chứa và gộp vào `main` trong PR #285 "
        "(migration `0123_franchise_whitelabel`): sổ hồ sơ nhượng "
        "quyền/thương hiệu nối tiếp đa trung tâm/đa thương hiệu; không "
        "giá/phí nhượng quyền, không hợp đồng pháp lý, không đổi DNS "
        "thật. Issue giữ mở cho phần chờ Walter chốt: giá/phí nhượng "
        "quyền, điều khoản pháp lý và quy trình cấp thương hiệu thật.",
    ),
}

PR_LABELS = ["backend", "frontend", "docs", "ci"]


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


def list_all(path):
    items, page = [], 1
    while True:
        sep = "&" if "?" in path else "?"
        status, batch = github_request(
            "GET", f"{path}{sep}per_page=100&page={page}"
        )
        if status != 200:
            raise RuntimeError(f"Listing {path} failed: HTTP {status} {batch}")
        items.extend(batch)
        if len(batch) < 100:
            return items
        page += 1


def ensure_label(name, color):
    status, body = github_request(
        "POST", f"/repos/{REPO}/labels", {"name": name, "color": color}
    )
    if status not in (201, 422):  # 422 = label already exists
        print(f"WARN ensure label {name}: HTTP {status} {body}")


def patch_issue_metadata(number, add_labels, milestone_number=None):
    """Merge labels/assignee into an issue or PR without wiping existing."""
    status, current = github_request("GET", f"/repos/{REPO}/issues/{number}")
    if status != 200:
        raise RuntimeError(f"Reading issue #{number} failed: HTTP {status}")
    labels = {label["name"] for label in current.get("labels", [])}
    labels.update(add_labels)
    assignees = {user["login"] for user in current.get("assignees", [])}
    assignees.add("thang1834")
    payload = {"labels": sorted(labels), "assignees": sorted(assignees)}
    if milestone_number is not None:
        payload["milestone"] = milestone_number
    status, updated = github_request(
        "PATCH", f"/repos/{REPO}/issues/{number}", payload
    )
    if status != 200:
        raise RuntimeError(
            f"Updating metadata #{number} failed: HTTP {status} {updated}"
        )
    return updated


def fetch_feature_issue(issue_number, keywords):
    """Return the mapped issue only if its title passes the keyword guard."""
    status, issue = github_request(
        "GET", f"/repos/{REPO}/issues/{issue_number}"
    )
    if status != 200 or "pull_request" in issue:
        return None, f"HTTP {status} or not an issue"
    folded_title = fold(issue["title"])
    if not any(keyword in folded_title for keyword in keywords):
        return None, f"title {issue['title']!r} lacks expected keywords"
    return issue, None


def main():
    if not TOKEN:
        print("Missing GH_TOKEN/TU_DONG_HOA_PAT", file=sys.stderr)
        return 1

    for name, color in (
        ("backend", "0e8a16"),
        ("frontend", "1d76db"),
        ("docs", "0075ca"),
        ("ci", "fbca04"),
        ("enhancement", "a2eeef"),
    ):
        ensure_label(name, color)

    milestones = list_all(f"/repos/{REPO}/milestones?state=all")
    milestone = next((m for m in milestones if m["title"] == "v1.0.0"), None)
    if milestone is None:
        status, milestone = github_request(
            "POST", f"/repos/{REPO}/milestones", {"title": "v1.0.0"}
        )
        if status != 201:
            raise RuntimeError(f"Creating milestone failed: HTTP {status}")
    print(f"Milestone v1.0.0 = #{milestone['number']}")

    problems = []
    for feature, (pr_number, issue_number, keywords, comment_body) in sorted(
        FEATURES.items()
    ):
        # 1. Full PR body + assignee/milestone/labels, merged PRs only.
        status, pr = github_request("GET", f"/repos/{REPO}/pulls/{pr_number}")
        if status != 200:
            problems.append(f"feature {feature}: PR #{pr_number} HTTP {status}")
            continue
        head_ref = (pr.get("head") or {}).get("ref", "")
        if not pr.get("merged_at") or f"feature-{feature}" not in head_ref:
            problems.append(
                f"feature {feature}: PR #{pr_number} guard failed "
                f"(merged_at={pr.get('merged_at')}, head={head_ref!r}); skipped"
            )
            continue
        body_path = BODIES_DIR / f"pr{feature}.md"
        full_body = body_path.read_text(encoding="utf-8")
        if (pr.get("body") or "").strip() != full_body.strip():
            status, _ = github_request(
                "PATCH", f"/repos/{REPO}/pulls/{pr_number}", {"body": full_body}
            )
            if status != 200:
                problems.append(
                    f"feature {feature}: PR #{pr_number} body HTTP {status}"
                )
                continue
            print(f"PR #{pr_number} feature {feature}: full body set "
                  f"({len(full_body)} chars)")
        else:
            print(f"PR #{pr_number} feature {feature}: body already full")
        updated = patch_issue_metadata(
            pr_number, PR_LABELS, milestone_number=milestone["number"]
        )
        print(
            f"PR #{pr_number} feature {feature}: labels="
            f"{sorted(label['name'] for label in updated.get('labels', []))} "
            f"assignees="
            f"{sorted(user['login'] for user in updated.get('assignees', []))} "
            f"milestone={(updated.get('milestone') or {}).get('title')} "
            f"{updated['html_url']}"
        )
        time.sleep(1)

        # 2. Specific evidence comment on the mapped feature issue. The
        # issue state is never changed (closed stays closed, open stays
        # open); only the comment, label and milestone are applied.
        issue, guard_error = fetch_feature_issue(issue_number, keywords)
        if issue is None:
            problems.append(
                f"feature {feature}: issue #{issue_number} guard failed "
                f"({guard_error}); comment skipped for manual review"
            )
            continue
        comments = list_all(f"/repos/{REPO}/issues/{issue['number']}/comments")
        marker = f"<!-- {MARKER} feature-{feature} -->"
        if any(marker in (c.get("body") or "") for c in comments):
            print(f"ISSUE #{issue['number']} feature {feature}: "
                  "evidence comment already present")
        else:
            status, _ = github_request(
                "POST",
                f"/repos/{REPO}/issues/{issue['number']}/comments",
                {"body": f"{comment_body}\n\n{marker}\n"},
            )
            if status != 201:
                problems.append(
                    f"feature {feature}: issue #{issue['number']} "
                    f"comment HTTP {status}"
                )
                continue
            print(f"ISSUE #{issue['number']} feature {feature}: "
                  "evidence comment posted")
        updated = patch_issue_metadata(
            issue["number"], ["enhancement"],
            milestone_number=milestone["number"],
        )
        print(
            f"ISSUE #{issue['number']} feature {feature}: "
            f"state={updated['state']} title={updated['title']!r} "
            f"labels={sorted(label['name'] for label in updated.get('labels', []))} "
            f"{updated['html_url']}"
        )
        time.sleep(1)

    print(f"SUMMARY problems={len(problems)}")
    for problem in problems:
        print(f"  PROBLEM {problem}")
    print(
        "NOTE Project #12 board sync is NOT done here: the automation PAT "
        "has no Projects permission; moving features 35/51/63/69/73/75/79 "
        "and PR #279-#285 to Done remains owed via the browser."
    )
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
