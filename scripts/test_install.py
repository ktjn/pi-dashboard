"""Runs deploy/install.sh against a fake GitHub and systemd.

The script gets a PATH holding only stubs and wrappers for the tools it may
use, and a temporary HOME, so nothing on the host is read or changed.
On Windows the tests run inside WSL.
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
    " sed sha256sum tar tr gzip"
).split()

TOKEN = "github_pat_11TEST_token"
REFUSED_KEY = "refused-key-0123456789"
API = "https://api.github.com/repos/ktjn/pi-dashboard"

# Answers from $STUB_DIR/responses/<URL with / as _>; 401 without the token.
CURL = """#!/bin/bash
echo "$*" >> "$STUB_DIR/curl.log"
while [ $# -gt 0 ]; do
  case "$1" in
    -K) url="$(sed -n 's/^url = "\\(.*\\)"$/\\1/p' "$2")"; shift ;;
    --max-time|--max-filesize) shift ;;
    -H) case "$2" in @*) auth="$(cat "${2#@}")" ;; esac; shift ;;
    -o) out=$2; shift ;;
    -w|--proto) shift ;;
    -*) ;;
    *) url=$1 ;;
  esac
  shift
done
if [ -e "$STUB_DIR/offline" ]; then printf 000; exit 6; fi
case "$url" in
  https://api.github.com/*) ;;
  *)
    printf '%s|%s\n' "$url" "$auth" >> "$STUB_DIR/sent.log"
    [ "${auth#*: }" != "$REFUSED_KEY" ] || { printf 403; exit; }
    auth="Authorization: Bearer $VALID_TOKEN" ;;
esac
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


class InstallerCase(unittest.TestCase):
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
            "REFUSED_KEY": REFUSED_KEY,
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


class InstallTest(InstallerCase):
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


FOOTBALL_URL = "https://api.football-data.org/v4/competitions/SA/standings"
HIGHLIGHTLY_URL = (
    "https://soccer.highlightly.net/leagues?leagueName=Allsvenskan&countryCode=SE"
)
ICAL_URL = "https://calendar.example/ical/a%40b/private-1/basic.ics"
KEY = "good-key-0123456789"
SHEET = "1TestSheet_0123456789-abc"
IDEAS = "Id%C3%A9er"
CONDITIONS = "F%C3%B6rh%C3%A5llanden"


class ConfigureTest(InstallerCase):
    def setUp(self) -> None:
        super().setUp()
        self.stub("systemctl", '#!/bin/sh\necho "$*" >> "$STUB_DIR/systemctl.log"\n')
        self.env_file = self.home / ".config/pi-dashboard/env"
        self.answer(FOOTBALL_URL, b"{}")
        self.answer(ICAL_URL, b"BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nEND:VEVENT\r\n")
        self.answer(HIGHLIGHTLY_URL, b'{"data": [{"id": 4242, "name": "Allsvenskan"}]}')

    def answer(self, url: str, body: bytes) -> None:
        (self.stubs / "responses" / url.replace("/", "_")).write_bytes(body)

    def write_env(self, text: str) -> None:
        self.env_file.parent.mkdir(parents=True)
        self.env_file.write_text(text)

    def write_board(self, text: str) -> None:
        board = self.home / "pi-dashboard/current/board.toml"
        board.parent.mkdir(parents=True)
        board.write_text(text)

    def log(self, name: str) -> str:
        path = self.stubs / name
        return path.read_text() if path.exists() else ""

    def test_settings_are_stored_privately_and_other_lines_kept(self) -> None:
        self.write_env(
            "# mine\n# HIGHLIGHTLY_API_KEY=\nOTHER=1\nCALENDAR_ICAL_URL=old\n"
        )
        secrets = [KEY, f"{KEY}-2", ICAL_URL, "control-password-1"]
        typed = [*secrets[:3], "", secrets[3]]
        result = self.install("--configure", typed="\n".join(typed))
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(
            self.env_file.read_text(),
            f"# mine\nOTHER=1\nFOOTBALL_DATA_ORG_API_KEY={KEY}\n"
            f"HIGHLIGHTLY_API_KEY={KEY}-2\nCALENDAR_ICAL_URL={ICAL_URL}\n"
            "REMOTE_CONTROL_TOKEN=control-password-1\n",
        )
        self.assertEqual(self.env_file.stat().st_mode & 0o777, 0o600)
        sent = self.log("sent.log")
        self.assertIn(f"{FOOTBALL_URL}|X-Auth-Token: {KEY}\n", sent)
        self.assertIn(f"{HIGHLIGHTLY_URL}|x-rapidapi-key: {KEY}-2\n", sent)
        for secret in secrets:
            self.assertNotIn(secret, result.stdout + result.stderr)
            self.assertNotIn(secret, self.log("curl.log"))
        self.assertIn("try-restart pi-dashboard.service", self.log("systemctl.log"))
        self.assertFalse((self.home / "pi-dashboard/current").exists())

    def test_enter_keeps_and_rechecks_the_stored_value(self) -> None:
        self.write_env(f"FOOTBALL_DATA_ORG_API_KEY={KEY}\n")
        result = self.install("--football-key", typed="")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("Unchanged: works", result.stdout)
        self.assertEqual(
            self.env_file.read_text(), f"FOOTBALL_DATA_ORG_API_KEY={KEY}\n"
        )
        self.assertEqual(self.log("systemctl.log"), "")

    def test_a_refused_key_keeps_the_stored_one(self) -> None:
        self.write_env(f"FOOTBALL_DATA_ORG_API_KEY={KEY}\n")
        result = self.install("--football-key", typed=REFUSED_KEY)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("NOT SAVED: football-data.org refused it", result.stdout)
        self.assertEqual(
            self.env_file.read_text(), f"FOOTBALL_DATA_ORG_API_KEY={KEY}\n"
        )

    def test_malformed_values_are_not_sent_or_saved(self) -> None:
        for flag, value in (
            ("--football-key", "short"),
            ("--calendar-url", "http://calendar.example/basic.ics"),
            ("--calendar-url", 'https://calendar.example/"x'),
            ("--control-token", "has spaces in the middle"),
        ):
            with self.subTest(flag=flag, value=value):
                result = self.install(flag, typed=value)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("NOT SAVED", result.stdout)
        self.assertEqual(self.log("sent.log"), "")
        self.assertFalse(self.env_file.exists())

    def test_a_calendar_page_that_is_not_a_feed_is_refused(self) -> None:
        self.answer(ICAL_URL, b"<html>sign in</html>")
        result = self.install("--calendar-url", typed=ICAL_URL)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("not an iCal feed", result.stdout)
        self.assertFalse(self.env_file.exists())

    def test_a_key_that_cannot_be_tried_is_saved_as_unverified(self) -> None:
        (self.stubs / "offline").touch()
        result = self.install("--football-key", typed=KEY)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("not verified", result.stdout)
        self.assertIn(KEY, self.env_file.read_text())

    def test_a_wrong_allsvenskan_id_is_reported(self) -> None:
        self.write_board("highlightly_league_id = 113\n")
        result = self.install("--highlightly-key", typed=KEY)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("league 4242 there and board.toml says 113", result.stdout)

    def sheet_tab(self, tab: str, body: str, sheet: str = SHEET) -> None:
        url = f"https://docs.google.com/spreadsheets/d/{sheet}/gviz/tq"
        self.answer(f"{url}?tqx=out:csv&headers=1&sheet={tab}", body.encode())

    def test_an_ideas_sheet_is_set_from_its_address(self) -> None:
        self.sheet_tab(IDEAS, '"Idé","Aktiv"\n"Bada","Ja"\n"Fika","Ja"\n"",""\n')
        self.sheet_tab(CONDITIONS, '"Förhållande","Värde"\n"Snö på marken","Ja"\n')
        address = f"https://docs.google.com/spreadsheets/d/{SHEET}/edit?gid=0#gid=0"
        for typed in (address, SHEET):
            with self.subTest(typed=typed):
                result = self.install("--ideas-sheet", typed=typed)
                self.assertEqual(result.returncode, 0, result.stdout)
                self.assertIn("works, 2 ideas\n", result.stdout)
                self.assertEqual(self.env_file.read_text(), f"IDEAS_SHEET_ID={SHEET}\n")

    def test_an_unusable_ideas_sheet_is_explained_and_not_saved(self) -> None:
        first_tab = '"Something","Else"\n"a","b"\n'
        for body, message in (
            ("<!DOCTYPE html><html>sign in</html>", "Anyone with the link"),
            (first_tab, 'the tab "Idéer"'),
            ('"Idé"\n', "holds no ideas"),
        ):
            with self.subTest(message=message):
                self.sheet_tab(IDEAS, body)
                self.sheet_tab(CONDITIONS, first_tab)
                result = self.install("--ideas-sheet", typed=SHEET)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(message, result.stdout)
                self.assertFalse(self.env_file.exists())

    def test_enter_checks_the_releases_ideas_sheet_without_storing_it(self) -> None:
        self.write_board(f'[ideas]\nspreadsheet_id = "{SHEET}"\n')
        self.sheet_tab(IDEAS, '"Idé"\n"Bada"\n')
        self.sheet_tab(CONDITIONS, '"Idé"\n"Bada"\n')
        result = self.install("--ideas-sheet", typed="")
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertIn('works, 1 ideas; the tab "Förhållanden"', result.stdout)
        self.assertFalse(self.env_file.exists())

    def test_a_control_password_can_be_made(self) -> None:
        result = self.install("--control-token", typed="new")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertRegex(
            self.env_file.read_text(), r"^REMOTE_CONTROL_TOKEN=[0-9a-f]{32}\n$"
        )

    def test_a_value_on_the_command_line_is_refused_without_repeating_it(self) -> None:
        for args in ((f"--football-key={KEY}",), ("--football-key", KEY)):
            with self.subTest(args=args):
                result = self.install(*args)
                self.assertNotEqual(result.returncode, 0)
                self.assertNotIn(KEY, result.stdout + result.stderr)
        self.assertFalse(self.env_file.exists())


def load_tests(loader, tests, pattern):
    if os.name != "nt":
        return tests

    class WslTests(unittest.TestCase):
        def test_linux_tests_inside_wsl(self):
            result = subprocess.run(
                [
                    "wsl.exe",
                    "--cd",
                    str(ROOT),
                    "--exec",
                    "python3",
                    "-m",
                    "unittest",
                    "discover",
                    "-s",
                    "scripts",
                    "-p",
                    Path(__file__).name,
                ],
                env={**os.environ, "WSL_UTF8": "1"},
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
                timeout=300,
            )
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    return loader.loadTestsFromTestCase(WslTests)


if __name__ == "__main__":
    unittest.main()
