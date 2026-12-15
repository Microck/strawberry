"""Coordinate Strawberry work through public GitHub issues. No write access to main needed."""

import argparse
from datetime import datetime, timedelta, timezone
import json
import os
import re
import subprocess
import sys
from urllib.error import URLError
from urllib.parse import urlsplit
from urllib.request import HTTPRedirectHandler, Request, build_opener

REPO = "Microck/strawberry"
PATH = f"/repos/{REPO}"
WEB = f"https://github.com/{REPO}"
API = "https://api.github.com"
KEY = r"[a-z0-9][a-z0-9-]{0,79}"
SCOPE = r"[A-Za-z0-9][A-Za-z0-9._/-]{0,119}"
CLAIM_URL = re.compile(rf"{WEB}/issues/(\d+)#issuecomment-(\d+)", re.I)
CLOSES = re.compile(r"\b(?:close[sd]?|fix(?:e[sd])?|resolve[sd]?)\s+#(\d+)\b", re.I)


class QueueError(Exception):
    pass


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


class GitHub:
    def __init__(self, token=None):
        self.token = token
        self.opener = build_opener(NoRedirect)

    def request(self, path, data=None, pages=False):
        if data is not None and not self.token:
            raise QueueError("Write needs your own authorized GitHub CLI login or GH_TOKEN.")
        headers = {"Accept": "application/vnd.github+json", "User-Agent": "strawberry-work-queue"}
        if self.token:
            headers["Authorization"] = f"Bearer {self.token}"
        url = API + path
        results = []
        while url:
            # Never send credentials to a server supplied by issue content or pagination.
            parsed = urlsplit(url)
            if (parsed.scheme != "https" or parsed.netloc != "api.github.com"
                    or not re.fullmatch(rf"(?:{PATH}|/repositories/\d+)/(?:issues|pulls|issues/\d+/comments)",
                                        parsed.path, re.I)):
                raise QueueError("Unexpected GitHub pagination URL.")
            payload = None if data is None else json.dumps(data).encode()
            if payload is not None:
                headers["Content-Type"] = "application/json"
            try:
                with self.opener.open(Request(url, payload, headers), timeout=20) as response:
                    result = json.load(response)
                    link = response.headers.get("Link", "")
            except (URLError, TimeoutError, ValueError) as err:
                verb = "write may have landed; inspect GitHub before retrying" if data else "read failed"
                raise QueueError(f"GitHub {verb} ({getattr(err, 'code', type(err).__name__)}).") from err
            if not pages:
                return result
            results.extend(result)
            next_link = re.search(r'<([^>]+)>; rel="next"', link)
            url = next_link[1] if next_link else None
        return results

    def list(self, path):
        return self.request(path + ("&" if "?" in path else "?") + "per_page=100", pages=True)


def when(value):
    return datetime.fromisoformat(value.replace("Z", "+00:00"))


def login(item):
    return ((item.get("user") or {}).get("login") or "").casefold()


def value(body, name, pattern):
    hits = re.findall(rf"^{name}: (.*)$", body, re.M)
    return hits[0] if len(hits) == 1 and re.fullmatch(pattern, hits[0]) else None


def valid_scope(scope):
    return re.fullmatch(SCOPE, scope) and not {"", ".", ".."}.intersection(scope.split("/"))


def metadata(issue):
    body = (issue.get("body") or "").replace("\r\n", "\n")
    key = value(body, "Work-Key", KEY)
    locks = value(body, "Locks", rf"{SCOPE}(?:, {SCOPE})*")
    deps = value(body, "Depends-On", r"none|#[1-9]\d*(?:, #[1-9]\d*)*")
    reference = value(body, "Reference", r"none|local")
    done = value(body, "Done-When", r"\S.*")
    if not all((key, locks, deps, reference, done)):
        return None
    scopes = frozenset(scope.casefold() for scope in locks.split(", "))
    if any(not valid_scope(scope) for scope in scopes):
        return None
    return key, scopes, tuple(map(int, re.findall(r"#(\d+)", deps))), reference


class Queue:
    def __init__(self, api, now=None):
        now = now or datetime.now(timezone.utc)
        self.issues = {
            item["number"]: item for item in api.list(PATH + "/issues?state=all")
            if "pull_request" not in item
        }
        self.canonical = {}
        self.meta = {}
        for number, item in sorted(self.issues.items()):
            if (info := metadata(item)) is not None:
                self.meta[number] = info
                self.canonical.setdefault(info[0], number)
        self.prs = {}
        self.unscoped_prs = []
        self.legacy_claims = []
        self.claims = {}
        self.winners = {}
        pending = []
        for pr in api.list(PATH + "/pulls?state=open"):
            body = pr.get("body") or ""
            links = {int(n) for n in CLOSES.findall(body)} | {int(n) for n, _ in CLAIM_URL.findall(body)}
            for target in links:
                self.prs.setdefault(target, []).append(pr)
            if not links or not links <= self.meta.keys():
                self.unscoped_prs.append(pr["html_url"])
        for number, item in self.issues.items():
            if item["state"] != "open" or not item.get("comments"):
                continue
            comments = api.list(f"{PATH}/issues/{number}/comments")
            releases = {}
            for comment in comments:
                body = (comment.get("body") or "").strip()
                if body.startswith("Release: ") and (match := CLAIM_URL.fullmatch(body[9:])):
                    if int(match[1]) == number:
                        releases.setdefault((int(match[2]), login(comment)), []).append(comment["id"])
            for comment in comments:
                body = (comment.get("body") or "").lstrip()
                author, cid = login(comment), comment["id"]
                if not body.startswith("Claim: ") or not author or not body[7:].strip():
                    continue
                start = when(comment["created_at"])
                expiry = start + timedelta(hours=24)
                receipt = comment["html_url"]
                held = any(
                    login(pr) == author
                    and (str(number), str(cid)) in CLAIM_URL.findall(pr.get("body") or "")
                    and start <= when(pr["created_at"]) < expiry
                    for pr in self.prs.get(number, ())
                )
                released = any(other > cid for other in releases.get((cid, author), ()))
                if not held and (now >= expiry or released):
                    continue
                self.claims[cid] = (number, receipt, author)
                pending.append((start, cid, number))
                if number not in self.meta:
                    self.legacy_claims.append(receipt)
        occupied = set()
        for _, cid, number in sorted(pending):
            info = self.meta.get(number)
            locks = {f"#{number}"}
            if info:
                key, scopes, deps, _ = info
                # A non-actionable claim cannot reserve a lane. An open PR
                # still protects its scope separately through self.prs.
                if (self.canonical[key] != number or self.unresolved(deps)
                        or self.other_pr_overlap(number, scopes) is not None):
                    continue
                locks |= scopes | {f"key:{key}"}
            if not occupied & locks:
                occupied.update(locks)
                self.winners[number] = cid

    def unresolved(self, numbers):
        return [n for n in numbers if self.issues.get(n, {}).get("state_reason") != "completed"
                or self.issues[n]["state"] != "closed"]

    def other_pr_overlap(self, number, scopes):
        return next((other for other in self.prs
                     if other != number and other in self.meta
                     and scopes & self.meta[other][1]), None)

    def status(self, number):
        item = self.issues.get(number)
        if not item or item["state"] != "open":
            return "not-open"
        if number in self.prs:
            return "pull-request-open"
        if number in self.winners:
            return "claimed"
        if number not in self.meta:
            return "manual"
        key, scopes, deps, _ = self.meta[number]
        if self.canonical[key] != number:
            return f"duplicate-of-#{self.canonical[key]}"
        if (blocked := self.unresolved(deps)):
            return "blocked-by-" + ",".join(f"#{n}" for n in blocked)
        for other in sorted(self.winners.keys() | self.prs.keys()):
            if other in self.meta and scopes & self.meta[other][1]:
                return f"overlaps-#{other}"
        return "ready"

    def check(self, number, cid):
        if (self.winners.get(number) != cid
                or self.issues[number]["state"] != "open"):
            raise QueueError("Claim is missing, expired, released, superseded or not the winner.")
        if number in self.meta:
            key, scopes, deps, _ = self.meta[number]
            if self.canonical[key] != number or self.unresolved(deps):
                raise QueueError("Issue is a duplicate or still has an unresolved prerequisite.")
            if (other := self.other_pr_overlap(number, scopes)) is not None:
                raise QueueError(f"Scope overlaps open PR work on #{other}.")
        for pr in self.prs.get(number, ()):
            if ((str(number), str(cid)) not in CLAIM_URL.findall(pr.get("body") or "")
                    or login(pr) != self.claims[cid][2]):
                raise QueueError(f"Open PR #{pr['number']} does not link this claim.")
        return {"issue": number, "claim": self.claims[cid][1], "review": self.review()}

    def review(self):
        return sorted(set(self.unscoped_prs + self.legacy_claims))


def auth():
    if token := os.environ.get("GH_TOKEN"):
        return token
    try:
        proc = subprocess.run(["gh", "auth", "token", "--hostname", "github.com"],
                              capture_output=True, text=True, timeout=5, check=False)
        return proc.stdout.strip() if proc.returncode == 0 else None
    except (OSError, subprocess.TimeoutExpired):
        return None


def single(text):
    if not text.strip() or len(text) > 280 or any(ord(char) < 32 for char in text):
        raise QueueError("Use a nonempty one-line title, plan or acceptance check, up to 280 characters.")
    return text.strip()


def execute(api, args):
    queue = Queue(api)
    if args.command == "status":
        return {"issues": [
            {"number": n, "title": item["title"], "status": queue.status(n),
             "reference": queue.meta[n][3] if n in queue.meta else None,
             "claim": queue.claims[queue.winners[n]][1] if n in queue.winners else None}
            for n, item in sorted(queue.issues.items()) if item["state"] == "open"
        ], "review": queue.review()}
    if args.command == "check":
        match = CLAIM_URL.fullmatch(args.claim)
        if not match:
            raise QueueError("Use the full Strawberry claim comment URL.")
        return queue.check(int(match[1]), int(match[2]))
    if args.command == "new":
        key = args.key
        locks = sorted(set(args.lock))
        if not re.fullmatch(KEY, key) or any(not valid_scope(lock) for lock in locks):
            raise QueueError("Invalid work key or scope name.")
        if key in queue.canonical:
            return {"issue": queue.canonical[key], "created": False}
        if any(n not in queue.issues for n in args.depends_on):
            raise QueueError("Every prerequisite must be an existing Strawberry issue.")
        deps = ", ".join(f"#{n}" for n in sorted(set(args.depends_on))) or "none"
        prefix = "[Queued]" if queue.unresolved(args.depends_on) else "[Ready]"
        issue = api.request(PATH + "/issues", {
            "title": f"{prefix} {single(args.title)}",
            "body": (f"Work-Key: {key}\nLocks: {', '.join(locks)}\nDepends-On: {deps}\n"
                     f"Reference: {args.reference}\nDone-When: {single(args.done_when)}"),
        })
        canonical = Queue(api).canonical.get(key)
        if canonical is None:
            raise QueueError("Issue created but not visible in the queue yet; inspect before retrying.")
        return {"issue": canonical, "created": canonical == issue["number"],
                "duplicate": issue["number"] if canonical != issue["number"] else None}
    number = args.issue
    if queue.status(number) != "ready":
        raise QueueError(f"Cannot claim #{number}: {queue.status(number)}.")
    review = queue.review()
    if review and not args.reviewed_legacy:
        raise QueueError("Check the unstructured claim/PR links in status for scope overlap first.")
    comment = api.request(f"{PATH}/issues/{number}/comments",
                          {"body": f"Claim: {single(args.plan)}"})
    try:
        return Queue(api).check(number, comment["id"])
    except QueueError as err:
        raise QueueError(f"Posted {comment['html_url']}, but could not verify it: {err}") from err


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("status", help="list issues, active claim receipts and items to inspect")
    new = commands.add_parser("new", help="file a keyed issue or return the existing issue")
    new.add_argument("--key", required=True)
    new.add_argument("--title", required=True)
    new.add_argument("--lock", required=True, action="append")
    new.add_argument("--depends-on", type=int, action="append", default=[])
    new.add_argument("--reference", choices=("none", "local"), required=True)
    new.add_argument("--done-when", required=True)
    claim = commands.add_parser("claim", help="post a claim and verify who won")
    claim.add_argument("issue", type=int)
    claim.add_argument("plan")
    claim.add_argument("--reviewed-legacy", action="store_true", help="I checked unstructured work for overlap")
    check = commands.add_parser("check", help="recheck the exact claim receipt")
    check.add_argument("claim")
    try:
        args = parser.parse_args()
        print(json.dumps(execute(GitHub(auth()), args), indent=2))
    except QueueError as err:
        print(f"work queue: {err}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
