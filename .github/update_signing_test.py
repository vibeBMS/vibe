#!/usr/bin/env python3
"""Tests of how .github/workflows/ci.yml writes, signs, checks and publishes latest.json, the site and the
other files of the nightly (the steps "write latest.json" of update-manifest, "sign latest.json" of
sign-update, "check the signature" of verify-update, "the web build's SHA-256" of web, "check the web
build" of pages and the nightly job, "files", "check the files", "builds.json" and "release" of the
nightly job, and "check the APK", "F-Droid tools" and "publish the F-Droid repository" of the fdroid job), run
as the workflow runs them,
with the runner's ssh-keygen, a key made for the test and stand-ins for gh, git and the repository's scripts:
python3 .github/update_signing_test.py (CI's test job runs it)."""
import hashlib
import json
import os
import pathlib
import re
import shutil
import subprocess
import tempfile
import textwrap
import unittest

WORKFLOW = pathlib.Path(__file__).resolve().parent / "workflows" / "ci.yml"
LINES = WORKFLOW.read_text().splitlines()


def indent(line):
    return len(line) - len(line.lstrip())


def step_at(name, start=0):
    """The line where the step `name` starts (the first at or after line `start`), and the line after its last."""
    at = next(i for i in range(start, len(LINES)) if LINES[i].strip() == f"- name: {name}")
    end = next(i for i in range(at + 1, len(LINES)) if LINES[i].strip() and (
        indent(LINES[i]) < indent(LINES[at]) or (indent(LINES[i]) == indent(LINES[at]) and LINES[i].lstrip()[0] in "-#")))
    return at, end


def step(name):
    """The `run: |` (or `run: &<anchor> |`) script of the step `name`."""
    at, end = step_at(name)
    run = next(i for i in range(at + 1, end) if re.fullmatch(r"run: (&[\w-]+ )?\|", LINES[i].strip()))
    body = []
    for line in LINES[run + 1:end]:
        if line.strip() and indent(line) <= indent(LINES[run]):
            break
        body.append(line)
    return textwrap.dedent("\n".join(body)).rstrip("\n") + "\n"


def job_at(job):
    return LINES.index(f"  {job}:")


def key_of(name, key, job=None):
    """The value of `key:` in the step `name` (of the job `job`), as written (with its anchor or as an alias)."""
    at, end = step_at(name, job_at(job) if job else 0)
    return next(l.strip()[len(key) + 1:].strip() for l in LINES[at:end] if l.strip().startswith(f"{key}:"))


def job_lines(job):
    """The lines of the job `job`."""
    at = job_at(job)
    end = next((i for i in range(at + 1, len(LINES)) if LINES[i].strip() and indent(LINES[i]) <= 2
                and not LINES[i].lstrip().startswith("#")), len(LINES))
    return LINES[at:end]


def unpinned(line):
    """`line` without the commit (and its version) an action it uses is pinned to: `- uses: actions/cache`."""
    return re.sub(r"(uses: [^@\s]+)@[0-9a-f]{40}( # .*)?$", r"\1", line)


def expand(lines):
    """`lines` with the block each alias (`key: *name`) stands for after it."""
    out = []
    for line in lines:
        out.append(line)
        m = re.fullmatch(r"\s*(?:- )?[\w-]+: \*([\w-]+)", line)
        if m:
            at = next(i for i, l in enumerate(LINES) if re.search(rf": &{m.group(1)}( |$)", l))
            out += [l for l in LINES[at + 1:next(i for i in range(at + 1, len(LINES))
                                                 if LINES[i].strip() and indent(LINES[i]) <= indent(LINES[at]))]]
    return out


MANIFEST = step("write latest.json")
SIGN = step("sign latest.json")
CHECK = step("check the signature")
WEB = step("the web build's SHA-256")
CHECK_WEB = step("check the web build")
FILES_STEP = step("files")
FILES = step("check the files")
BUILDS = step("builds.json")
RELEASE = step("release")
CHECK_APK = step("check the APK")
FDROID_TOOLS = step("F-Droid tools")
FDROID_PUBLISH = step("publish the F-Droid repository")

# the executables update-manifest takes: (artifact, file in it, name in the release, the job that
# builds it, the output it gives its SHA-256 as)
EXECUTABLES = [(t, "vibebms", f"vibebms-{t}", f"build-{t}", "sha256")
               for t in ("linux-x64", "linux-arm64", "linux-x64-portable", "linux-arm64-portable")]
EXECUTABLES += [(t, "vibebms", f"vibebms-{t}", "macos", f"sha256-{t}") for t in ("macos-arm64", "macos-x64")]
EXECUTABLES += [(t, "vibebms.exe", f"vibebms-{t}.exe", f"build-{t}", "sha256") for t in ("windows-x64", "windows-arm64")]
EXECUTABLES += [("macos-universal", "vibebms-macos-universal.app.zip", "vibebms-macos-universal.app.zip", "macos",
                 "sha256-macos-universal")]
# the other files the nightly publishes as a job uploaded them: (artifact, file, job, its output)
PACKAGES = [
    ("linux-x64-flatpak", "vibeBMS-linux-x64.flatpak", "build-linux-x64", "sha256-flatpak"),
    ("linux-arm64-flatpak", "vibeBMS-linux-arm64.flatpak", "build-linux-arm64", "sha256-flatpak"),
    ("macos-dmg", "vibeBMS-macos-universal.dmg", "macos-dmg", "sha256"),
    ("ios-unsigned", "vibeBMS-unsigned.ipa", "ios", "sha256"),
    ("android", "vibeBMS.apk", "android-sign", "sha256"),
]
# the jobs of one build, an architecture each (each a matrix of one, its steps an alias of the first's), and the
# job name their cache keys keep
SPLIT = {"build-linux": ["build-linux-x64", "build-linux-arm64"],
          "build-windows": ["build-windows-x64", "build-windows-arm64"],
          "build-linux-portable": ["build-linux-x64-portable", "build-linux-arm64-portable"]}

# gh as the steps call it: `release download nightly -p <name> -D <dir>` copies <name> from
# $GH_RELEASE (failing when it is not there); every call is logged to $GH_LOG
GH = """#!/bin/bash
printf '%s\\n' "$*" >> "$GH_LOG"
if [ "$1 $2" = "release download" ]; then
  [ -f "$GH_RELEASE/$5" ] && cp "$GH_RELEASE/$5" "$7/"
fi
"""
# git as the nightly calls it (`git -C src log -1 --format=%ct`: the commit's time)
GIT = """#!/bin/sh
echo 1700000000
"""


def run(script, cwd, **env):
    """`script` as a step runs it (bash -e -o pipefail), in `cwd`; its outputs in `.outputs`."""
    cwd = pathlib.Path(cwd)
    tmp = cwd / "runner-temp"
    tmp.mkdir(exist_ok=True)
    output = cwd / "github-output"
    output.write_text("")
    bin_dir = cwd.parent / "bin"
    env = {"PATH": f"{bin_dir}:{os.environ['PATH']}", "RUNNER_TEMP": str(tmp), "GITHUB_OUTPUT": str(output),
           "GH_LOG": str(cwd.parent / "gh.log"), **env}
    r = subprocess.run(["bash", "--noprofile", "--norc", "-eo", "pipefail", "-c", script],
                       cwd=cwd, env=env, capture_output=True, text=True)
    r.outputs = dict(l.split("=", 1) for l in output.read_text().splitlines() if "=" in l)
    return r


def sha256(path):
    return hashlib.sha256(pathlib.Path(path).read_bytes()).hexdigest()


def keypair(where, name):
    subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "vibebms-update", "-f", str(where / name)],
                   check=True, stdin=subprocess.DEVNULL)
    return (where / name).read_text(), (where / f"{name}.pub").read_text()


def entry(content=b"x"):
    return {"version": "0.1.0", "sha256": hashlib.sha256(content).hexdigest(), "size": len(content)}


class Base(unittest.TestCase):
    def setUp(self):
        self.dir = pathlib.Path(tempfile.mkdtemp())
        self.keys = self.dir / "keys"
        self.keys.mkdir()
        self.private, self.public = keypair(self.keys, "key")
        self.other_private, _ = keypair(self.keys, "other")
        (self.dir / "bin").mkdir()
        for name, script in (("gh", GH), ("git", GIT)):
            (self.dir / "bin" / name).write_text(script)
            (self.dir / "bin" / name).chmod(0o755)
        # the jobs' folders: sign-update's download, verify-update's checkout and download
        self.sign = self.dir / "sign"
        (self.sign / "manifest").mkdir(parents=True)
        (self.sign / "manifest" / "latest.json").write_text('{"channels": {}}\n')
        self.check = self.dir / "check"
        (self.check / "tools").mkdir(parents=True)

    def tearDown(self):
        shutil.rmtree(self.dir)

    def signed(self, private, signed="true", manifest_sha=None):
        if manifest_sha is None:
            manifest_sha = sha256(self.sign / "manifest" / "latest.json")
        return run(SIGN, self.sign, SIGNED=signed, UPDATE_SIGNING_KEY=private, MANIFEST_SHA256=manifest_sha)

    def verify(self, public=None, manifest_sha=None, sig_sha=None):
        """verify-update on what sign-update made, with `public` committed."""
        if public is not None:
            (self.check / "tools" / "update_key.pub").write_text(public)
            shutil.copytree(self.sign / "manifest", self.check / "manifest", dirs_exist_ok=True)
        m = self.check / "manifest"
        if manifest_sha is None:
            manifest_sha = sha256(m / "latest.json") if (m / "latest.json").exists() else ""
        if sig_sha is None:
            sig_sha = sha256(m / "latest.json.sig") if (m / "latest.json.sig").exists() else ""
        return run(CHECK, self.check, MANIFEST_SHA256=manifest_sha, SIGNATURE_SHA256=sig_sha)

    def sign_file(self, private, path):
        """`path`.sig, as sign-update makes it."""
        key = self.keys / "signing"
        key.write_text(private)
        key.chmod(0o600)
        subprocess.run(["ssh-keygen", "-q", "-Y", "sign", "-n", "vibebms-update", "-f", str(key), str(path)],
                       check=True, stdin=subprocess.DEVNULL)


class Signing(Base):
    def assert_no_key_left(self):
        self.assertEqual(list((self.sign / "runner-temp").iterdir()), [])

    def test_no_public_key(self):
        # (today): nothing signed, nothing checked, the release goes out
        r = self.signed("", signed="false")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertFalse((self.sign / "manifest" / "latest.json.sig").exists())
        r = self.verify()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("no tools/update_key.pub", r.stdout)

    def test_signed(self):
        r = self.signed(self.private)
        self.assertEqual(r.returncode, 0, r.stderr)
        sig = (self.sign / "manifest" / "latest.json.sig").read_text()
        self.assertTrue(sig.startswith("-----BEGIN SSH SIGNATURE-----\n"), sig)
        self.assertEqual(r.outputs["sha256"], sha256(self.sign / "manifest" / "latest.json.sig"))
        self.assert_no_key_left()
        r = self.verify(self.public)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn('Good "vibebms-update" signature', r.stdout + r.stderr)
        # a secret pasted without its last line end, or with Windows ones
        for private in (self.private.rstrip("\n"), self.private.replace("\n", "\r\n")):
            r = self.signed(private)
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertEqual(self.verify(self.public).returncode, 0)

    def test_no_secret(self):
        r = self.signed("")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("::error::", r.stdout)
        self.assertIn("UPDATE_SIGNING_KEY", r.stdout)
        self.assertFalse((self.sign / "manifest" / "latest.json.sig").exists())
        # (and were it published without one, verify-update stops it)
        r = self.verify(self.public)
        self.assertNotEqual(r.returncode, 0)

    def test_wrong_key_or_file(self):
        # the secret is not the committed key's pair: nothing is published
        self.assertEqual(self.signed(self.other_private).returncode, 0)
        r = self.verify(self.public)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("::error::", r.stdout)
        # latest.json changed after signing
        self.assertEqual(self.signed(self.private).returncode, 0)
        (self.sign / "manifest" / "latest.json").write_text('{"channels": {"nightly": {}}}\n')
        self.assertNotEqual(self.verify(self.public).returncode, 0)

    def test_not_the_manifest_update_manifest_made(self):
        # another job's latest.json in the artifact: the key is never written, nothing is signed
        made = sha256(self.sign / "manifest" / "latest.json")
        (self.sign / "manifest" / "latest.json").write_text('{"channels": {"stable": {}}}\n')
        for sha in (made, ""):
            r = self.signed(self.private, manifest_sha=sha)
            self.assertNotEqual(r.returncode, 0)
            self.assertIn("::error::the artifact update-manifest", r.stdout)
            self.assertFalse((self.sign / "manifest" / "latest.json.sig").exists())
            self.assert_no_key_left()
        # nor with no file at all
        (self.sign / "manifest" / "latest.json").unlink()
        self.assertNotEqual(self.signed(self.private, manifest_sha=made).returncode, 0)

    def test_verify_checks_the_files_it_was_given(self):
        self.assertEqual(self.signed(self.private).returncode, 0)
        good = self.verify(self.public)
        self.assertEqual(good.returncode, 0, good.stdout + good.stderr)
        # a latest.json or signature that is not the one its job made fails, even when it verifies
        m = self.check / "manifest"
        for kind in ("manifest", "sig"):
            r = self.verify(manifest_sha="0" * 64 if kind == "manifest" else None, sig_sha="0" * 64 if kind == "sig" else None)
            self.assertNotEqual(r.returncode, 0, kind)
            self.assertIn("::error::", r.stdout)
        (m / "latest.json.sig").unlink()
        self.assertNotEqual(self.verify(sig_sha="").returncode, 0)

    def test_namespace(self):
        # the signature is the update list's alone: the same key's signature
        # for another namespace does not pass
        self.assertEqual(self.signed(self.private).returncode, 0)
        key = self.sign / "runner-temp" / "k"
        key.write_text(self.private)
        key.chmod(0o600)
        sig = self.sign / "manifest" / "latest.json.sig"
        sig.unlink()
        subprocess.run(["ssh-keygen", "-q", "-Y", "sign", "-n", "file", "-f", str(key),
                        str(self.sign / "manifest" / "latest.json")], check=True, stdin=subprocess.DEVNULL)
        self.assertNotEqual(self.verify(self.public).returncode, 0)
        # the namespace signed is the one the game checks (update/sig.rs)
        sig_rs = (WORKFLOW.parents[2] / "crates/vibebms/src/update/sig.rs").read_text()
        self.assertIn('pub const NAMESPACE: &str = "vibebms-update";', sig_rs)
        self.assertTrue(re.search(r"-Y sign -n vibebms-update ", SIGN), SIGN)


class ManifestJob(Base):
    """update-manifest's folder, with every build's artifact, and the builds' SHA-256 outputs."""

    STABLE = {"version": "0.1.0", "files": {"vibebms-linux-x64": entry(b"stable")}}

    def setUp(self):
        super().setUp()
        self.job = self.dir / "manifest"
        (self.job / "tools").mkdir(parents=True)
        (self.job / "Cargo.toml").write_text('[package]\nname = "vibebms"\nversion = "0.1.0-dev"\n')
        # what each build job uploaded, and the SHA-256 it gave of it
        self.outputs = {}
        for artifact, name, _, job, out in EXECUTABLES:
            d = self.job / "art" / f"vibeBMS-{artifact}"
            d.mkdir(parents=True, exist_ok=True)
            (d / name).write_bytes(f"the {artifact} build".encode())
            self.outputs.setdefault(job, {})[out] = sha256(d / name)
        self.release = self.dir / "release"
        self.release.mkdir()

    def needs(self, outputs=None):
        """The `needs` context as toJSON gives it."""
        return json.dumps({job: {"result": "success", "outputs": o} for job, o in (outputs or self.outputs).items()})

    def previous(self, doc, sign_with=None):
        """The release's latest.json (and its signature, signed with `sign_with`)."""
        (self.release / "latest.json").write_text(json.dumps(doc))
        (self.release / "latest.json.sig").unlink(missing_ok=True)
        if sign_with:
            self.sign_file(sign_with, self.release / "latest.json")

    def run_manifest(self, key=True, outputs=None):
        # (each run a job of its own)
        for d in ("out", "prev"):
            shutil.rmtree(self.job / d, ignore_errors=True)
        pub = self.job / "tools" / "update_key.pub"
        if key:
            pub.write_text(self.public)
        elif pub.exists():
            pub.unlink()
        return run(MANIFEST, self.job, GH_TOKEN="x", GH_REPO="o/r", GITHUB_RUN_NUMBER="42",
                   GITHUB_SHA="abcdef0123456789abcdef0123456789abcdef01", GH_RELEASE=str(self.release),
                   NEEDS=self.needs(outputs))

    def manifest(self, key=True):
        r = self.run_manifest(key)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        out = self.job / "out" / "latest.json"
        self.assertEqual(r.outputs["sha256"], sha256(out))
        self.assertEqual(r.outputs["signed"], "true" if key else "false")
        return json.loads(out.read_text())["channels"]

    def assert_nightly_is_this_run(self, channels):
        self.assertEqual(channels["nightly"]["version"], "0.1.0-nightly.42+abcdef0")
        files = channels["nightly"]["files"]
        self.assertEqual(sorted(files), sorted(n for _, _, n, _, _ in EXECUTABLES))
        for artifact, _, name, _, _ in EXECUTABLES:
            content = f"the {artifact} build".encode()
            self.assertEqual(files[name], {"version": "0.1.0-nightly.42+abcdef0",
                                           "sha256": hashlib.sha256(content).hexdigest(), "size": len(content)})


class Manifest(ManifestJob):
    """update-manifest's latest.json: this run's nightly, of the files the build jobs made, and the
    other channels of the release's previous latest.json only when that verifies with the committed key."""

    def test_no_previous(self):
        for key in (False, True):
            channels = self.manifest(key)
            self.assertEqual(list(channels), ["nightly"])
            self.assert_nightly_is_this_run(channels)

    def test_a_signed_previous_keeps_its_other_channels(self):
        self.previous({"channels": {"stable": self.STABLE, "nightly": {"version": "0", "files": {}}}}, self.private)
        channels = self.manifest()
        self.assertEqual(channels["stable"], self.STABLE)
        self.assert_nightly_is_this_run(channels)

    def test_an_unsigned_previous_keeps_nothing(self):
        planted = {"channels": {"stable": self.STABLE}}
        # no signature, a signature by another key, a signature of another file, or no key committed
        for sign_with, key in ((None, True), (self.other_private, True), (self.private, False)):
            self.previous(planted, sign_with)
            channels = self.manifest(key)
            self.assertEqual(list(channels), ["nightly"], (sign_with is not None, key))
        self.previous({"channels": {}}, self.private)
        (self.release / "latest.json").write_text(json.dumps(planted))
        self.assertEqual(list(self.manifest()), ["nightly"])

    def test_a_channel_of_another_shape_is_dropped(self):
        good = self.STABLE
        bad = {
            "number": 1, "list": [], "no-version": {"files": {}}, "version-number": {"version": 1, "files": {}},
            "files-list": {"version": "1", "files": []},
            "short-sha": {"version": "1", "files": {"f": {**entry(), "sha256": "ab"}}},
            "sha-not-hex": {"version": "1", "files": {"f": {**entry(), "sha256": "g" * 64}}},
            "sha-number": {"version": "1", "files": {"f": {**entry(), "sha256": 1}}},
            "size-zero": {"version": "1", "files": {"f": {**entry(), "size": 0}}},
            "size-fraction": {"version": "1", "files": {"f": {**entry(), "size": 1.5}}},
            "size-string": {"version": "1", "files": {"f": {**entry(), "size": "1"}}},
            "size-huge": {"version": "1", "files": {"f": {**entry(), "size": 1e30}}},
            "file-version-missing": {"version": "1", "files": {"f": {"sha256": "a" * 64, "size": 1}}},
            "one-bad-file": {"version": "1", "files": {"g": entry(), "f": {**entry(), "size": -1}}},
        }
        self.previous({"channels": {"stable": good, **bad}}, self.private)
        channels = self.manifest()
        self.assertEqual(sorted(channels), ["nightly", "stable"])
        # (and channels that are not an object at all)
        for doc in ({"channels": []}, {"channels": "x"}, [], {}):
            self.previous(doc, self.private)
            self.assertEqual(list(self.manifest()), ["nightly"], doc)

    def test_old_nightly_entries_are_not_carried(self):
        old = {"version": "0.1.0-nightly.41+1111111", "files": {
            "vibebms-linux-x64": entry(b"old"), "vibebms-old-target": entry(b"old")}}
        # nor from the old layout's top-level "files"
        self.previous({"channels": {"nightly": old}, "files": old["files"]}, self.private)
        channels = self.manifest()
        self.assertEqual(list(channels), ["nightly"])
        self.assert_nightly_is_this_run(channels)




    def test_the_version_is_the_runs(self):
        # an artifact with a version.txt (another job's: a lower version would hide this nightly, a higher one show a
        # wrong number) changes nothing in latest.json
        for artifact, _, _, _, _ in EXECUTABLES:
            (self.job / "art" / f"vibeBMS-{artifact}" / "version.txt").write_text("0.1.0-nightly.1+0000000\n")
        channels = self.manifest()
        self.assert_nightly_is_this_run(channels)
        self.assertNotIn("nightly.1+", json.dumps(channels))

    def test_the_version_is_the_one_the_builds_were_given(self):
        # update-manifest makes it as tools/ci_version.sh makes the builds' (the commit's Cargo.toml, run, commit)
        root = WORKFLOW.parents[2]
        work = self.dir / "repo"
        (work / "tools").mkdir(parents=True)
        for f in ("Cargo.toml", "Cargo.lock"):
            shutil.copy(root / f, work / f)
        shutil.copy(root / "tools" / "ci_version.sh", work / "tools")
        shutil.copy(work / "Cargo.toml", self.job / "Cargo.toml")
        given = subprocess.run(["bash", str(work / "tools" / "ci_version.sh"), "42", "abcdef0123456789abcdef0123456789abcdef01"],
                               capture_output=True, text=True, check=True, env={**os.environ, "GITHUB_ENV": ""}).stdout
        version = re.search(r"^export VIBEBMS_VERSION=(\S+)$", given, re.M).group(1)
        r = self.run_manifest()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(r.outputs["version"], version)
        files = json.loads((self.job / "out" / "latest.json").read_text())["channels"]["nightly"]["files"]
        self.assertEqual({f["version"] for f in files.values()}, {version})

    def assert_refused(self, r, artifact, job):
        self.assertNotEqual(r.returncode, 0)
        self.assertIn(f"::error::the artifact vibeBMS-{artifact} is not the build the job {job} made", r.stdout)
        self.assertFalse((self.job / "out" / "latest.json").exists())

    def test_a_build_missing_fails(self):
        (self.job / "art" / "vibeBMS-windows-arm64" / "vibebms.exe").unlink()
        r = self.run_manifest()
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("::error::the artifact vibeBMS-windows-arm64 has no vibebms.exe", r.stdout)

    def test_a_replaced_executable_stops_it(self):
        # another job's file in any leg's artifact: no latest.json names it
        for artifact, name, _, job, _ in EXECUTABLES:
            with self.subTest(artifact):
                f = self.job / "art" / f"vibeBMS-{artifact}" / name
                made = f.read_bytes()
                f.write_bytes(b"another build")
                self.assert_refused(self.run_manifest(), artifact, job)
                f.write_bytes(made)
        self.manifest()

    def test_each_build_is_checked_against_its_own_jobs_output(self):
        for artifact, _, _, job, out in EXECUTABLES:
            with self.subTest(artifact):
                # a job that gave no SHA-256 (its output empty, so not set)
                outputs = json.loads(json.dumps(self.outputs))
                del outputs[job][out]
                self.assert_refused(self.run_manifest(outputs=outputs), artifact, job)
                # another build's SHA-256 under its name
                other = next(e for e in EXECUTABLES if e[0] != artifact)
                outputs[job][out] = self.outputs[other[3]][other[4]]
                self.assert_refused(self.run_manifest(outputs=outputs), artifact, job)
                # the same output set by another job (one that sets no such name itself) does not count
                for elsewhere in ("test", next(j for j in self.outputs if out not in self.outputs[j])):
                    outputs = json.loads(json.dumps(self.outputs))
                    outputs.setdefault(elsewhere, {})[out] = outputs[job].pop(out)
                    self.assert_refused(self.run_manifest(outputs=outputs), artifact, job)


class Outputs(unittest.TestCase):
    """Each SHA-256 the steps read is an output its job declares, and the reader needs that job."""

    def block(self, job, key):
        """The lines of the job's `key:` block (an alias's anchored block), comments left out."""
        lines = job_lines(job)
        line = next(l for l in lines if l.startswith(f"    {key}:"))
        value = line.split(":", 1)[1].strip()
        if value.startswith("*"):
            at = next(i for i, l in enumerate(LINES) if l.startswith(f"    {key}: &{value[1:]}") and l.endswith(value[1:]))
            lines = LINES[at:]
        else:
            lines = lines[lines.index(line):]
        out = []
        for l in lines[1:]:
            if l.strip().startswith("#"):
                continue
            if indent(l) <= 4:
                break
            out.append(l)
        return out

    def outputs(self, job):
        return dict(l.strip().split(": ", 1) for l in self.block(job, "outputs"))

    def needs(self, job):
        line = next(l for l in job_lines(job) if l.startswith("    needs: "))
        return [n.strip() for n in line.split(": ", 1)[1].strip("[]").split(",")]

    def step_ids(self, job):
        return {m.group(1) for l in self.block(job, "steps") if (m := re.fullmatch(r"(?:- )?id: ([\w-]+)", l.strip()))}

    def jobs(self):
        return [l.strip()[:-1] for l in LINES[LINES.index("jobs:") + 1:] if re.fullmatch(r"  [\w-]+:", l)]

    def test_declared(self):
        read = {(job, out) for _, _, _, job, out in EXECUTABLES}
        for job in ("update-manifest", "nightly"):
            for maker, _ in read:
                self.assertIn(maker, self.needs(job), job)
        read |= {(job, out) for _, _, job, out in PACKAGES}
        read |= {("web", "sha256"), ("update-manifest", "sha256"), ("update-manifest", "signed"),
                 ("sign-update", "sha256")}
        for maker, out in read:
            self.assertIn(maker, self.needs("nightly"))
            self.assertIn(out, self.outputs(maker), maker)
            ids = self.step_ids(maker)
            for sid in re.findall(r"steps\.([\w-]+)\.outputs", self.outputs(maker)[out]):
                self.assertIn(sid, ids, (maker, out))
        # the pages job deploys only the web job's build
        self.assertIn("web", self.needs("pages"))

    def test_every_job_read_is_needed(self):
        # every `needs.<job>.outputs.<name>` a job reads (in its own lines and in the anchored blocks it aliases) is
        # of a job it needs, and an output that job declares
        for job in self.jobs():
            text = "\n".join(expand(job_lines(job)))
            for maker, out in re.findall(r"needs\.([\w-]+)\.outputs\.([\w-]+)", text):
                with self.subTest(f"{job}: {maker}.{out}"):
                    self.assertIn(maker, self.needs(job))
                    self.assertIn(out, self.outputs(maker))
        # (and the scripts that read the needs context as JSON: update-manifest's and the nightly's checks)
        for reader, script in (("update-manifest", MANIFEST), ("nightly", FILES)):
            seen = 0
            ts = [""]
            for line in script.splitlines():
                if m := re.fullmatch(r"\s*for t in (.*); do", line):
                    ts = m.group(1).split()
                elif line.strip() == "done":
                    ts = [""]
                m = re.search(r'(?:^\s*take \S+ \S+ \S+ |\$\(job )"?([\w$-]+)"? "?([\w$-]+)"?', line)
                for t in ts if m else []:
                    maker, out = m.group(1).replace("$t", t), m.group(2).replace("$t", t)
                    with self.subTest(f"{reader}: {maker}.{out}"):
                        self.assertIn(maker, self.needs(reader))
                        self.assertIn(out, self.outputs(maker))
                    seen += 1
            self.assertGreaterEqual(seen, 9, reader)

    def test_each_architecture_is_a_job_of_its_own(self):
        # one leg per job, so each output name is set by one job only (a matrix's legs give one set of outputs)
        for build, jobs in SPLIT.items():
            first = jobs[0]
            for job in jobs:
                with self.subTest(job):
                    lines = job_lines(job)
                    legs = [l for l in self.block(job, "strategy") if l.strip().startswith("- ")]
                    self.assertEqual(len(legs), 1, job)
                    self.assertIn(f"name: {job.removeprefix('build-')}", legs[0])
                    self.assertIn("    name: build ${{ matrix.name }}", lines)
                    self.assertEqual(self.needs(job), ["test", "pins"])
                    for key in ("steps", "outputs"):
                        line = next(l for l in lines if l.startswith(f"    {key}:"))
                        self.assertEqual(line, f"    {key}: {'&' if job == first else '*'}{build}-{key}".replace(
                            "build-linux-portable", "build-portable"), job)
                    # the outputs name no leg: the job is the leg
                    for value in self.outputs(job).values():
                        self.assertRegex(value, r"^\$\{\{ steps\.[\w-]+\.outputs\.sha256 \}\}$")
                    # the cache keeps the matrix job's name
                    self.assertIn(f"cache-job: {build}", "\n".join(self.block(job, "steps")))
        # and no job is a matrix of more than one
        for job in self.jobs():
            lines = job_lines(job)
            if "    strategy:" in lines:
                self.assertTrue(any(job in js for js in SPLIT.values()), job)

    def test_the_pages_job_deploys_the_checked_build(self):
        at = job_at("pages")
        steps = self.block("pages", "steps")
        text = "\n".join(steps)
        uses = [unpinned(l).strip().removeprefix("- ").removeprefix("uses: ") for l in steps if "uses: " in l]
        self.assertEqual(uses, ["actions/download-artifact", "actions/upload-pages-artifact",
                                "actions/deploy-pages", "actions/deploy-pages"])
        # the web job's artifact by its name, checked where it was put, and that folder uploaded
        self.assertIn("          name: vibeBMS-web\n          path: art/vibeBMS-web", text)
        self.assertIn("art/vibeBMS-web", CHECK_WEB)
        self.assertIn("          path: art/vibeBMS-web\n          name: github-pages-${{ github.run_attempt }}", text)
        # the check runs right after the download and right before the upload
        names = [unpinned(l).strip() for l in steps if re.fullmatch(r"\s+- (name|uses): .*", l)]
        self.assertEqual(names[:3], ["- uses: actions/download-artifact", "- name: check the web build",
                                     "- uses: actions/upload-pages-artifact"])
        # both tries deploy the artifact this attempt uploaded, and nothing else in the job uploads one
        self.assertEqual(re.findall(r"artifact_name: (.*)", text), ["github-pages-${{ github.run_attempt }}"] * 2)
        self.assertNotIn("upload-artifact", text)
        # the web job makes no Pages artifact of its own any more
        self.assertNotIn("upload-pages-artifact", "\n".join(job_lines("web")))
        # the nightly job's check is the same text
        self.assertEqual(key_of("check the web build", "run", "pages"), "&check-web |")
        self.assertEqual(key_of("check the web build", "run", "nightly"), "*check-web")
        self.assertEqual(key_of("check the web build", "env", "nightly"), "*check-web-env")
        _, end = step_at("check the web build", job_at("nightly"))
        self.assertEqual(LINES[end + [i for i, l in enumerate(LINES[end:]) if l.strip().startswith("- name:")][0]].strip(),
                         "- name: files")
        self.assertLess(at, job_at("nightly"))

    def test_the_check_runs_again_right_before_the_upload(self):
        # the same text (a YAML alias of the first check's), the step just before the release
        self.assertEqual(key_of("check the files", "run"), "&check-files |")
        self.assertEqual(key_of("check the files", "env"), "&check-files-env")
        self.assertEqual(key_of("check the files again", "run"), "*check-files")
        self.assertEqual(key_of("check the files again", "env"), "*check-files-env")
        self.assertEqual(key_of("check the files", "if"), key_of("check the files again", "if"))
        _, end = step_at("check the files again")
        self.assertEqual(LINES[end].strip(), "- name: release")
        # and after the step that writes to out/ since the first
        self.assertLess(step_at("check the files")[0], step_at("builds.json")[0])
        self.assertLess(step_at("builds.json")[0], step_at("check the files again")[0])


class Nightly(ManifestJob):
    """The nightly job's files, its check of what it publishes, and the order it uploads it in."""

    def setUp(self):
        super().setUp()
        self.channels = self.manifest()
        self.manifest_sha = sha256(self.job / "out" / "latest.json")
        shutil.copy(self.job / "out" / "latest.json", self.sign / "manifest" / "latest.json")
        r = self.signed(self.private, manifest_sha=self.manifest_sha)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.sig_sha = r.outputs["sha256"]
        # the web job's folder: its build has hidden files, which upload-artifact leaves out, and a link,
        # which it follows
        web = self.dir / "web-job"
        (web / "web" / "pkg").mkdir(parents=True)
        (web / "web" / ".cache").mkdir()
        (web / "web" / "index.html").write_text("<html></html>\n")
        (web / "web" / "pkg" / "vibebms_web_bg.wasm").write_bytes(b"\0asm")
        (web / "web" / ".gitignore").write_text("*\n")
        (web / "web" / ".cache" / "x").write_text("x\n")
        (web / "web" / "pkg" / "link.html").symlink_to("../index.html")
        r = run(WEB, web)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.outputs["web"] = {"sha256": r.outputs["sha256"]}
        # the nightly's folders: the artifacts as download-artifact puts them, the update-* downloads,
        # the sparse checkout
        self.nightly = self.dir / "nightly"
        shutil.copytree(self.job / "art", self.nightly / "art")
        for artifact, name, job, out in PACKAGES:
            d = self.nightly / "art" / f"vibeBMS-{artifact}"
            d.mkdir()
            (d / name).write_bytes(f"the {name} made".encode())
            self.outputs.setdefault(job, {})[out] = sha256(d / name)
        w = self.nightly / "art" / "vibeBMS-web"
        (w / "pkg").mkdir(parents=True)
        shutil.copy(web / "web" / "index.html", w / "index.html")
        shutil.copy(web / "web" / "pkg" / "vibebms_web_bg.wasm", w / "pkg")
        shutil.copy(web / "web" / "index.html", w / "pkg" / "link.html")
        shutil.copytree(w, self.dir / "nightly-web")
        (self.nightly / "update").mkdir()
        shutil.copy(self.sign / "manifest" / "latest.json", self.nightly / "update")
        shutil.copy(self.sign / "manifest" / "latest.json.sig", self.nightly / "update")
        self.outputs["update-manifest"] = {"sha256": self.manifest_sha, "signed": "true"}
        self.outputs["sign-update"] = {"sha256": self.sig_sha}
        tools = self.nightly / "src" / "tools"
        tools.mkdir(parents=True)
        shutil.copy(WORKFLOW.parents[2] / "tools" / "build_release.sh", tools)
        (tools / "ci_moved_on.sh").write_text("#!/bin/sh\necho no\n")
        (tools / "ci_moved_on.sh").chmod(0o755)
        self.steps = {}

    def files(self, **env):
        """The step "files", in a new out/."""
        shutil.rmtree(self.nightly / "out", ignore_errors=True)
        env = {"GH_TOKEN": "x", "GH_REPO": "o/r", "BASE_VERSION": "0.1.0",
               "VERSION": "0.1.0-nightly.42+abcdef0", "GITHUB_REPOSITORY": "o/r", "GITHUB_SHA": "abcdef0" + "0" * 33,
               "GITHUB_RUN_NUMBER": "42", "GH_RELEASE": str(self.release), **env}
        r = run(FILES_STEP, self.nightly, **env)
        if r.returncode == 0:
            self.steps["files"] = {"outputs": r.outputs}
        return r

    def check_web(self, where=None, **env):
        """The step "check the web build", in `where` (the nightly's folder; the pages job's is the same text)."""
        return run(CHECK_WEB, where or self.nightly, **{"WEB_SHA256": self.outputs["web"]["sha256"], **env})

    def check_files(self, outputs=None):
        """The step "check the files" (and "check the files again": the same text and environment)."""
        return run(FILES, self.nightly, NEEDS=self.needs(outputs), STEPS=json.dumps(self.steps))

    def builds(self):
        r = run(BUILDS, self.nightly, GH_TOKEN="x", GH_REPO="o/r", VERSION="0.1.0-nightly.42+abcdef0",
                GITHUB_SHA="abcdef0" + "0" * 33, GITHUB_RUN_NUMBER="42", GH_RELEASE=str(self.release))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.steps["builds"] = {"outputs": r.outputs}

    def run_release(self):
        log = self.dir / "gh.log"
        log.write_text("")
        r = run(RELEASE, self.nightly, GH_TOKEN="x", GH_REPO="o/r", SHA="abc", VERSION="v", GITHUB_REF_NAME="main")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        return r, [l.split()[3:-1] for l in log.read_text().splitlines() if l.startswith("release upload")]

    def release_uploads(self):
        r, uploads = self.run_release()
        # (the nightly job's output `released`, which the fdroid job waits for)
        self.assertEqual(r.outputs.get("published"), "true")
        return uploads

    def assert_ok(self, r):
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)

    def assert_refused(self, r, what):
        self.assertNotEqual(r.returncode, 0)
        self.assertIn(f"::error::{what} is not", r.stdout)

    def test_the_files_made_go_out(self):
        self.assert_ok(self.check_web())
        self.assert_ok(self.files())
        self.assert_ok(self.check_files())
        self.builds()
        self.assert_ok(self.check_files())
        out = self.nightly / "out"
        published = {f.name for f in out.iterdir()}
        self.assertEqual(published, {n for _, _, n, _, _ in EXECUTABLES} | {n for _, n, _, _ in PACKAGES} | {
            "vibeBMS-web.zip", "altstore.json", "latest.json", "latest.json.sig", "builds.json"})
        self.assertEqual(sha256(out / "latest.json"), self.manifest_sha)
        self.assertEqual(sha256(out / "latest.json.sig"), self.sig_sha)
        # the zip has the web job's build as the artifact holds it (no hidden files, the link's file)
        names = subprocess.run(["unzip", "-Z1", str(out / "vibeBMS-web.zip")], capture_output=True, text=True,
                               check=True).stdout.split()
        self.assertEqual(sorted(names), ["index.html", "pkg/link.html", "pkg/vibebms_web_bg.wasm"])
        uploads = self.release_uploads()
        self.assertEqual(sorted(f for u in uploads for f in u), sorted(f"out/{n}" for n in published))

    def test_without_a_key(self):
        # no signature to check or publish, and none may be there
        (self.nightly / "update" / "latest.json.sig").unlink()
        self.outputs["update-manifest"]["signed"] = "false"
        self.outputs["sign-update"] = {}
        self.assert_ok(self.files())
        self.assert_ok(self.check_files())
        self.assertFalse((self.nightly / "out" / "latest.json.sig").exists())
        shutil.copy(self.sign / "manifest" / "latest.json.sig", self.nightly / "out")
        self.assert_refused(self.check_files(), "latest.json.sig")
        # (nor before builds.json)
        (self.nightly / "out" / "latest.json.sig").unlink()
        self.builds()
        self.assert_ok(self.check_files())

    def test_a_replaced_file_stops_the_release(self):
        # another job's file in any artifact (an executable, the Flatpaks, the dmg, the ipa, the APK)
        for artifact, name, published in [(a, f, n) for a, f, n, _, _ in EXECUTABLES] + [(a, f, f) for a, f, _, _ in PACKAGES]:
            with self.subTest(published):
                f = self.nightly / "art" / f"vibeBMS-{artifact}" / name
                made = f.read_bytes()
                f.write_bytes(b"another build")
                self.assert_ok(self.files())
                self.assert_refused(self.check_files(), published)
                f.write_bytes(made)
        self.assert_ok(self.files())
        self.assert_ok(self.check_files())

    def test_a_maker_that_gave_no_sha256_stops_the_release(self):
        for job, out in [(j, o) for _, _, _, j, o in EXECUTABLES] + [(j, o) for _, _, j, o in PACKAGES]:
            with self.subTest(f"{job} {out}"):
                outputs = json.loads(json.dumps(self.outputs))
                del outputs[job][out]
                self.assert_ok(self.files())
                r = self.check_files(outputs)
                self.assertNotEqual(r.returncode, 0)
                self.assertIn(f"made (it gave no SHA-256: GitHub drops a job output in which a secret's value appears, "
                              f"as a short secret of hex digits can; docs/BUILDING.md, \"Android signing\"): nothing is "
                              f"published", r.stdout)
                self.assertIn(f"the job {job} made", r.stdout)

    def test_a_replaced_web_build_stops_the_release_and_the_site(self):
        # the nightly's folder, and the pages job's: its download of vibeBMS-web, which it then uploads as the site
        pages = self.dir / "pages"
        shutil.copytree(self.nightly / "art" / "vibeBMS-web", pages / "art" / "vibeBMS-web")
        for where in (self.nightly, pages):
            w = where / "art" / "vibeBMS-web"
            for change in ("replace", "add", "remove", "hidden-only", "all"):
                with self.subTest(f"{where.name} {change}"):
                    {"replace": lambda: (w / "index.html").write_text("<html>another</html>\n"),
                     "add": lambda: (w / "extra.js").write_text("x\n"),
                     "remove": lambda: (w / "pkg" / "link.html").unlink(),
                     # (a hidden file is in neither upload: it changes nothing)
                     "hidden-only": lambda: (w / ".well-known").write_text("x\n"),
                     "all": lambda: shutil.rmtree(w)}[change]()
                    r = self.check_web(where)
                    if change == "hidden-only":
                        self.assert_ok(r)
                        (w / ".well-known").unlink()
                        continue
                    self.assertNotEqual(r.returncode, 0)
                    self.assertIn("::error::the artifact vibeBMS-web is not the build the job web made", r.stdout)
                    shutil.rmtree(w, ignore_errors=True)
                    shutil.copytree(self.dir / "nightly-web", w)
            r = self.check_web(where, WEB_SHA256="")
            self.assertIn("::error::the artifact vibeBMS-web is not the build the job web made", r.stdout)
            self.assert_ok(self.check_web(where))

    def test_a_replaced_zip_or_list_stops_the_release(self):
        # the files this job makes (the web zip, altstore.json) and the ones it downloads by name
        for name in ("vibeBMS-web.zip", "altstore.json", "latest.json", "latest.json.sig"):
            with self.subTest(name):
                self.assert_ok(self.files())
                (self.nightly / "out" / name).write_bytes(b"another")
                self.assert_refused(self.check_files(), name)
        self.assert_ok(self.files())
        self.assert_refused(self.check_files({**self.outputs, "update-manifest": {"sha256": "0" * 64, "signed": "true"}}),
                            "latest.json")
        self.assert_refused(self.check_files({**self.outputs, "sign-update": {"sha256": "0" * 64}}), "latest.json.sig")
        (self.nightly / "out" / "latest.json.sig").unlink()
        self.assert_refused(self.check_files(), "latest.json.sig")

    def test_a_file_no_job_made_stops_the_release(self):
        for name in ("vibebms-linux-riscv64", ".hidden", "folder"):
            with self.subTest(name):
                self.assert_ok(self.files())
                f = self.nightly / "out" / name
                f.mkdir() if name == "folder" else f.write_bytes(b"x")
                r = self.check_files()
                self.assertNotEqual(r.returncode, 0)
                self.assertIn(f"::error::{name} is not the file of any job", r.stdout)
        # the F-Droid repository's files are the fdroid job's, after the release: none goes up with it
        for name in ("fdroid.txt", "fdroid-qr.png"):
            with self.subTest(name):
                self.assert_ok(self.files())
                (self.nightly / "out" / name).write_bytes(b"x")
                self.assertIn(f"::error::{name} is not the file of any job", self.check_files().stdout)
        # builds.json only with the SHA-256 its step gave
        self.assert_ok(self.files())
        self.builds()
        self.assert_ok(self.check_files())
        (self.nightly / "out" / "builds.json").write_text("{}")
        self.assert_refused(self.check_files(), "builds.json")

    def test_a_file_changed_after_the_first_check_stops_the_upload(self):
        # what the step between the two checks (builds.json) could do
        for name in ("vibeBMS.apk", "vibebms-linux-arm64", "vibeBMS-web.zip", "builds.json"):
            with self.subTest(name):
                self.steps = {}
                self.assert_ok(self.files())
                self.assert_ok(self.check_files())
                self.builds()
                self.assert_ok(self.check_files())
                (self.nightly / "out" / name).write_bytes(b"changed")
                self.assert_refused(self.check_files(), name)

    def test_the_list_is_uploaded_last(self):
        self.assert_ok(self.files())
        self.assert_ok(self.check_files())
        uploads = self.release_uploads()
        self.assertEqual(uploads[-2:], [["out/latest.json.sig"], ["out/latest.json"]])
        self.assertEqual(sorted(f for u in uploads[:-2] for f in u),
                         sorted(f"out/{f.name}" for f in (self.nightly / "out").iterdir()
                                if f.name not in ("latest.json", "latest.json.sig")))

    def test_a_release_not_published_is_not_released(self):
        # the branch moved on: nothing goes up, and the output the fdroid job waits for is not set
        (self.nightly / "src" / "tools" / "ci_moved_on.sh").write_text("#!/bin/sh\necho yes\n")
        self.assert_ok(self.files())
        r, uploads = self.run_release()
        self.assertEqual(uploads, [])
        self.assertNotIn("published", r.outputs)


class Pins(unittest.TestCase):
    """Every action the workflows and the composite actions use is pinned to a commit, with its version in a
    comment, which Dependabot moves (with its cooldown): a tag moved in an action's repository runs nothing new
    here. Above all in the jobs that hold a key or a token that can write (sign-update, android-sign, fdroid,
    pages, nightly), where an action could read the key from the runner."""

    def uses(self, lines):
        """What each step of `lines` uses, but local actions (whose own steps are read in their files)."""
        for line in lines:
            m = re.fullmatch(r"\s*(?:- )?uses: (.*)", line)
            if m:
                yield m.group(1)

    def files(self):
        here = WORKFLOW.parent.parent
        return sorted(here.glob("workflows/*.yml")) + sorted(here.glob("actions/*/action.yml"))

    def assert_pinned(self, what, where):
        m = re.fullmatch(r"([\w.-]+/[\w.-]+)(/[\w./-]+)?@([0-9a-f]{40})(?: # (.*))?", what)
        self.assertTrue(m, f"{where}: {what} is not pinned to a commit")
        if m.group(1).startswith("actions/"):
            self.assertRegex(m.group(4) or "", r"^v\d+\.\d+\.\d+$", f"{where}: {what} names no version")
        return m.group(1), m.group(3), m.group(4)

    def test_every_action_is_pinned_to_a_commit(self):
        pins = {}
        for f in self.files():
            for what in self.uses(f.read_text().splitlines()):
                if not what.startswith("./"):
                    repo, commit, version = self.assert_pinned(what, f.name)
                    # (an action is at one commit wherever it is used)
                    self.assertEqual(pins.setdefault(repo, (commit, version)), (commit, version), f"{f.name}: {what}")
        self.assertIn("actions/checkout", pins)

    def test_the_jobs_that_hold_keys_run_pinned_actions(self):
        here = WORKFLOW.parent.parent.parent
        held = set()
        for job in Outputs.jobs(self):
            text = "\n".join(l for l in expand(job_lines(job)) if not l.lstrip().startswith("#"))
            if "secrets." in text or "environment:" in text or re.search(r"^      [\w-]+: write$", text, re.M):
                held.add(job)
        self.assertLessEqual({"sign-update", "android-sign", "fdroid", "pages", "nightly"}, held)
        for job in held:
            steps = list(self.uses(expand(job_lines(job))))
            for what in steps:
                if what.startswith("./"):
                    steps += self.uses((here / what / "action.yml").read_text().splitlines())
                else:
                    self.assert_pinned(what, job)


class Caches(unittest.TestCase):
    """Any job of a run of the default branch can save a cache entry under any key: there, the jobs that make the
    release's files restore none of their own (they look their entries up and save them when they are missing), and
    the jobs that hold a key use no cache at all. What the release jobs still restore is checked before use (apt's
    packages, the CJK fonts)."""

    MAIN = "github.ref == format('refs/heads/{0}', github.event.repository.default_branch)"
    CHECKED = ("apt-", "noto-cjk-")

    def action(self, uses):
        return (WORKFLOW.parent.parent.parent / uses / "action.yml").read_text().splitlines()

    def cached(self, lines):
        """The lines of each actions/cache step in `lines` (its `if:` and its `with:`), and of the local actions
        they use."""
        for i, line in enumerate(lines):
            m = re.fullmatch(r"(\s*)(?:- )?uses: (\S+).*", line)
            if not m:
                continue
            if m.group(2).startswith("./"):
                yield from self.cached(self.action(m.group(2)))
            elif m.group(2).startswith("actions/cache@"):
                first = line.lstrip().startswith("- ")
                at = indent(line) if first else indent(line) - 2
                end = next((j for j in range(i + 1, len(lines)) if lines[j].strip() and (
                    indent(lines[j]) < at or (indent(lines[j]) == at and lines[j].lstrip().startswith(("- ", "#"))))),
                    len(lines))
                yield [l.strip().removeprefix("- ") for l in lines[i - (not first):end] if l.strip()]

    def test_rust_setup_restores_nothing_for_a_release_build_on_the_default_branch(self):
        lines = self.action("./.github/actions/rust-setup")
        text = "\n".join(lines)
        # (on unless a job says otherwise)
        self.assertRegex(text, r'\n  release:\n    description: >-\n(      .*\n)+    default: "true"\n')
        self.assertIn(f"lookup-only: ${{{{ inputs.release == 'true' && {self.MAIN} }}}}", text)
        # only the checks say otherwise
        jobs = [job for job in Outputs.jobs(self) if '          release: "false"' in expand(job_lines(job))]
        self.assertEqual(jobs, ["test", "cross-check"])

    def test_the_release_jobs_restore_only_what_is_checked(self):
        for job in Outputs.jobs(self):
            for block in self.cached(expand(job_lines(job))):
                key = next(l for l in block if l.startswith("key: "))[5:]
                if not key.startswith(self.CHECKED):
                    self.assertIn(f"lookup-only: ${{{{ {self.MAIN} }}}}", block, f"{job}: {key}")

    def test_the_jobs_that_hold_keys_use_no_cache(self):
        for job in ("sign-update", "android-sign", "fdroid", "pages", "nightly"):
            lines = expand(job_lines(job))
            # (android-sign's tools are those that sign: not the APK's build, which has a cache)
            cached = [b for b in self.cached(lines) if "if: inputs.tools == 'apk'" not in b]
            self.assertEqual(cached, [], job)
            self.assertFalse([l for l in lines if "rust-setup" in l or "rust-build" in l], job)
        self.assertIn("          tools: sign", job_lines("android-sign"))
        self.assertNotIn("cache:", "\n".join(self.action("./.github/actions/android-setup")))

    def test_what_pip_installs_is_pinned_by_hash(self):
        installs = [l.strip() for l in LINES if re.search(r'pip"? install', l)]
        self.assertTrue(installs)
        for line in installs:
            self.assertRegex(line, r" --require-hashes .*-r \S+\.txt$", line)
        self.assertIn("-r tools/pillow.txt", step("built-in skins up to date"))


class FDroid(unittest.TestCase):
    """The fdroid job: after the release and the site, on the APK android-sign signed, and the nightly
    job without any of it."""

    block, outputs, needs = Outputs.block, Outputs.outputs, Outputs.needs

    def setUp(self):
        self.dir = pathlib.Path(tempfile.mkdtemp())
        self.job = self.dir / "fdroid"
        (self.job / "apk").mkdir(parents=True)
        self.apk = self.job / "apk" / "vibeBMS.apk"
        self.apk.write_bytes(b"the signed APK")
        (self.dir / "bin").mkdir()
        (self.dir / "bin" / "gh").write_text(GH)
        (self.dir / "bin" / "gh").chmod(0o755)
        self.summary = self.dir / "summary.md"
        self.summary.write_text("")

    def tearDown(self):
        shutil.rmtree(self.dir)

    def step_names(self, job):
        return [unpinned(l).strip().removeprefix("- ").removeprefix("name: ").removeprefix("uses: ")
                for l in expand(job_lines(job)) if re.fullmatch(r"      - (name|uses): .*", l)]

    def test_after_the_release_and_the_site(self):
        for job in ("nightly", "pages", "android-sign"):
            self.assertIn(job, self.needs("fdroid"))
        lines = job_lines("fdroid")
        # only when the nightly published the release (its release step's output), whatever the deploy did
        self.assertIn("    if: ${{ !cancelled() && needs.nightly.outputs.released == 'true' }}", lines)
        self.assertEqual(self.outputs("nightly")["released"], "${{ steps.release.outputs.published }}")
        self.assertIn('echo "published=true" >> "$GITHUB_OUTPUT"', RELEASE.splitlines()[-1])
        self.assertIn("    environment: release", lines)
        self.assertEqual(self.block("fdroid", "permissions"), ["      contents: write"])
        self.assertIn("permissions:\n  contents: read", "\n".join(LINES))

    def test_the_nightly_job_runs_no_f_droid_tool(self):
        # (its comments and the release notes may name the repository)
        text = "\n".join(l for l in expand(job_lines("nightly")) if not l.lstrip().startswith("#"))
        for word in ("fdroidserver", "fdroid_repo.sh", "pip", "python", "FDROID", "keystore", "secrets.",
                     "environment:"):
            self.assertNotIn(word, text, word)
        self.assertFalse([n for n in self.step_names("nightly") if "F-Droid" in n or "python" in n])

    def test_the_apk_is_checked_before_the_tools_and_the_key(self):
        names = self.step_names("fdroid")
        self.assertEqual(names[:2], ["actions/download-artifact", "check the APK"])
        at = names.index("F-Droid repository")
        self.assertEqual(names[at - 1], "check the APK again")
        self.assertLess(names.index("F-Droid tools"), at - 1)
        self.assertIn("          name: vibeBMS-android\n          path: apk", "\n".join(job_lines("fdroid")))
        # the same text both times, and the repository is built of the checked file
        self.assertEqual(key_of("check the APK", "run", "fdroid"), "&check-apk |")
        self.assertEqual(key_of("check the APK again", "run", "fdroid"), "*check-apk")
        self.assertEqual(key_of("check the APK again", "env", "fdroid"), "*check-apk-env")
        self.assertIn("src/tools/fdroid_repo.sh build apk/vibeBMS.apk ", step("F-Droid repository"))

    def test_a_replaced_apk_stops_it(self):
        made = sha256(self.apk)
        self.assertEqual(run(CHECK_APK, self.job, APK_SHA256=made).returncode, 0)
        for change in ("replace", "empty-output", "link", "missing"):
            with self.subTest(change):
                self.apk.unlink()
                if change == "link":
                    (self.job / "elsewhere.apk").write_bytes(b"the signed APK")
                    self.apk.symlink_to(self.job / "elsewhere.apk")
                elif change != "missing":
                    self.apk.write_bytes(b"another APK" if change == "replace" else b"the signed APK")
                r = run(CHECK_APK, self.job, APK_SHA256="" if change == "empty-output" else made)
                self.assertNotEqual(r.returncode, 0)
                self.assertIn("::error::the artifact vibeBMS-android is not the APK the job android-sign signed",
                              r.stdout)
                self.apk.unlink(missing_ok=True)
                self.apk.write_bytes(b"the signed APK")

    def test_skipped_without_the_repositorys_keys(self):
        for signing, have_key, why in (("throwaway", "true", "throwaway key"), ("repository", "false", "no key")):
            with self.subTest(signing=signing, have_key=have_key):
                self.summary.write_text("")
                r = run(FDROID_TOOLS, self.job, APK_SIGNING=signing, HAVE_KEY=have_key,
                        GITHUB_STEP_SUMMARY=str(self.summary))
                self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
                self.assertNotIn("ready", r.outputs)
                self.assertIn(why, self.summary.read_text())
                self.assertFalse((self.job / "runner-temp" / "fdroidserver").exists())

    def publish(self, moved_on):
        tools = self.job / "src" / "tools"
        tools.mkdir(parents=True, exist_ok=True)
        (tools / "ci_moved_on.sh").write_text(f"#!/bin/sh\necho {moved_on}\n")
        (tools / "fdroid_repo.sh").write_text('#!/bin/sh\necho "fdroid_repo.sh $*" >> "$GH_LOG"\n')
        for f in tools.iterdir():
            f.chmod(0o755)
        work = self.job / "runner-temp" / "fdroid"
        work.mkdir(parents=True, exist_ok=True)
        for name, text in (("fdroid.txt", "address"), ("fdroid-qr.png", "png"), ("fingerprint", "AB"),
                           ("app_id", "io.github.vibebms.nightly")):
            (work / name).write_text(text)
        log = self.dir / "gh.log"
        log.write_text("")
        r = run(FDROID_PUBLISH, self.job, GH_TOKEN="x", GH_REPO="o/r", SHA="abc", VERSION="v",
                GITHUB_REF_NAME="main", GITHUB_STEP_SUMMARY=str(self.summary))
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        return [l.replace(str(work), "$work") for l in log.read_text().splitlines()]

    def test_published_to_the_branch_and_the_release(self):
        self.assertEqual(self.publish("no"), [
            "fdroid_repo.sh push $work https://github.com/o/r.git fdroid-repo",
            "release upload nightly $work/fdroid.txt $work/fdroid-qr.png --clobber"])
        self.assertIn("fingerprint (SHA-256): `AB`", self.summary.read_text())
        # a newer commit's run publishes its own
        self.assertEqual(self.publish("yes"), [])


if __name__ == "__main__":
    unittest.main()
