"""Runs deploy/install.sh against a fake GitHub and systemd.

The script gets a PATH holding only stubs and wrappers for the tools it may
use, and a temporary HOME, so nothing on the host is read or changed.
"""

import hashlib
import io
import json
import os
import shlex
import shutil
import subprocess
import tarfile
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TAG = "v1.2.3"
BASH = shutil.which("bash")
BUNDLE = f"pi-dashboard-{TAG}-aarch64-unknown-linux-gnu.tar.gz"
TOOLS = (
    "awk bash cat chmod grep install ln mkdir mktemp mv python3 rm sh"
    " sha256sum tar tr gzip"
).split()

TOKEN = "github_pat_11TEST_token"
API = "https://api.github.com/repos/ktjn/pi-dashboard"

# Answers from $STUB_DIR/responses/<URL with / as _>; 401 without the token.
CURL = """#!/bin/bash
echo "$*" >> "$STUB_DIR/curl.log"
while [ $# -gt 0 ]; do
  case "$1" in
    -H) case "$2" in @*) auth="$(cat "${2#@}")" ;; esac; shift ;;
    -o) out=$2; shift ;;
    -w|--proto) shift ;;
    -*) ;;
    *) url=$1 ;;
  esac
  shift
done
[ "$auth" = "Authorization: Bearer $VALID_TOKEN" ] || { printf 401; exit; }
body="$STUB_DIR/responses/${url//[\\/]/_}"
[ -e "$body" ] || { printf 404; exit; }
cat "$body" > "$out"
printf 200
"""


def bundle_bytes() -> bytes:
    files = [
        "dashboard-pi",
        "reconcile_power",
        "update_agent",
        "board.toml",
        "systemd/pi-dashboard.service",
        "autostart/pi-dashboard.desktop",
    ]
    buffer = io.BytesIO()
    with tarfile.open(fileobj=buffer, mode="w:gz") as archive:
        for name in files:
            info = tarfile.TarInfo(name)
            info.size = len(name)
            archive.addfile(info, io.BytesIO(name.encode()))
    return buffer.getvalue()


class InstallTest(unittest.TestCase):
    def setUp(self) -> None:
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.stubs = Path(temp.name) / "stubs"
        self.bin = Path(temp.name) / "bin"
        self.home = Path(temp.name) / "home"
        for path in (self.stubs / "responses", self.bin, self.home):
            path.mkdir(parents=True)
        for tool in TOOLS:
            # Wrappers, not symlinks: a tool may itself be one that needs PATH.
            path = shlex.quote(os.environ["PATH"])
            self.stub(tool, f'#!/bin/sh\nPATH={path}\nexec {tool} "$@"\n')
        self.stub("curl", CURL)
        self.stub("systemctl", "#!/bin/sh\n")
        self.stub("uname", "#!/bin/sh\necho x86_64\n")
        self.stub("id", '#!/bin/sh\n[ "$1" = -u ] && echo 1000 || echo adm\n')

        self.token_file = self.home / ".config/pi-dashboard/github-token"
        bundle = bundle_bytes()
        digest = hashlib.sha256(bundle).hexdigest()
        assets = [
            {"name": BUNDLE, "url": f"{API}/releases/assets/1"},
            {"name": f"{BUNDLE}.sha256", "url": f"{API}/releases/assets/2"},
        ]
        release = json.dumps({"tag_name": TAG, "assets": assets}).encode()
        self.respond("", b"{}")
        self.respond("/releases/latest", release)
        self.respond(f"/releases/tags/{TAG}", release)
        self.respond("/releases/assets/1", bundle)
        self.respond("/releases/assets/2", f"{digest}  {BUNDLE}\n".encode())

    def response(self, path: str) -> Path:
        return self.stubs / "responses" / f"{API}{path}".replace("/", "_")

    def respond(self, path: str, body: bytes) -> None:
        self.response(path).write_bytes(body)

    def stub(self, name: str, script: str) -> None:
        path = self.bin / name
        path.write_text(script)
        path.chmod(0o755)

    def install(
        self, *args: str, typed: str = TOKEN
    ) -> subprocess.CompletedProcess[str]:
        env = {
            "PATH": str(self.bin),
            "HOME": str(self.home),
            "STUB_DIR": str(self.stubs),
            "VALID_TOKEN": TOKEN,
        }
        return subprocess.run(
            [BASH, ROOT / "deploy/install.sh", *args],
            env=env,
            input=f"{typed}\n" if typed else "",
            capture_output=True,
            text=True,
            timeout=20,
        )

    def assert_refused(self, message: str, typed: str = TOKEN) -> None:
        result = self.install(typed=typed)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(message, result.stderr)
        self.assertFalse((self.home / "pi-dashboard/current").exists())

    def test_first_install_stores_the_token_privately(self) -> None:
        result = self.install()
        self.assertEqual(result.returncode, 0, result.stderr)
        current = self.home / "pi-dashboard/current"
        self.assertEqual(os.readlink(current), f"releases/{TAG}")
        self.assertTrue((current / "update_agent").is_file())
        self.assertEqual(self.token_file.read_text(), f"{TOKEN}\n")
        self.assertEqual(self.token_file.stat().st_mode & 0o777, 0o600)
        self.assertNotIn(TOKEN, result.stdout + result.stderr)
        self.assertNotIn(TOKEN, (self.stubs / "curl.log").read_text())
        # `journalctl --user` shows nothing on Pi OS's in-memory journal.
        self.assertIn("journalctl --user-unit pi-dashboard ", result.stdout)

    def test_reinstall_uses_the_stored_token_and_a_chosen_tag(self) -> None:
        self.assertEqual(self.install().returncode, 0)
        result = self.install(TAG, typed="")
        self.assertEqual(result.returncode, 0, result.stderr)
        log = (self.stubs / "curl.log").read_text()
        self.assertIn(f"{API}/releases/tags/{TAG}", log)

    def test_new_token_replaces_an_expired_one(self) -> None:
        self.token_file.parent.mkdir(parents=True)
        self.token_file.write_text("github_pat_expired\n")
        self.assert_refused("--new-token", typed="")
        self.assertEqual(self.install("--new-token").returncode, 0)
        self.assertEqual(self.token_file.read_text(), f"{TOKEN}\n")
        self.assertEqual(self.token_file.stat().st_mode & 0o777, 0o600)

    def test_a_rejected_token_is_explained_and_not_stored(self) -> None:
        self.assert_refused("GitHub rejected the token", typed="github_pat_wrong")
        self.assertFalse(self.token_file.exists())

    def test_a_classic_token_is_refused(self) -> None:
        self.assert_refused("not a fine-grained token", typed="ghp_classic")
        self.assertFalse((self.stubs / "curl.log").exists())

    def test_a_token_for_another_repository_is_explained(self) -> None:
        self.response("").unlink()
        self.assert_refused("cannot read ktjn/pi-dashboard")

    def test_a_missing_release_is_explained(self) -> None:
        self.response("/releases/latest").unlink()
        self.assert_refused("release latest not found")

    def test_refuses_a_bundle_that_does_not_match_its_digest(self) -> None:
        self.respond("/releases/assets/2", f"{'0' * 64}  {BUNDLE}\n".encode())
        self.assert_refused("digest mismatch")


if __name__ == "__main__":
    unittest.main()
