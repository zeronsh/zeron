#!/usr/bin/env python3

from __future__ import annotations

import calendar
import json
import os
import re
import sys
import time
import urllib.error
import urllib.request
from urllib.parse import quote
from dataclasses import dataclass, field

RUNNERS = ("linux", "windows", "macos")
RESOURCES = ("total", "macos", "windows")
ADMIT_PREFIX = "admit"
UNRESERVED_JOBS = ("plan",)
RESERVATION = re.compile(r"\b(linux|windows|macos)=(\d+)\b")
MAX_RESERVATION = {"linux": 10, "windows": 3, "macos": 3}
CREATE_GRACE = 10 * 60
UNSEEN_GRACE = 90 * 60
LATE_JOBS = {"linux": 2, "windows": 0, "macos": 0}
UNRESPONSIVE_GRACE = 3 * 60
STALL_SECONDS = 10 * 60
KEEP_WAITING_SHARE = 4
PRIORITY_LABEL = "ci:priority"
LOCK_LABEL = "ci:lock"
LOCK_HOURS = 6
PR_CLAIM = re.compile(r"#(\d+)\s*$")


def parse_reservation(name: str) -> dict[str, int] | None:
    found = dict((k, int(v)) for k, v in RESERVATION.findall(name))
    if not found:
        return None
    return {r: min(found.get(r, 0), MAX_RESERVATION[r]) for r in RUNNERS}


def need_of(counts: dict[str, int]) -> dict[str, int]:
    return {"total": sum(counts.values()), "macos": counts["macos"], "windows": counts["windows"]}


def runner_of(job: dict) -> str:
    labels = " ".join(job.get("labels") or []).lower()
    if "windows" in labels:
        return "windows"
    if "macos" in labels:
        return "macos"
    return "linux"


def is_admit(job: dict) -> bool:
    return job["name"].startswith(ADMIT_PREFIX)


def held(declared: dict[str, int], jobs: list[dict], since_admitted: float = 0) -> dict[str, int]:
    done = {r: 0 for r in RUNNERS}
    active = {r: 0 for r in RUNNERS}
    for job in jobs:
        if is_admit(job) or job["name"] in UNRESERVED_JOBS:
            continue
        if job.get("conclusion") == "skipped":
            continue
        bucket = done if job["status"] == "completed" else active
        bucket[runner_of(job)] += 1
    if since_admitted > UNSEEN_GRACE:
        return active
    if since_admitted > CREATE_GRACE:
        return {r: active[r] + min(max(declared[r] - done[r] - active[r], 0), LATE_JOBS[r]) for r in RUNNERS}
    return {r: max(declared[r] - done[r], active[r], 0) for r in RUNNERS}


def stalled_for(jobs: list[dict]) -> float:
    ages = [seconds_since(job.get("created_at")) for job in jobs
            if job.get("status") == "queued" and not is_admit(job) and job["name"] not in UNRESERVED_JOBS
            and runner_of(job) != "macos"]
    return max(ages, default=0)


def seconds_since(timestamp: str | None) -> float:
    if not timestamp:
        return 0
    return time.time() - calendar.timegm(time.strptime(timestamp, "%Y-%m-%dT%H:%M:%SZ"))


@dataclass
class Waiter:
    run_id: int
    key: tuple
    need: dict[str, int]
    running: bool
    pr: int | None = None
    ignored: bool = False


@dataclass
class Holding:
    need: dict[str, int]
    pr: int | None = None
    stalled: float = 0


@dataclass
class Snapshot:
    waiters: list[Waiter] = field(default_factory=list)
    holding: list[Holding] = field(default_factory=list)
    priority: set[int] = field(default_factory=set)
    locked: set[int] = field(default_factory=set)
    lock_times: dict[int, str] = field(default_factory=dict)


@dataclass
class Decision:
    admit: bool
    position: int
    used: dict[str, int]
    ahead: dict[str, int]


def add(a: dict[str, int], b: dict[str, int], sign: int = 1) -> dict[str, int]:
    return {r: a[r] + sign * b[r] for r in RESOURCES}


def bigger(a: dict[str, int], b: dict[str, int]) -> dict[str, int]:
    return {r: max(a[r], b[r]) for r in RESOURCES}


def rank(w: Waiter, snapshot: Snapshot) -> tuple:
    if w.pr in snapshot.locked:
        return (0, snapshot.lock_times.get(w.pr, ""), w.key)
    return (1 if w.pr in snapshot.priority else 2, "", w.key)


def decide(me: int, mine: dict[str, int], snapshot: Snapshot, budget: dict[str, int]) -> Decision:
    zero = {r: 0 for r in RESOURCES}
    full = need_of(MAX_RESERVATION)
    order = sorted(snapshot.waiters, key=lambda w: rank(w, snapshot))
    self_ = next((w for w in order if w.run_id == me), None)
    position = order.index(self_) if self_ is not None else len(order)
    ahead_of_me = order[:position]
    my_lock = self_.pr if self_ is not None and self_.pr in snapshot.locked else None

    def lock_is_older(pr: int) -> bool:
        return (snapshot.lock_times.get(pr, ""), pr) < (snapshot.lock_times.get(my_lock, ""), my_lock)

    lock_use = {pr: dict(zero) for pr in snapshot.locked}
    used = dict(zero)
    for h in snapshot.holding:
        if h.pr in snapshot.locked:
            lock_use[h.pr] = add(lock_use[h.pr], h.need)
        else:
            used = add(used, h.need)
    for pr in snapshot.locked:
        if my_lock is None or (pr != my_lock and lock_is_older(pr)):
            used = add(used, bigger(full, lock_use[pr]))
        else:
            used = add(used, lock_use[pr])
    for w in ahead_of_me:
        if w.running:
            used["total"] += 1

    ahead = dict(zero)
    for w in ahead_of_me:
        if w.ignored:
            continue
        if w.pr in snapshot.locked and (my_lock is None or lock_is_older(w.pr)):
            continue
        ahead = add(ahead, w.need)

    fits = all(used[r] + ahead[r] + min(mine[r], budget[r]) <= budget[r]
               for r in RESOURCES if mine[r] > 0)
    return Decision(fits, position, used, ahead)


def mark_unresponsive(me: int, snapshot: Snapshot, budget: dict[str, int], since: dict[int, float],
                      now: float, grace: float = UNRESPONSIVE_GRACE) -> None:
    for w in sorted(snapshot.waiters, key=lambda w: rank(w, snapshot)):
        if w.run_id == me or not w.running:
            continue
        if decide(w.run_id, w.need, snapshot, budget).admit:
            first = since.setdefault(w.run_id, now)
            w.ignored = now - first > grace
        else:
            since.pop(w.run_id, None)
    live = {w.run_id for w in snapshot.waiters}
    for run in [r for r in since if r not in live]:
        del since[run]


def should_yield(me: int, snapshot: Snapshot, budget: dict[str, int],
                 stall: float = STALL_SECONDS) -> bool:
    if not any(h.stalled > stall for h in snapshot.holding):
        return False
    keep = max(2, budget["total"] // KEEP_WAITING_SHARE)
    running = [w.run_id for w in sorted(snapshot.waiters, key=lambda w: rank(w, snapshot)) if w.running]
    return me in running and running.index(me) >= keep


class RateLimited(Exception):
    def __init__(self, wait: float):
        super().__init__(f"rate limited for {wait:.0f}s")
        self.wait = wait


class Api:
    def __init__(self, token: str, base: str):
        self.token = token
        self.base = base
        self.cache: dict[str, tuple[str, object]] = {}
        self.remaining = 1000
        self.requests = 0

    def get(self, path: str):
        url = self.base + path
        headers = {
            "Authorization": f"Bearer {self.token}",
            "Accept": "application/vnd.github+json",
            "X-GitHub-Api-Version": "2022-11-28",
        }
        cached = self.cache.get(url)
        if cached:
            headers["If-None-Match"] = cached[0]
        request = urllib.request.Request(url, headers=headers)
        try:
            with urllib.request.urlopen(request, timeout=30) as response:
                self._note(response.headers)
                body = json.load(response)
                etag = response.headers.get("ETag")
                if etag:
                    self.cache[url] = (etag, body)
                return body
        except urllib.error.HTTPError as error:
            self._note(error.headers)
            if error.code == 304 and cached:
                return cached[1]
            if error.code in (403, 429):
                retry = error.headers.get("Retry-After")
                reset = error.headers.get("X-RateLimit-Reset")
                if retry:
                    raise RateLimited(float(retry)) from error
                if error.headers.get("X-RateLimit-Remaining") == "0" and reset:
                    raise RateLimited(max(30.0, float(reset) - time.time())) from error
            raise

    def _note(self, headers) -> None:
        if headers is None:
            return
        remaining = headers.get("X-RateLimit-Remaining")
        if remaining is not None:
            self.remaining = int(remaining)
            self.requests += 1


class Scheduler:

    REFRESH = 300

    def __init__(self, api: Api, repo: str, workflow_id: int):
        self.api = api
        self.repo = repo
        self.workflow_id = workflow_id
        self.jobs: dict[int, tuple[str, float, list[dict]]] = {}

    def run_jobs(self, run: dict) -> list[dict]:
        cached = self.jobs.get(run["id"])
        now = time.time()
        if cached and cached[0] == run["updated_at"] and now - cached[1] < self.REFRESH:
            return cached[2]
        jobs: list[dict] = []
        page = 1
        while True:
            data = self.api.get(f"/repos/{self.repo}/actions/runs/{run['id']}/jobs"
                                f"?filter=latest&per_page=100&page={page}")
            jobs.extend(data["jobs"])
            if len(data["jobs"]) < 100:
                break
            page += 1
        self.jobs[run["id"]] = (run["updated_at"], now, jobs)
        return jobs

    def snapshot(self) -> Snapshot:
        runs: list[dict] = []
        page = 1
        while True:
            data = self.api.get(f"/repos/{self.repo}/actions/workflows/{self.workflow_id}/runs"
                                f"?status=in_progress&per_page=100&page={page}")
            runs.extend(data["workflow_runs"])
            if len(data["workflow_runs"]) < 100:
                break
            page += 1
        live = {run["id"] for run in runs}
        self.jobs = {k: v for k, v in self.jobs.items() if k in live}

        lock_times = self.locks()
        snap = Snapshot(priority=self.labelled(PRIORITY_LABEL), locked=set(lock_times), lock_times=lock_times)
        special = snap.priority | snap.locked
        for run in runs:
            jobs = self.run_jobs(run)
            admit = next((j for j in jobs if is_admit(j)), None)
            if admit is None:
                continue
            declared = parse_reservation(admit["name"])
            if declared is None:
                continue
            pr = self.verified_pr(admit["name"], run, special)
            if admit["status"] != "completed":
                snap.waiters.append(Waiter(run["id"], (admit["created_at"], admit["id"]),
                                           need_of(declared), admit["status"] == "in_progress", pr))
            elif admit["conclusion"] == "success":
                since = seconds_since(admit.get("completed_at"))
                snap.holding.append(Holding(need_of(held(declared, jobs, since)), pr, stalled_for(jobs)))
        return snap

    def labelled(self, label: str) -> set[int]:
        found: set[int] = set()
        page = 1
        while True:
            issues = self.api.get(f"/repos/{self.repo}/issues?state=open&labels={quote(label)}"
                                  f"&per_page=100&page={page}")
            found |= {i["number"] for i in issues if "pull_request" in i}
            if len(issues) < 100:
                return found
            page += 1

    def locks(self) -> dict[int, str]:
        hours = float(os.environ.get("CI_LOCK_HOURS") or LOCK_HOURS)
        locked: dict[int, str] = {}
        for number in self.labelled(LOCK_LABEL):
            added = None
            page = 1
            while True:
                events = self.api.get(f"/repos/{self.repo}/issues/{number}/events?per_page=100&page={page}")
                for event in events:
                    if event.get("event") == "labeled" and event.get("label", {}).get("name") == LOCK_LABEL:
                        added = event["created_at"]
                if len(events) < 100:
                    break
                page += 1
            if added and seconds_since(added) < hours * 3600:
                locked[number] = added
        return locked

    def verified_pr(self, admit_name: str, run: dict, special: set[int]) -> int | None:
        match = PR_CLAIM.search(admit_name)
        if not match or int(match.group(1)) not in special or run.get("event") != "pull_request":
            return None
        number = int(match.group(1))
        pull = self.api.get(f"/repos/{self.repo}/pulls/{number}")
        return number if pull.get("head", {}).get("sha") == run.get("head_sha") else None


def env_int(name: str, default: int) -> int:
    value = os.environ.get(name, "").strip()
    return int(value) if value.isdigit() else default


def summary(text: str) -> None:
    print(text)
    path = os.environ.get("GITHUB_STEP_SUMMARY")
    if path:
        with open(path, "a") as f:
            f.write(text + "\n")


def main() -> int:
    mine_counts = parse_reservation(os.environ["CI_RESERVATION"])
    if mine_counts is None:
        print(f"::warning::unreadable reservation {os.environ['CI_RESERVATION']!r}; not waiting")
        return 0
    mine = need_of(mine_counts)
    if os.environ.get("CI_ADMISSION", "on").lower() in ("off", "false", "0"):
        summary("Admission control is off (CI_ADMISSION); starting at once.")
        return 0
    if mine["total"] <= 1:
        summary("Nothing to test but the result job; starting at once.")
        return 0

    budget = {
        "total": env_int("CI_BUDGET_TOTAL", 20),
        "macos": env_int("CI_BUDGET_MACOS", 5),
        "windows": env_int("CI_BUDGET_WINDOWS", 10),
    }
    max_wait = env_int("MAX_WAIT_MINUTES", 120) * 60
    debounce = env_int("CI_DEBOUNCE_SECONDS", 60) if os.environ.get("GITHUB_EVENT_NAME") == "pull_request" else 0

    repo = os.environ["GITHUB_REPOSITORY"]
    me = int(os.environ["GITHUB_RUN_ID"])
    api = Api(os.environ["GITHUB_TOKEN"], os.environ.get("GITHUB_API_URL", "https://api.github.com"))
    started = time.time()

    if debounce:
        print(f"Waiting {debounce}s for further pushes")
        time.sleep(debounce)

    try:
        workflow_id = api.get(f"/repos/{repo}/actions/runs/{me}")["workflow_id"]
    except (OSError, RateLimited, KeyError, ValueError) as error:
        print(f"::warning::admission unavailable ({error}); starting at once")
        return 0
    scheduler = Scheduler(api, repo, workflow_id)

    print(f"Reservation {mine}; budget {budget}")
    failures = 0
    last = None
    admissible_since: dict[int, float] = {}
    while True:
        waited = time.time() - started
        try:
            snap = scheduler.snapshot()
            failures = 0
        except RateLimited as error:
            print(f"::warning::{error}")
            if error.wait > 600 or waited + error.wait > max_wait:
                summary("::warning::Admission gave up (API rate limit); starting without a reservation.")
                return 0
            time.sleep(error.wait)
            continue
        except (OSError, KeyError, ValueError) as error:
            failures += 1
            print(f"::warning::admission poll failed ({error})")
            if failures >= 5:
                summary("::warning::Admission unavailable (API errors); starting without a reservation.")
                return 0
            time.sleep(30)
            continue

        mark_unresponsive(me, snap, budget, admissible_since, time.time())
        decision = decide(me, mine, snap, budget)
        ignored = sorted(w.run_id for w in snap.waiters if w.ignored)
        state = (decision.position, tuple(decision.used.values()), tuple(decision.ahead.values()), tuple(ignored))
        if state != last:
            print(f"[{waited / 60:5.1f} min] position {decision.position}, in use {decision.used}, "
                  f"needed ahead {decision.ahead}, {len(snap.waiters)} waiting, "
                  f"priority {sorted(snap.priority) or '-'}, locked {sorted(snap.locked) or '-'}, "
                  f"ignored (not taking their turn) {ignored or '-'}, API quota left {api.remaining}")
            last = state
        if decision.admit:
            summary(f"Admitted after {waited / 60:.1f} min (reservation `{os.environ['CI_RESERVATION']}`, "
                    f"in use {decision.used}, budget {budget}, {api.requests} API requests).")
            return 0
        if should_yield(me, snap, budget):
            summary(f"::notice::Admitted runs' jobs are queued behind waiting admit jobs; after "
                    f"{waited / 60:.1f} min this run gives its runner back and starts without a reservation.")
            return 0
        if waited > max_wait:
            summary(f"::warning::Admission waited {waited / 60:.0f} min; starting without a reservation.")
            return 0

        interval = {0: 30, 1: 60, 2: 120}.get(decision.position, 300)
        if api.remaining < 400:
            interval = max(interval, 600)
        time.sleep(interval)


if __name__ == "__main__":
    sys.exit(main())
