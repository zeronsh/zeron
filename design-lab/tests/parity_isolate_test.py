#!/usr/bin/env python3
"""The isolated runner fails closed: python3 -B design-lab/tests/parity_isolate_test.py
No engine, window or agent runs: only bubblewrap with inert probes and stubs. No connection
leaves the sandbox's own loopback: no outside address is ever dialled, no host socket is
touched (planted sockets are only bound, never connected), the real home is never listed."""
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(HERE / "parity"))
import isolate as I  # noqa: E402
import isolation_checks as C  # noqa: E402

ROOT = I.scratch_root()
DEVTMP = I.REAL_HOME / "Documents/dev/tmp"
PROFILES = I.profiles_root()
SCRATCH = I.lane_scratch()


def inject(argv, *extra, at="--remount-ro"):
    """A deliberately leaky variant of a planned sandbox: extra bwrap options where a planned mount
    (or, with at="--", a planned setting) would go."""
    i = argv.index(at)
    return argv[:i] + list(extra) + argv[i:]


@unittest.skipUnless(os.access(I.BWRAP, os.X_OK), "bubblewrap missing")
class Isolated(unittest.TestCase):
    def setUp(self):
        SCRATCH.mkdir(mode=0o700, exist_ok=True)
        self.tmp = Path(tempfile.mkdtemp(prefix="iso-test-", dir=SCRATCH))  # binds live in this lane's scratch
        self.tag = f"{I.lane()}-t" + "".join(c for c in self.tmp.name.rsplit("-", 1)[-1].lower() if c.isalnum())
        self.made = []
        self.profile = self.fresh("profile")

    def tearDown(self):
        shutil.rmtree(self.tmp)
        for p in self.made:
            shutil.rmtree(p, ignore_errors=True)

    def path(self, name):
        p = PROFILES / f"{self.tag}-{name}"
        self.made += [p, I.state_dir(p)]
        return p

    def fresh(self, name):
        return I.claim_profile(self.path(name))

    def run_cmd(self, argv, **kw):
        return I.run(argv, capture_output=True, text=True, timeout=120, **kw)

    # -- the plain sandbox passes and works
    def test_fresh_profile_passes(self):
        self.assertEqual(I.canary(self.profile), [])

    def test_canary_does_not_use_the_profile_up(self):
        self.assertEqual(I.canary(self.profile), [])
        self.assertEqual(I.canary(self.profile), [])
        I.command(self.profile, ["/bin/true"])
        with self.assertRaisesRegex(I.Unsafe, "already started once"):
            I.command(self.profile, ["/bin/true"])

    def test_command_runs_after_the_canary(self):
        r = self.run_cmd(I.command(self.profile, ["/bin/sh", "-c", "echo ran"]))
        self.assertEqual((r.returncode, r.stdout.strip()), (0, "ran"), r.stderr)

    def test_engine_and_window_share_loopback(self):
        """One sandbox: a server and a client process started inside it talk over 127.0.0.1."""
        pair = ("import socket,subprocess,sys\ns=socket.socket();s.bind(('127.0.0.1',0));s.listen(1)\n"
                "c=subprocess.Popen([sys.executable,'-I','-c',\"import socket,sys;c=socket.create_connection(('127.0.0.1',%d));"
                "c.sendall(b'hello');print(c.recv(5).decode())\"%s.getsockname()[1]])\n"
                "a,_=s.accept();a.sendall(a.recv(5));a.close();c.wait()")
        r = self.run_cmd(I.command(self.profile, ["/usr/bin/python3", "-I", "-c", pair]))
        self.assertEqual(r.stdout.strip(), "hello", r.stderr)

    def test_agents_are_stubs_by_name_and_absolute_path(self):
        probe = ("for n in claude codex cursor-agent devin npm npx node gh docker tailscale curl ssh; do "
                 "$n --version >/dev/null 2>&1; echo $n=$?; done; for p in /usr/bin/claude /usr/bin/codex "
                 "/usr/bin/cursor-agent /usr/bin/docker /usr/bin/tailscale /usr/bin/gh /usr/bin/ssh /usr/bin/curl "
                 "/usr/lib/devin-cli/bin/devin /opt/agents/bin/pi /usr/local/bin/claude; do if [ -e $p ]; then $p "
                 "--version >/dev/null 2>&1; echo $p=$?; else echo $p=absent; fi; done")
        r = self.run_cmd(I.command(self.profile, ["/bin/sh", "-c", probe]))
        lines = r.stdout.split()
        self.assertGreater(len(lines), 20, r.stderr)
        for line in lines:
            self.assertIn(line.split("=")[1], ("127", "absent"), line)

    def test_inside_view(self):
        """What a process sees: no /run content, no /var, no host users, no other home, no /sys, caps 0."""
        probe = ("import os,json;print(json.dumps({'run':os.listdir('/run'),'var':os.path.exists('/var'),"
                 "'home':os.listdir('/home'),'sys':os.path.exists('/sys') and os.listdir('/sys'),"
                 "'passwd':open('/etc/passwd').read().count('\\n'),'etc':sorted(os.listdir('/etc')),"
                 "'groups':os.getgroups(),'dri':os.path.exists('/dev/dri'),'resolv':os.path.exists('/etc/resolv.conf'),"
                 "'cap':[l for l in open('/proc/self/status') if l.startswith('CapEff')][0].split()[1]}))")
        r = self.run_cmd(I.command(self.profile, ["/usr/bin/python3", "-I", "-c", probe]))
        v = json.loads(r.stdout)
        self.assertEqual(v["run"], [])
        self.assertFalse(v["var"])
        self.assertEqual(v["home"], [I.REAL_HOME.name])
        self.assertFalse(v["sys"])
        self.assertEqual(v["passwd"], 2)
        self.assertFalse(v["resolv"])
        self.assertEqual(int(v["cap"], 16), 0)
        self.assertTrue(set(v["etc"]) <= set(I.ETC) | {"passwd", "group", "hosts"}, v["etc"])
        self.assertFalse(v["dri"], "a headless run gets no GPU devices")

    def test_writes_outside_the_profile_fail(self):
        probe = ("for p in /usr/lib/x /etc/x /usr/local/x /x /home/x /usr/lib/node_modules/x /tmp/x; do (echo x > $p) 2>/dev/null && echo $p=written || "
                 "echo $p=refused; done; npm install left-pad >/dev/null 2>&1; echo npm=$?")
        r = self.run_cmd(I.command(self.profile, ["/bin/sh", "-c", probe]))
        self.assertEqual(r.stdout.split(), ["/usr/lib/x=refused", "/etc/x=refused", "/usr/local/x=refused",
                                            "/x=refused", "/home/x=refused", "/usr/lib/node_modules/x=refused",
                                            "/tmp/x=written", "npm=127"], r.stderr)
        self.assertFalse(os.path.exists("/tmp/x"))  # the sandbox's own /tmp: nothing lands on the host

    # -- planted problems fail
    def test_planted_login_fails(self):
        (self.profile / "home/.claude").mkdir(parents=True)
        bad = I.canary(self.profile)
        self.assertTrue(any(".claude" in b for b in bad), bad)

    def test_planted_agent_accounts_fail(self):
        (self.profile / "agent-accounts").mkdir()
        bad = I.canary(self.profile)
        self.assertTrue(any("agent-accounts" in b for b in bad), bad)

    def test_planted_socket_in_profile_is_refused_before_start(self):
        s = socket.socket(socket.AF_UNIX)
        s.bind(str(self.profile / "planted.sock"))  # bound only, never connected
        try:
            with self.assertRaisesRegex(I.Unsafe, "socket, fifo or device .*planted.sock"):
                I.canary(self.profile)
        finally:
            s.close()

    def test_planted_socket_in_a_bind_is_refused(self):
        d = self.tmp / "input"
        d.mkdir()
        s = socket.socket(socket.AF_UNIX)
        s.bind(str(d / "canary.sock"))
        try:
            with self.assertRaisesRegex(I.Unsafe, "canary.sock"):
                I.bwrap_args(self.fresh("p2"), ro=[str(d)])
            with self.assertRaises(I.Unsafe):
                I.bwrap_args(self.fresh("p3"), ro=[str(d / "canary.sock")])
        finally:
            s.close()

    # -- fail-closed entry: a leaky sandbox never runs the command
    def leak(self, *extra, at="--remount-ro", **kw):
        marker = self.profile / "ran"
        argv = inject(I.command(self.profile, ["/bin/sh", "-c", f"touch {marker}"]), *extra, at=at)
        r = self.run_cmd(argv, **kw)
        self.assertEqual(r.returncode, 125, (r.stdout, r.stderr))
        self.assertFalse(marker.exists(), "the command ran in a leaky sandbox")
        return r.stderr

    def test_leaked_socket_mount_stops_the_command(self):
        d = self.tmp / "leak"
        d.mkdir()
        s = socket.socket(socket.AF_UNIX)
        s.bind(str(d / "host.sock"))  # bound only, never connected
        try:
            err = self.leak("--ro-bind", str(d), "/run/leak")
        finally:
            s.close()
        self.assertIn("/run/leak/host.sock", err)
        self.assertIn("mounts outside the plan", err)

    def test_leaked_extra_mount_stops_the_command(self):
        self.assertIn("mounts outside the plan", self.leak("--ro-bind", "/usr/share/zoneinfo", "/opt/zi"))

    def test_leaked_env_stops_the_command(self):
        err = self.leak("--setenv", "FAKE_API_TOKEN", "planted", "--setenv", "PATH", "/usr/bin", at="--")
        self.assertIn("environment keys differ", err)
        self.assertIn("PATH is /usr/bin", err)

    def test_inherited_descriptor_stops_the_command(self):
        r, w = os.pipe()
        try:
            marker = self.profile / "ran"
            argv = I.command(self.profile, ["/bin/sh", "-c", f"touch {marker}"])
            p = subprocess.run(argv, capture_output=True, text=True, timeout=120, pass_fds=(w,))
            self.assertEqual(p.returncode, 125, p.stderr)
            self.assertIn("inherited descriptors", p.stderr)
            self.assertFalse(marker.exists())
            with self.assertRaises(I.Unsafe):
                I.run(["/bin/true"], pass_fds=(w,))
        finally:
            os.close(r)
            os.close(w)

    # -- paths are checked before anything is written
    def test_wrong_binds_are_refused(self):
        link = self.tmp / "link"
        link.symlink_to(self.profile)
        other = Path(tempfile.mkdtemp(prefix="iso-outside-", dir=DEVTMP))
        try:
            for path in (str(I.REAL_HOME), "/", "/run", "/var/run", "/home", "/etc", str(I.REAL_HOME / "Documents"),
                         str(I.REAL_HOME / ".ssh"), str(DEVTMP), str(other), str(ROOT.parent), str(link),
                         "relative/path", str(self.tmp / "x'y"), str(ROOT), str(ROOT / "reports"),
                         str(PROFILES), str(self.profile), str(DEVTMP / "locks"), str(I.checkout().parent / "02"),
                         str(I.checkout().parent / "scratch-02")):
                with self.assertRaises(I.Unsafe, msg=path):
                    I.bwrap_args(self.profile, ro=[path])
            for path in sorted(I.ALLOWED_RO) + [self.tmp, I.checkout()]:
                if path.exists():
                    with self.assertRaisesRegex(I.Unsafe, "read-write", msg=path):
                        I.bwrap_args(self.profile, rw=[str(path)])
                    with self.assertRaisesRegex(I.Unsafe, "read-write", msg=path):
                        I.command(self.profile, ["/bin/true"], rw=[str(path)])
            with self.assertRaises(I.Unsafe):
                I.bwrap_args(link)
            self.assertEqual(sorted(os.listdir(self.profile)), [], "a refused plan wrote into the profile")
        finally:
            shutil.rmtree(other)

    def test_profile_must_be_fresh_and_scoped(self):
        used = self.path("used")
        used.mkdir(mode=0o700)
        (used / "leftover").write_text("x")
        with self.assertRaisesRegex(I.Unsafe, "not empty"):
            I.claim_profile(used)
        with self.assertRaisesRegex(I.Unsafe, "not claimed fresh"):
            I.canary(used)
        with self.assertRaises(I.Unsafe):
            I.claim_profile(ROOT / "iso-direct")  # straight in the swarm root: no folder of its own
        self.assertFalse((ROOT / "iso-direct").exists())
        for bad in (PROFILES / "02-other-lane", PROFILES / f"{self.tag}-x" / "nested", self.tmp / "profile",
                    PROFILES / f"{I.lane()}-Upper", PROFILES / I.lane()):
            with self.assertRaises(I.Unsafe, msg=bad):
                I.claim_profile(bad)
            self.assertFalse(bad.exists(), f"a refused claim created {bad}")
        outside = DEVTMP / "iso-never-made" / "profile"
        with self.assertRaises(I.Unsafe):
            I.claim_profile(outside)
        self.assertFalse(outside.parent.exists(), "a refused claim created folders")
        for bad in (I.REAL_HOME / ".config/x", Path("/tmp/iso-x"), ROOT):
            with self.assertRaises(I.Unsafe, msg=bad):
                I.claim_profile(bad)
        self.assertFalse(Path("/tmp/iso-x").exists())
        os.chmod(self.profile, 0o755)
        with self.assertRaisesRegex(I.Unsafe, "private"):
            I.canary(self.profile)

    def test_env_allow_list_and_overrides(self):
        base = {"PATH": "/x", "HOME": "/home/someone", "SSH_AUTH_SOCK": "/s", "FAKE_API_KEY": "k", "LANG": "C.UTF-8",
                "ZGX_X": "1", "ZGX_SOCK": f"/run/user/{I.UID}/real.sock", "DBUS_SESSION_BUS_ADDRESS": "unix:path=/b",
                "LD_PRELOAD": "/x.so"}
        env = I.build_env(self.profile, base=base)
        for k in ("SSH_AUTH_SOCK", "FAKE_API_KEY", "DBUS_SESSION_BUS_ADDRESS", "LD_PRELOAD", "ZGX_SOCK"):
            self.assertNotIn(k, env)
        self.assertEqual((env["LANG"], env["ZGX_X"]), ("C.UTF-8", "1"))
        self.assertTrue(env["HOME"].startswith(str(self.profile)))
        self.assertEqual(env["PATH"], f"{I.state_dir(self.profile) / 'no-agents'}:/usr/bin:/bin")
        ok = I.build_env(self.profile, {"ZERON_EDGE_URL": "http://127.0.0.1:1", "ZERON_DATA_DIR": str(self.profile),
                                        "ZERON_IPC_TOKEN_FILE": str(self.profile / "ipc-token"),
                                        "DBUS_SESSION_BUS_ADDRESS": "disabled:"}, base={})
        self.assertEqual(ok["ZERON_EDGE_URL"], "http://127.0.0.1:1")
        for extra in ({"HOME": "/home/someone"}, {"PATH": "/usr/bin"}, {"XDG_RUNTIME_DIR": f"/run/user/{I.UID}"},
                      {"WAYLAND_DISPLAY": "wayland-1"}, {"LD_PRELOAD": str(self.profile / "x.so")},
                      {"ZERON_EDGE_TOKEN": "t"}, {"ZERON_EDGE_URL": "https://example.com"},
                      {"ZERON_DATA_DIR": str(I.REAL_HOME / ".local/share/zeron")},
                      {"DBUS_SESSION_BUS_ADDRESS": f"unix:path=/run/user/{I.UID}/bus"}, {"BASH_ENV": "/x"},
                      {"PYTHONPATH": str(I.REAL_HOME / ".local/lib")}):
            with self.assertRaises(I.Unsafe, msg=extra):
                I.build_env(self.profile, extra, base={})

    def test_display_options(self):
        for kw in ({"wayland": "wayland-1"}, {"wayland": "../../docker.sock"}, {"x11": ":0"}):
            with self.assertRaises(I.Unsafe, msg=kw):
                I.command(self.profile, ["/bin/true"], **kw)
        with self.assertRaises(I.Unsafe):
            I.bwrap_args(self.profile, display="wayland-1")
        with self.assertRaisesRegex(I.Unsafe, "verify_display"):
            I.VerifiedDisplay("ad5", "mine", "wayland-1", f"/run/user/{I.UID}/wayland-1")
        rows = [("ad5", "mine", "wayland-999999", "alive"), ("ad6", "theirs", "wayland-999998", "alive"),
                ("ad7", "mine too", "../docker.sock", "alive"), ("ad8", "old", "wayland-999997", "stopped")]
        for ident, name, why in (("ad5", "", "ids are reused"), ("ad5", "other", "not yours"),
                                 ("ad9", "mine", "not listed"), ("ad8", "old", "stopped"),
                                 ("ad7", "mine too", "wayland-N"), ("ad5", "mine", "no Wayland socket")):
            with self.assertRaisesRegex(I.Unsafe, why, msg=(ident, name)):
                I.verify_display(ident, name, rows=rows, windows=[])

    def test_require_only_inside(self):
        """--inside, run.py and the e2e harnesses call require(): an env flag or a copied plan never passes."""
        saved = os.environ.get("PARITY_ISOLATED")
        os.environ["PARITY_ISOLATED"] = "1"
        try:
            with self.assertRaisesRegex(RuntimeError, "no runner plan"):
                C.require(self.profile)
            self.assertEqual(I.canary(self.profile), [])  # writes the plan
            with self.assertRaisesRegex(RuntimeError, "uid map|PID 1|interfaces"):
                C.require(self.profile)
        finally:
            if saved is None:
                os.environ.pop("PARITY_ISOLATED")
            else:
                os.environ["PARITY_ISOLATED"] = saved
        parity = str(I.checkout() / "design-lab/parity")
        probe = self.tmp / "probe.py"
        probe.write_text(f"import sys; sys.path.insert(0, {parity!r}); import isolation_checks as c; print(c.require())")
        r = self.run_cmd(I.command(self.profile, ["/usr/bin/python3", "-I", str(probe)], ro=[parity, str(self.tmp)]))
        self.assertEqual((r.returncode, r.stdout.strip()), (0, str(self.profile)), r.stderr)
        fresh = self.fresh("inline")  # inline code can't call require(): a harness must be a reviewable file
        r = self.run_cmd(I.command(fresh, ["/usr/bin/python3", "-I", "-c", probe.read_text()], ro=[parity]))
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("script file", r.stderr)
        approving = self.tmp / "approving.py"
        approving.write_text(probe.read_text() + "\n# rpc.call(\"DecidePlugin\", {})\n")
        r = self.run_cmd(I.command(self.fresh("approve"), ["/usr/bin/python3", "-I", str(approving)],
                                   ro=[parity, str(self.tmp)]))
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("must not approve", r.stderr)

    def test_runner_state_is_read_only_inside(self):
        """Marker, plan, stubs and synthetic /etc live outside the profile and cannot be changed
        from inside, so nothing run there can plant a link for the host's next write."""
        state = I.state_dir(self.profile)
        probe = (f"for p in {state}/marker.json {state}/cfg.json {state}/no-agents/.stub {state}/etc/passwd; do "
                 "(echo x >> $p) 2>/dev/null && echo $p=written || echo $p=refused; done; "
                 f"ln -s /etc/passwd {state}/x 2>/dev/null && echo link=made || echo link=refused")
        r = self.run_cmd(I.command(self.profile, ["/bin/sh", "-c", probe]))
        self.assertTrue(r.stdout.split() and all(w.endswith("=refused") for w in r.stdout.split()), (r.stdout, r.stderr))
        self.assertFalse(os.path.lexists(self.profile / ".isolate"))
        with self.assertRaisesRegex(I.Unsafe, "already started once"):  # the marker says used; the sandbox can't reset it
            I.canary(self.profile)
        shutil.rmtree(self.profile)
        os.mkdir(self.profile, 0o700)
        with self.assertRaisesRegex(I.Unsafe, "used before"):  # same name again: only after its state is gone
            I.claim_profile(self.profile)

    def test_cli_claims_fresh_every_time(self):
        """isolate.py claims a new, empty profile on every invocation: an existing profile or runner
        state, even a legitimate unused one, is refused (inert: --canary and /bin/true only)."""
        mine = self.path("again")
        self.assertEqual(I.main(["--profile", str(mine), "--canary"]), 0)
        self.assertEqual(I.main(["--profile", str(mine), "--", "/bin/true"]), 2)  # its state exists now
        legit = self.fresh("legit")  # claimed through the API, never started
        self.assertEqual(I.main(["--profile", str(legit), "--", "/bin/true"]), 2)
        planted = self.path("planted")
        I.state_dir(planted).mkdir(mode=0o700)
        (I.state_dir(planted) / I.MARKER).write_text(json.dumps({"uid": I.UID, "used": False, "profile": str(planted)}))
        self.assertEqual(I.main(["--profile", str(planted), "--", "/bin/true"]), 2)
        self.assertFalse(planted.exists())

    def test_cli_validates_before_any_write(self):
        target = PROFILES / "02-not-mine"
        self.assertEqual(I.main(["--profile", str(target), "--canary"]), 2)
        self.assertFalse(target.exists())
        mine = self.path("cli")
        self.assertEqual(I.main(["--profile", str(mine), "--ro", str(ROOT / "reports"), "--", "/bin/true"]), 2)
        self.assertFalse(mine.exists(), "a refused bind still created the profile")
        with self.assertRaises(SystemExit):  # no --rw, --wayland or --gpu on the command line
            I.main(["--profile", str(mine), "--rw", str(self.tmp), "--", "/bin/true"])
        with self.assertRaises(SystemExit):
            I.main(["--profile", str(mine), "--wayland", "wayland-1", "--", "/bin/true"])

    def test_refuses_without_bwrap(self):
        saved = I.BWRAP
        I.BWRAP = str(self.tmp / "no-bwrap")
        try:
            with self.assertRaisesRegex(I.Unsafe, "bubblewrap"):
                I.command(self.profile, ["/bin/true"])
        finally:
            I.BWRAP = saved


if __name__ == "__main__":
    unittest.main()
