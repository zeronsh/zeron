#!/usr/bin/env python3
"""Mock-only checks of compositor_host.py's attach rules: every refusal and the
accepted case, with fake checkouts, profiles, passwd files, processes and lock
holders in a scratch folder under $DEVTMP. The accepted case uses the exact
synthetic passwd and isolated HOME 01's isolate.py gives the sandbox, and a
stand-in for 01's isolation_checks.require (which returns the exact profile
or raises). No engine, socket, display or network is used.

    python3 -B design-lab/tests/compositor_host_test.py
"""
import json
import inspect
import os
from pathlib import Path
import pwd
import shutil
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import compositor_host as CH  # noqa: E402

RESULTS = []


def check(name, cond, detail=""):
    RESULTS.append(bool(cond))
    print(("ok   " if cond else "FAIL ") + name + ("" if cond else f"  {detail}"))


def refused(name, fn, want):
    try:
        fn()
    except CH.Refused as e:
        check(name, want in str(e), f"refused for another reason: {e}")
        return
    check(name, False, "accepted")


# static copy of the layout 01's runner (c37272465) leaves after one start:
#   <root>/profiles/<lane>-NAME/            the profile (writable in the sandbox)
#       .parity-profile, home/, ipc-token
#   <root>/profiles/.isolate-<lane>-NAME/   runner state, 0700, read-only inside
#       marker.json  {"uid", "made", "nonce", "profile", "used"}  (claim_profile, then _profile(mark_used=True))
MARKER_FIXTURE = '{"uid": %d, "made": 1765630000.25, "nonce": "3f9a0c11d2e4b507", "profile": "%s", "used": true}'


def make_profile(path, uid, used=True, mode=0o700, marker=None, state_mode=0o700):
    (path / "home").mkdir(parents=True)
    os.chmod(path, mode)
    state = path.parent / (".isolate-" + path.name)
    state.mkdir(mode=0o700)
    os.chmod(state, state_mode)
    text = MARKER_FIXTURE % (uid, path) if marker is None else marker
    if marker is None and not used:
        text = text.replace('"used": true', '"used": false')
    (state / "marker.json").write_text(text)
    (path / CH.MARK).write_text("made by design-lab/parity/launch.py\n")
    (path / "ipc-token").write_text("not-a-real-token\n")
    return path


def synthetic_passwd(folder, profile, uid):
    """01's isolate.py synthetic passwd (isolate.py _plan), byte for byte."""
    pw = pwd.getpwuid(uid)
    folder.mkdir(parents=True, exist_ok=True)
    f = folder / "passwd"
    f.write_text(f"{pw.pw_name}:x:{uid}:{os.getgid()}::{profile}/home:/bin/sh\nnobody:x:65534:65534::/:/usr/bin/nologin\n")
    return f


def main():
    devtmp = Path(os.environ.get("DEVTMP", Path(pwd.getpwuid(os.getuid()).pw_dir) / "Documents/dev/tmp"))
    tmp = Path(tempfile.mkdtemp(prefix="p10-host-test-", dir=devtmp)).resolve()
    uid = os.getuid()
    try:
        root = tmp / "design-parity-mock"
        checkout = root / "01" / "design-lab" / "tests" / "compositor_host.py"
        checkout.parent.mkdir(parents=True)
        checkout.write_text("# stand-in path\n")
        profiles = root / "profiles"
        prof = make_profile(profiles / "01-p10host", uid)
        passwd = synthetic_passwd(tmp / "etc", prof, uid)
        env = {"PARITY_ISOLATED": "1", "HOME": str(prof / "home")}
        eenv = {"ZERON_DATA_DIR": str(prof), "PARITY_ISOLATED": "1", "HOME": str(prof / "home"),
                "ZERON_IPC_TOKEN_FILE": str(prof / "ipc-token"), "ZERON_IPC_PORT": "45123"}

        def go(profile=prof, env=env, procs=None, holder=lambda p: 777, checkout=checkout, passwd=passwd,
               private_pid=True, shared=lambda p: p):
            procs = [(777, dict(eenv))] if procs is None else procs
            return CH.attach_target(profile, env, procs, holder, checkout=checkout, private_pid=private_pid,
                                    passwd=passwd, shared=shared)

        # accepted: the exact synthetic passwd and isolated HOME of 01's sandbox
        t = go()
        check("accepted: 01's synthetic passwd + isolated HOME, the engine's own port, the profile's token",
              t["port"] == 45123 and t["token_file"] == prof / "ipc-token" and t["engine_pid"] == 777
              and t["out"] == prof / CH.OUT_NAME, t)
        check("trusted root from the checkout path, no literal scratch name",
              CH.trusted_root(checkout) == root and "4b15" not in Path(CH.__file__).read_text())
        check("passwd home read from the synthetic passwd", CH.passwd_home(uid, passwd) == str(prof / "home"))
        # 01's verifier, isolation_checks.require: required; anything but the
        # exact profile string refuses, before any process or token is read
        def no_engine_read(shared):
            seen = []

            def procs_spy():
                seen.append("procs")
                return [(777, dict(eenv))]

            def holder_spy(p):
                seen.append("lock")
                return 777
            try:
                CH.attach_target(prof, env, procs_spy, holder_spy, checkout=checkout, passwd=passwd, shared=shared)
            except CH.Refused as e:
                return str(e), seen
            return None, seen
        calls = []
        t = go(shared=lambda p: calls.append(p) or p)
        check("the verifier gets the profile as a plain string and its exact answer is accepted",
              calls == [str(prof)] and type(calls[0]) is str and t["verifier"] is not None and t["profile"] == prof, calls)
        for name, shared, want in (
            ("missing", None, "not available"),
            ("not callable", "require", "not available"),
            ("raising RuntimeError (outside the sandbox)", lambda p: (_ for _ in ()).throw(
                RuntimeError("not inside the isolated sandbox: PID 1 is systemd")), "refused: RuntimeError: not inside"),
            ("raising anything else", lambda p: 1 / 0, "refused: ZeroDivisionError"),
            ("returning None", lambda p: None, "returned NoneType"),
            ("returning True", lambda p: True, "returned bool"),
            ("returning a Path", lambda p: Path(p), "returned PosixPath"),
            ("returning another profile", lambda p: str(root / "profiles" / "other"), "not exactly"),
            ("returning the profile with a trailing slash", lambda p: p + "/", "not exactly"),
            ("returning an empty string", lambda p: "", "not exactly"),
            ("returning a str subclass", lambda p: type("S", (str,), {})(p), "returned S"),
            ("returning a failures list", lambda p: [], "returned list"),
        ):
            why, seen = no_engine_read(shared)
            check(f"verifier {name}: refused before any process or token is read",
                  why is not None and want in why and seen == [], (why, seen))
        parity = root / "01" / "design-lab" / "parity"
        refused("auto: all local markers pass but no isolation_checks.py in the checkout: refused",
                lambda: CH.attach_target(prof, env, [(777, dict(eenv))], lambda p: 777, checkout=checkout, passwd=passwd), "not in the bound checkout")
        parity.mkdir(parents=True)
        (parity / "isolate.py").write_text("def inside_check(profile):\n    return []\n")
        refused("auto: the old isolate.inside_check name is not used",
                lambda: CH.attach_target(prof, env, [(777, dict(eenv))], lambda p: 777, checkout=checkout, passwd=passwd), "not in the bound checkout")
        ic = parity / "isolation_checks.py"
        ic.write_text("def other(profile):\n    return profile\n")
        refused("auto: isolation_checks.py without require: refused",
                lambda: CH.attach_target(prof, env, [(777, dict(eenv))], lambda p: 777, checkout=checkout, passwd=passwd), "no callable require")
        ic.write_text("require = 'x'\n")
        refused("auto: a require that is not callable: refused",
                lambda: CH.attach_target(prof, env, [(777, dict(eenv))], lambda p: 777, checkout=checkout, passwd=passwd), "no callable require")
        ic.write_text("raise ImportError('broken')\n")
        refused("auto: an isolation_checks.py that cannot load: refused",
                lambda: CH.attach_target(prof, env, [(777, dict(eenv))], lambda p: 777, checkout=checkout, passwd=passwd), "could not load")
        real_ic = tmp / "real-ic.py"
        real_ic.write_text("def require(profile=None):\n    return profile\n")
        ic.unlink()
        ic.symlink_to(real_ic)
        refused("auto: an isolation_checks.py that is a symlink: refused",
                lambda: CH.attach_target(prof, env, [(777, dict(eenv))], lambda p: 777, checkout=checkout, passwd=passwd), "not in the bound checkout")
        ic.unlink()
        # 01's require as in c37272465 (plan in state_dir(profile)/cfg.json): plan missing -> raises
        ic.write_text(
            "import json, os\n"
            "def require(profile=None):\n"
            "    try:\n"
            "        with open(os.path.join(os.path.dirname(str(profile)), '.isolate-' + os.path.basename(str(profile)), 'cfg.json')) as f:\n"
            "            cfg = json.load(f)\n"
            "        bad = ['the plan names another profile'] if cfg.get('profile') != str(profile) else []\n"
            "    except (OSError, ValueError) as e:\n"
            "        bad = [f'no runner plan: {type(e).__name__}']\n"
            "    if bad:\n"
            "        raise RuntimeError('not inside the isolated sandbox: ' + '; '.join(bad))\n"
            "    return str(profile)\n")
        refused("auto: require raising (no runner plan in the profile): refused",
                lambda: CH.attach_target(prof, env, [(777, dict(eenv))], lambda p: 777, checkout=checkout, passwd=passwd), "no runner plan")
        plan = CH.state_dir(prof) / "cfg.json"
        plan.write_text(json.dumps({"profile": str(profiles / "01-x")}))
        refused("auto: require raising (the plan names another profile): refused",
                lambda: CH.attach_target(prof, env, [(777, dict(eenv))], lambda p: 777, checkout=checkout, passwd=passwd), "names another profile")
        plan.write_text(json.dumps({"profile": str(prof)}))
        t = CH.attach_target(prof, env, [(777, dict(eenv))], lambda p: 777, checkout=checkout, passwd=passwd)
        check("auto: the fixed entrypoint isolation_checks.require from the bound checkout is used",
              t["port"] == 45123 and t["verifier"].__module__ == "parity_isolation_checks_for_p10", t)
        plan.unlink()
        shutil.rmtree(parity)

        # the final gate: the same verifier on the final environment, right
        # before the one token read
        answers = iter([str(prof), "boom"])
        reads = []

        def flips(p):
            a = next(answers)
            if a == "boom":
                raise RuntimeError("not inside the isolated sandbox: environment keys differ: ['EXTRA']")
            return a
        t = go(shared=flips)
        real_open = CH.os.open

        def open_spy(path, *a, **k):
            reads.append(str(path))
            return real_open(path, *a, **k)
        CH.os.open = open_spy
        try:
            refused("final gate: the verifier passing at startup but failing on the final environment refuses",
                    lambda: CH.read_token(t), "environment keys differ")
            check("  (the token was not opened)", reads == [], reads)
            t2 = go(shared=lambda p: p)
            reads.clear()
            check("final gate passing: the token is read once, after the verifier",
                  CH.read_token(t2) == "not-a-real-token" and reads == [str(prof / "ipc-token")], reads)
            t3 = go(shared=lambda p: p)
            t3["verifier"] = lambda p: Path(p)
            reads.clear()
            refused("final gate: a malformed answer on the final environment refuses", lambda: CH.read_token(t3), "returned PosixPath")
            check("  (the token was not opened)", reads == [], reads)
            t4 = go(shared=lambda p: p)
            (prof / "ipc-token").unlink()
            (prof / "ipc-token").symlink_to(tmp / "secret")
            (tmp / "secret").write_text("x")
            reads.clear()
            refused("final gate: a token swapped for a link after the checks refuses", lambda: CH.read_token(t4), "not a regular file")
            check("  (the link was not opened)", reads == [], reads)
            (prof / "ipc-token").unlink()
            (prof / "ipc-token").write_text("not-a-real-token\n")
        finally:
            CH.os.open = real_open
        check("state_dir as 01's isolate.state_dir: beside the profile", CH.state_dir(prof) == profiles / ".isolate-01-p10host")
        deep = make_profile(root / "runs" / "a" / "01-p", uid)
        refused("a claimed profile deeper in the root (01 puts profiles only in <root>/profiles)",
                lambda: go(profile=deep), "not " + str(profiles) + "/01-NAME")
        lane2 = make_profile(profiles / "02-p10host", uid)
        refused("another lane's profile", lambda: go(profile=lane2), "/01-NAME")
        bad_name = make_profile(profiles / "01-P10", uid)
        refused("a profile name 01's runner would not make", lambda: go(profile=bad_name), "/01-NAME")

        # the sandbox
        refused("outside 01's sandbox", lambda: go(env={"HOME": str(prof / "home")}), "not inside lane 01's isolated sandbox")
        refused("HOME is not the profile's", lambda: go(env={"PARITY_ISOLATED": "1", "HOME": str(tmp)}), "not this profile's sandbox")
        host_pw = tmp / "host-passwd"
        host_pw.write_text(f"{pwd.getpwuid(uid).pw_name}:x:{uid}:{os.getgid()}::{pwd.getpwuid(uid).pw_dir}:/bin/bash\n")
        refused("the host's passwd (not 01's synthetic one)", lambda: go(passwd=host_pw), "not 01's synthetic passwd")
        refused("no passwd file", lambda: go(passwd=tmp / "none"), "not 01's synthetic passwd")
        refused("not in a private PID namespace", lambda: go(private_pid=False), "private PID namespace")
        seen = []

        def procs_spy():
            seen.append(1)
            return [(777, dict(eenv))]
        refused("no process is read before the sandbox checks pass",
                lambda: CH.attach_target(prof, {"HOME": str(prof / "home")}, procs_spy, lambda p: 777,
                                         checkout=checkout, passwd=passwd), "not inside")
        check("  (the process list was not asked for)", seen == [], seen)
        fake = tmp / "proc" / "1"
        fake.mkdir(parents=True)
        (fake / "comm").write_text("bwrap\n")
        check("private PID namespace told by PID 1's comm = bwrap (01's test)", CH.private_pid_namespace(tmp / "proc") is True)
        (fake / "comm").write_text("systemd\n")
        check("host PID namespace refused", CH.private_pid_namespace(tmp / "proc") is False)
        (fake / "comm").unlink()
        check("no PID 1 comm: refused", CH.private_pid_namespace(tmp / "proc") is False)

        # the trusted root and the profile
        outside = tmp / "elsewhere" / "tests" / "compositor_host.py"
        outside.parent.mkdir(parents=True)
        refused("a checkout outside any design-parity-* folder", lambda: go(checkout=outside), "no trusted root")
        refused("a relative checkout path", lambda: go(checkout=Path("design-lab/tests/compositor_host.py")), "absolute")
        link_root = tmp / "design-parity-link"
        link_root.symlink_to(root)
        refused("a checkout reached through a symlink", lambda: go(checkout=link_root / "01/design-lab/tests/compositor_host.py"), "symlink")
        other = make_profile(tmp / "outside-root" / "01-p", uid)
        refused("a profile outside the trusted root", lambda: go(profile=other), "/01-NAME")
        refused("the root itself as profile", lambda: go(profile=root), "/01-NAME")
        refused("the profiles folder as profile", lambda: go(profile=profiles), "/01-NAME")
        refused("a profile holding the checkout", lambda: go(profile=root / "01" / "design-lab"), "/01-NAME")
        refused("a non-normal profile path", lambda: go(profile=Path(str(prof) + "/../01-p10host")), "plain absolute")
        refused("a relative profile", lambda: go(profile=Path("profiles/01-p10host")), "plain absolute")
        via = profiles / "01-via-link"
        via.symlink_to(prof)
        refused("a profile reached through a symlink", lambda: go(profile=via), "symlink")
        refused("a missing profile", lambda: go(profile=profiles / "01-gone"), "no such profile")
        open_prof = make_profile(profiles / "01-open", uid, mode=0o755)
        refused("a profile others can read", lambda: go(profile=open_prof), "private folder")

        # the claim: only state_dir(profile)/marker.json, as 01's runner writes it
        unused = make_profile(profiles / "01-fresh", uid, used=False)
        refused("a claimed profile no run started (used false)", lambda: go(profile=unused), "not a run 01's runner started")
        foreign = make_profile(profiles / "01-foreign", uid + 1)
        refused("a marker of another uid", lambda: go(profile=foreign), "marker uid")
        swapped = make_profile(profiles / "01-swapped", uid, marker=MARKER_FIXTURE % (uid, prof))
        refused("a marker naming another profile", lambda: go(profile=swapped), "not a run 01's runner started")
        for name, text in (("used missing", '{"uid": %d, "profile": "%s"}'), ("used \"true\" as a string",
                           '{"uid": %d, "profile": "%s", "used": "true"}'), ("used 1", '{"uid": %d, "profile": "%s", "used": 1}')):
            q = make_profile(profiles / ("01-u" + str(abs(hash(name)) % 10**6)), uid)
            (CH.state_dir(q) / "marker.json").write_text(text % (uid, q))
            refused(f"a marker with {name}", lambda q=q: go(profile=q), "used")
        junk = make_profile(profiles / "01-junk", uid, marker="{not json")
        refused("an unreadable marker", lambda: go(profile=junk), "unreadable")
        listy = make_profile(profiles / "01-listy", uid, marker="[1, 2]")
        refused("a marker that is not an object", lambda: go(profile=listy), "not a marker")
        old = make_profile(profiles / "01-old", uid)
        shutil.rmtree(CH.state_dir(old))
        (old / ".isolated-profile").write_text(json.dumps({"uid": uid, "made": 0, "nonce": "00", "used": True}))
        refused("only the obsolete .isolated-profile in the profile: never used as a fallback", lambda: go(profile=old), "not claimed by 01's runner")
        nomarker = make_profile(profiles / "01-nomarker", uid)
        (CH.state_dir(nomarker) / "marker.json").unlink()
        (nomarker / ".isolated-profile").write_text(json.dumps({"uid": uid, "used": True, "profile": str(nomarker)}))
        refused("state folder without marker.json (old profile marker present): refused", lambda: go(profile=nomarker), "no ")
        linked = make_profile(profiles / "01-linked", uid)
        real_marker = tmp / "elsewhere-marker.json"
        real_marker.write_text(MARKER_FIXTURE % (uid, linked))
        (CH.state_dir(linked) / "marker.json").unlink()
        (CH.state_dir(linked) / "marker.json").symlink_to(real_marker)
        refused("a marker.json that is a symlink", lambda: go(profile=linked), "not a regular file")
        lstate = make_profile(profiles / "01-lstate", uid)
        moved = tmp / "moved-state"
        CH.state_dir(lstate).rename(moved)
        CH.state_dir(lstate).symlink_to(moved)
        refused("a state folder that is a symlink", lambda: go(profile=lstate), "private runner state folder")
        ostate = make_profile(profiles / "01-ostate", uid, state_mode=0o755)
        refused("a state folder others can read", lambda: go(profile=ostate), "private runner state folder")
        fstate = make_profile(profiles / "01-fstate", uid)
        shutil.rmtree(CH.state_dir(fstate))
        CH.state_dir(fstate).write_text("x")
        refused("a state path that is a file", lambda: go(profile=fstate), "private runner state folder")
        nomark = make_profile(profiles / "01-nomark", uid)
        (nomark / CH.MARK).unlink()
        refused("a profile the launcher did not make", lambda: go(profile=nomark), "no .parity-profile")
        check("the harness never reads the profile's .isolated-profile", ".isolated-profile\"" not in Path(CH.__file__).read_text()
              and "CLAIM" not in Path(CH.__file__).read_text())

        # the exact layout 01's own runner writes: its isolate.py copied into a
        # disposable design-parity-* root (scratch_root wants one directly in
        # ~/Documents/dev/tmp), claim_profile, then _profile(mark_used=True) as a
        # start does. No sandbox, engine or launcher runs.
        iso_src = Path(os.environ.get("P10_RUNNER_ISOLATE", CH.trusted_root(Path(CH.__file__)) / "01" / "design-lab" / "parity" / "isolate.py"))
        if iso_src.is_file() and not iso_src.is_symlink():
            fx = Path(tempfile.mkdtemp(prefix="design-parity-p10fx-", dir=devtmp)).resolve()
            try:
                import importlib.util
                iso_dst = fx / "01" / "design-lab" / "parity" / "isolate.py"
                iso_dst.parent.mkdir(parents=True)
                shutil.copyfile(iso_src, iso_dst)
                spec = importlib.util.spec_from_file_location("p10_runner_isolate_copy", iso_dst)
                iso = importlib.util.module_from_spec(spec)
                spec.loader.exec_module(iso)
                fx_checkout = fx / "01" / "design-lab" / "tests" / "compositor_host.py"
                fx_checkout.parent.mkdir(parents=True)
                fx_checkout.write_text("# stand-in path\n")
                rp = iso.claim_profile(fx / "profiles" / "01-p10host")
                check("01's runner: state_dir matches", iso.state_dir(rp) == CH.state_dir(rp), (iso.state_dir(rp), CH.state_dir(rp)))
                (rp / CH.MARK).write_text("made by design-lab/parity/launch.py\n")
                (rp / "home").mkdir(mode=0o700)
                (rp / "ipc-token").write_text("not-a-real-token\n")
                fx_pw = synthetic_passwd(fx / "etc", rp, uid)
                fx_env = {"PARITY_ISOLATED": "1", "HOME": str(rp / "home")}
                fx_eenv = dict(eenv, ZERON_DATA_DIR=str(rp), HOME=str(rp / "home"), ZERON_IPC_TOKEN_FILE=str(rp / "ipc-token"))

                def fx_go(profile=rp):
                    return CH.attach_target(profile, fx_env, [(777, fx_eenv)], lambda q: 777, checkout=fx_checkout,
                                            passwd=fx_pw, shared=lambda q: q)
                refused("01's runner: a claimed profile not started yet (used false) is refused", fx_go, "used False")
                iso._profile(rp, mark_used=True)
                meta = json.loads((iso.state_dir(rp) / iso.MARKER).read_text())
                check("01's runner: its marker has the static fixture's fields",
                      sorted(meta) == sorted(json.loads(MARKER_FIXTURE % (uid, rp))), sorted(meta))
                check("01's runner: the started profile with its own marker is accepted", fx_go()["port"] == 45123)
                check("01's runner: no marker is written into the profile", not (rp / ".isolated-profile").exists()
                      and sorted(os.listdir(rp)) == sorted([CH.MARK, "home", "ipc-token"]), os.listdir(rp))
            finally:
                shutil.rmtree(fx)
        else:
            print(f"skip 01's runner layout: no {iso_src}")

        # the engine
        refused("no engine visible", lambda: go(procs=[]), "0 zeron-engine")
        refused("other engines visible", lambda: go(procs=[(777, dict(eenv)), (778, dict(eenv, ZERON_DATA_DIR="/x"))]), "2 zeron-engine")
        refused("the engine of another profile", lambda: go(procs=[(777, dict(eenv, ZERON_DATA_DIR=str(other)))]), "uses the profile")
        refused("an engine not isolated", lambda: go(procs=[(777, {k: v for k, v in eenv.items() if k != "PARITY_ISOLATED"})]),
                "not this profile's isolated test engine")
        refused("an engine with another HOME", lambda: go(procs=[(777, dict(eenv, HOME=str(tmp)))]), "not this profile's isolated test engine")
        refused("an unrelated token file", lambda: go(procs=[(777, dict(eenv, ZERON_IPC_TOKEN_FILE=str(tmp / "ipc-token")))]), "token file")
        refused("no port in the engine's environment", lambda: go(procs=[(777, {k: v for k, v in eenv.items() if k != "ZERON_IPC_PORT"})]),
                "no IPC port")
        refused("a privileged port", lambda: go(procs=[(777, dict(eenv, ZERON_IPC_PORT="80"))]), "out of range")
        refused("engine.lock not held", lambda: go(holder=lambda p: None), "engine.lock is held by None")
        refused("engine.lock held by another pid", lambda: go(holder=lambda p: "999"), "held by '999'")
        (prof / "ipc-token").unlink()
        refused("no token file", lambda: go(), "missing")
        (prof / "ipc-token").symlink_to(tmp / "secret")
        refused("a token that is a symlink", lambda: go(), "not a regular file")
        (prof / "ipc-token").unlink()
        (prof / "ipc-token").write_text("not-a-real-token\n")
        (prof / CH.OUT_NAME).mkdir()
        refused("an output folder from an earlier run", lambda: go(), "exists")
        (prof / CH.OUT_NAME).rmdir()

        # approval: required beforehand, never made here
        pin = "5c" * 32  # inert pinned hash
        on = {"id": "design-lab", "status": "on", "hash": pin}
        ra = CH.require_approved
        refused("Design Lab not approved", lambda: ra({"plugins": [dict(on, status="review")]}, pin), "approve it beforehand")
        refused("Design Lab off", lambda: ra({"plugins": [dict(on, status="off")]}, pin), "approve it beforehand")
        refused("Design Lab without a status", lambda: ra({"plugins": [{"id": "design-lab", "hash": pin}]}, pin), "approve it beforehand")
        refused("Design Lab not installed", lambda: ra({"plugins": [dict(on, id="other")]}, pin), "not installed")
        # the exact pinned hash: missing or unexpected refuses
        for tag, row in (("no hash", {"id": "design-lab", "status": "on"}), ("null hash", dict(on, hash=None)),
                         ("empty hash", dict(on, hash="")), ("non-string hash", dict(on, hash=5))):
            refused(f"Design Lab with {tag}", lambda row=row: ra({"plugins": [row]}, pin), "hash is missing")
        for tag, h in (("another build", "6" * 64), ("upper case", pin.upper()), ("longer", pin + "5"), ("shorter", pin[:-1])):
            refused(f"Design Lab hash of {tag}", lambda h=h: ra({"plugins": [dict(on, hash=h)]}, pin), "is not the pinned")
        refused("two Design Lab entries", lambda: ra({"plugins": [dict(on), dict(on)]}, pin), "2 Design Lab entries")
        for bad in (None, "", "5" * 63, "5" * 65, "Z" * 64, pin.upper(), pin + "\n", 5):
            refused(f"pin {bad!r} refused", lambda bad=bad: ra({"plugins": [dict(on)]}, bad), "--expect-hash is required")
        check("Design Lab allowed beforehand with the pinned hash passes", ra({"plugins": [dict(on)]}, pin)["id"] == "design-lab")
        ma = inspect.getsource(CH.main_async)
        check("the pin is checked before the scenario and again after it",
              ma.index("require_approved(") < ma.index("scenario(") < ma.rindex("require_approved("))
        mn = inspect.getsource(CH.main)
        check("the pin is validated before any sandbox, process or token check",
              mn.index("pinned_hash(a.expect_hash)") < mn.index("check_sandbox(") < mn.index("read_token("))

        src = Path(CH.__file__).read_text()
        check("no approval calls in the harness", all(m not in src for m in ('"ReviewPlugin"', '"SignPlugin"', '"DecidePlugin"')))
        check("no port or output option", "--port" not in src and '"--out"' not in src)
        check("the environment is never changed by the harness", "os.environ[" not in src and "putenv" not in src
              and "environ.update" not in src and "environ.setdefault" not in src and "environ.pop" not in src)
        check("the token is read only through the final gate", src.count("token_file\"].read") == 0
              and src.count("read_token(target)") == 1)
        check("nothing taken from HOME or passwd for the root", "pw_dir" not in src and "Path.home()" not in src)
        check("glass classifier", CH.classify_glass(20, 90) == "native" and CH.classify_glass(1, 240) == "emulated"
              and CH.classify_glass(4, 230) == "unclear")
        rc = CH.main(["--profile", str(prof)])
        check("main refuses without --expect-hash", rc == 2, rc)
        rc = CH.main(["--profile", str(prof), "--expect-hash", "5" * 64])
        check("main refuses outside the sandbox (this test runs outside it)", rc == 2, rc)
    finally:
        shutil.rmtree(tmp)
    failed = RESULTS.count(False)
    print(f"{len(RESULTS) - failed} passed, {failed} failed")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
