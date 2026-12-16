from datetime import datetime, timezone
from types import SimpleNamespace
import unittest

from work_queue import PATH, WEB, Queue, QueueError, execute, metadata

NOW = datetime(2026, 12, 9, 12, tzinfo=timezone.utc)


def issue(n, key="work", locks="src/a.rs", deps="none", state="open", reason=None, comments=0):
    return {"number": n, "title": f"Test issue {n}", "state": state, "state_reason": reason,
            "comments": comments, "body": (f"Work-Key: {key}\nLocks: {locks}\nDepends-On: {deps}\n"
                                           "Reference: none\nDone-When: test the exact behavior")}


def receipt(n, cid):
    return f"{WEB}/issues/{n}#issuecomment-{cid}"


def comment(n, cid, time="2026-12-09T08:00:00Z", author="dot-a", body="Claim: one check"):
    return {"id": cid, "html_url": receipt(n, cid), "created_at": time,
            "user": {"login": author}, "body": body}


def pr(n, target, cid, author="dot-a", time="2026-12-09T09:00:00Z"):
    return {"number": n, "html_url": f"{WEB}/pull/{n}", "created_at": time,
            "user": {"login": author}, "body": f"Closes #{target}. [Claim]({receipt(target, cid)}).",
            "draft": True}


class Fake:
    def __init__(self, issues=(), comments=None, prs=()):
        self.issues = list(issues)
        self.comments = comments or {}
        self.prs = list(prs)
        self.mutations = []
        self.after_claim = None

    def list(self, path):
        if path == PATH + "/issues?state=all":
            return self.issues
        if path == PATH + "/pulls?state=open":
            return self.prs
        return self.comments.get(int(path.split("/")[-2]), [])

    def request(self, path, data):
        self.mutations.append((path, data))
        if path == PATH + "/issues":
            n = max((x["number"] for x in self.issues), default=0) + 1
            item = issue(n) | data
            self.issues.append(item)
            return item
        n = int(path.split("/")[-2])
        result = comment(n, 100, datetime.now(timezone.utc).isoformat(), body=data["body"])
        self.comments.setdefault(n, []).append(result)
        next(x for x in self.issues if x["number"] == n)["comments"] += 1
        if self.after_claim:
            self.after_claim(self, n, result)
        return result


class WorkQueueTests(unittest.TestCase):
    def test_same_issue_race_uses_server_id_even_for_shared_login(self):
        fake = Fake([issue(1, comments=2)], {1: [comment(1, 21), comment(1, 20)]})
        queue = Queue(fake, NOW)
        self.assertEqual(queue.check(1, 20)["claim"], receipt(1, 20))
        with self.assertRaises(QueueError):
            queue.check(1, 21)

    def test_overlapping_files_and_shared_engine_but_not_disjoint_work(self):
        fake = Fake([
            issue(1, "wall", "src/a.rs, shared-engine", comments=1),
            issue(2, "dash", "src/b.rs, shared-engine", comments=1),
            issue(3, "gate", "src/a.rs"),
            issue(4, "audio", "src/audio.rs"),
        ], {1: [comment(1, 25)], 2: [comment(2, 26, author="dot-b")]})
        queue = Queue(fake, NOW)
        self.assertEqual([queue.status(n) for n in range(1, 5)],
                         ["claimed", "overlaps-#1", "overlaps-#1", "ready"])
        with self.assertRaises(QueueError):
            queue.check(2, 26)

    def test_expiry_release_and_draft_pr(self):
        old = comment(1, 25, "2026-12-08T08:00:00Z")
        release = comment(1, 26, body=f"Release: {receipt(1, 25)}")
        fake = Fake([issue(1, comments=2), issue(2, "other")], {1: [old, release]})
        self.assertEqual(Queue(fake, NOW).status(1), "ready")
        fake.prs = [pr(3, 1, 25, time="2026-12-08T09:00:00Z")]
        queue = Queue(fake, NOW)
        self.assertEqual(queue.status(2), "overlaps-#1")
        self.assertEqual(queue.check(1, 25)["claim"], receipt(1, 25))
        fake.prs = [pr(3, 1, 25, author="different", time="2026-12-08T09:00:00Z")]
        with self.assertRaises(QueueError):
            Queue(fake, NOW).check(1, 25)

    def test_only_the_claimant_can_release_before_expiry(self):
        original = comment(1, 25)
        fake = Fake([issue(1, comments=3)], {1: [
            original, comment(1, 24, body=f"Release: {receipt(1, 25)}"),
            comment(1, 26, author="other", body=f"Release: {receipt(1, 25)}"),
        ]})
        self.assertEqual(Queue(fake, NOW).status(1), "claimed")
        fake.comments[1].append(comment(1, 27, body=f"Release: {receipt(1, 25)}"))
        self.assertEqual(Queue(fake, NOW).status(1), "ready")

    def test_blocking_dependencies_must_be_closed_as_completed(self):
        fake = Fake([issue(1, "need", "need", state="closed", reason="not_planned"),
                     issue(2, "next", "next", deps="#1")])
        self.assertEqual(Queue(fake, NOW).status(2), "blocked-by-#1")
        fake.issues[0]["state_reason"] = "completed"
        self.assertEqual(Queue(fake, NOW).status(2), "ready")

    def test_reopened_prerequisite_releases_claim_scope_but_not_open_pr_scope(self):
        fake = Fake([
            issue(1, "need", "need", state="closed", reason="completed"),
            issue(2, "next", "shared-engine", deps="#1", comments=1),
            issue(3, "other", "shared-engine"),
        ], {2: [comment(2, 20)]})
        queue = Queue(fake, NOW)
        self.assertEqual(queue.check(2, 20)["claim"], receipt(2, 20))
        self.assertEqual(queue.status(3), "overlaps-#2")

        fake.issues[0].update(state="open", state_reason="reopened")
        queue = Queue(fake, NOW)
        self.assertEqual(queue.status(2), "blocked-by-#1")
        self.assertEqual(queue.status(3), "ready")
        with self.assertRaises(QueueError):
            queue.check(2, 20)

        fake.prs = [pr(4, 2, 20)]
        queue = Queue(fake, NOW)
        self.assertEqual(queue.status(2), "pull-request-open")
        self.assertEqual(queue.status(3), "overlaps-#2")
        with self.assertRaises(QueueError):
            queue.check(2, 20)

    def test_open_draft_blocks_the_overlap_but_not_the_remaining_claim(self):
        fake = Fake([
            issue(1, "need", "need", state="closed", reason="completed"),
            issue(2, "first", "src/a.rs", deps="#1", comments=1),
            issue(3, "middle", "src/a.rs, src/b.rs", comments=1),
            issue(4, "last", "src/b.rs", comments=1),
        ], {2: [comment(2, 20)], 3: [comment(3, 21, author="dot-b")],
            4: [comment(4, 22, author="dot-c")]})
        queue = Queue(fake, NOW)
        self.assertEqual(queue.check(2, 20)["claim"], receipt(2, 20))
        self.assertEqual(queue.check(4, 22)["claim"], receipt(4, 22))

        fake.prs = [pr(5, 2, 20)]
        fake.issues[0].update(state="open", state_reason="reopened")
        queue = Queue(fake, NOW)
        self.assertEqual(queue.status(2), "pull-request-open")
        self.assertEqual(queue.status(3), "overlaps-#2")
        self.assertEqual(queue.check(4, 22)["claim"], receipt(4, 22))
        for number, cid in [(2, 20), (3, 21)]:
            with self.assertRaises(QueueError):
                queue.check(number, cid)

        fake.prs = []
        queue = Queue(fake, NOW)
        self.assertEqual(queue.check(3, 21)["claim"], receipt(3, 21))
        self.assertEqual(queue.status(4), "overlaps-#3")

    def test_duplicate_issue_cannot_win_scope_over_an_eligible_claim(self):
        fake = Fake([
            issue(1, "same", "other", state="closed", reason="completed"),
            issue(2, "same", "shared-engine", comments=1),
            issue(3, "distinct", "shared-engine", comments=1),
        ], {2: [comment(2, 20)], 3: [comment(3, 21, author="dot-b")]})
        queue = Queue(fake, NOW)
        self.assertEqual(queue.status(2), "duplicate-of-#1")
        with self.assertRaises(QueueError):
            queue.check(2, 20)
        self.assertEqual(queue.status(3), "claimed")
        self.assertEqual(queue.check(3, 21)["claim"], receipt(3, 21))

    def test_key_deduplicates_before_and_after_a_create(self):
        args = SimpleNamespace(command="new", key="map-fixture", lock=["tests/map_decode.rs"],
                               depends_on=[], title="Cover one case", reference="none",
                               done_when="The synthetic run exits successfully.")
        fake = Fake()
        self.assertEqual(execute(fake, args), {"issue": 1, "created": True, "duplicate": None})
        self.assertEqual(execute(fake, args), {"issue": 1, "created": False})
        self.assertEqual(len(fake.mutations), 1)
        fake.issues.append(issue(2, key="map-fixture", locks="tests/different.rs"))
        self.assertEqual(Queue(fake, NOW).status(2), "duplicate-of-#1")

    def test_unstructured_open_work_requires_inspection(self):
        legacy = issue(2, comments=1) | {"body": "**Scope:** old issue"}
        unknown = pr(4, 7, 40)
        fake = Fake([issue(1), legacy], {2: [comment(2, 13)]}, [unknown])
        self.assertEqual(Queue(fake, NOW).review(), sorted([receipt(2, 13), unknown["html_url"]]))
        args = SimpleNamespace(command="claim", issue=1, plan="Check the file", reviewed_legacy=False)
        with self.assertRaises(QueueError):
            execute(fake, args)
        self.assertFalse(fake.mutations)

    def test_claim_readback_loses_to_simultaneous_earlier_claim(self):
        fake = Fake([issue(1)])
        fake.after_claim = lambda api, n, sent: api.comments[n].append(
            comment(n, 99, time=sent["created_at"], author="rival"))
        args = SimpleNamespace(command="claim", issue=1, plan="Check the file", reviewed_legacy=False)
        with self.assertRaisesRegex(QueueError, "Posted .* not the winner"):
            execute(fake, args)
        self.assertEqual(len(fake.mutations), 1)

    def test_malformed_metadata_is_manual(self):
        self.assertIsNone(metadata(issue(1, locks="src/../other.rs")))
        item = issue(1)
        item["body"] += "\nWork-Key: other"
        self.assertIsNone(metadata(item))


if __name__ == "__main__":
    unittest.main()
