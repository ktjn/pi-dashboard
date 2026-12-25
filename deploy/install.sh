#!/usr/bin/env bash
# Installs the Pi Dashboard from its latest GitHub release (or the release
# tag given as $1) and sets up the systemd user units that run it and keep
# it updated. Run on the Pi as the desktop user, not root. Re-running it
# re-installs the chosen release and refreshes the units.
#
# The repository is private. The first run asks for a fine-grained GitHub
# token limited to reading this repository and stores it for the update agent,
# which runs as this same user. Copy this script to the Pi, or with a
# logged-in GitHub CLI:
#
#   gh api -H "Accept: application/vnd.github.raw" \
#     repos/ktjn/pi-dashboard/contents/deploy/install.sh > install.sh
#   less install.sh && bash install.sh            # latest release
#   bash install.sh v0.2.0                        # a specific release
#   bash install.sh --new-token                   # replace the stored token
#
# Settings: each flag asks for one value (hidden), checks it against its
# service and saves it in ~/.config/pi-dashboard/env. Nothing is installed.
# Enter keeps the current value and checks it again.
#
#   bash install.sh --configure                   # all of the ones below
#   bash install.sh --football-key                # football-data.org: Serie A
#   bash install.sh --highlightly-key             # Highlightly: Allsvenskan
#   bash install.sh --calendar-url                # Google Calendar secret iCal address
#   bash install.sh --ideas-sheet                 # Google Sheet for "Idéer idag"
#   bash install.sh --control-token               # password for the control page
set -euo pipefail

readonly REPO="ktjn/pi-dashboard"
readonly API="https://api.github.com/repos/${REPO}"
readonly NEW_TOKEN_URL="https://github.com/settings/personal-access-tokens/new?name=pi-dashboard-updates&target_name=${REPO%%/*}&expires_in=366&contents=read"
readonly ROOT="${HOME}/pi-dashboard"
readonly CONFIG_DIR="${HOME}/.config/pi-dashboard"
readonly TOKEN_FILE="${CONFIG_DIR}/github-token"
readonly ENV_FILE="${CONFIG_DIR}/env"
readonly UNIT_DIR="${HOME}/.config/systemd/user"
readonly AUTOSTART_DIR="${HOME}/.config/autostart"
# The telemetry collector (otelcol-contrib), pinned with the SHA-256 of its
# linux_arm64 tarball as published beside it (.sha256) on GitHub.
readonly OTELCOL_VERSION="0.167.0"
readonly OTELCOL_SHA256="2d5c09d39b8bfb3d5d86c6d5646388ffbd59c08262129e1efa0e24a969ee14ad"
readonly OTELCOL_URL="https://github.com/open-telemetry/opentelemetry-collector-releases/releases/download/v${OTELCOL_VERSION}/otelcol-contrib_${OTELCOL_VERSION}_linux_arm64.tar.gz"
readonly OTELCOL_DIR="${ROOT}/otelcol"

die() { echo "install: $*" >&2; exit 1; }

[ "$(id -u)" -ne 0 ] || die "run as the desktop user, not root"
for cmd in curl tar sha256sum python3 systemctl; do
  command -v "$cmd" >/dev/null || die "missing required command: $cmd"
done

new_token=""
tag_arg=""
settings=()
for arg in "$@"; do
  case "$arg" in
    --new-token) new_token=1 ;;
    --configure)
      settings+=(FOOTBALL_DATA_ORG_API_KEY HIGHLIGHTLY_API_KEY CALENDAR_ICAL_URL IDEAS_SHEET_ID REMOTE_CONTROL_TOKEN) ;;
    --football-key) settings+=(FOOTBALL_DATA_ORG_API_KEY) ;;
    --highlightly-key) settings+=(HIGHLIGHTLY_API_KEY) ;;
    --calendar-url) settings+=(CALENDAR_ICAL_URL) ;;
    --ideas-sheet) settings+=(IDEAS_SHEET_ID) ;;
    --control-token) settings+=(REMOTE_CONTROL_TOKEN) ;;
    --*=*) die "${arg%%=*} takes no value: it asks for it, so it stays out of the shell history" ;;
    -*) die "unknown option: $arg (see the top of this script)" ;;
    *)
      # Not echoed: it may be a key pasted after a flag.
      [ -z "$tag_arg" ] && [ "${#settings[@]}" -eq 0 ] \
        || die "unexpected argument; setting flags take no value, they ask for it"
      tag_arg="$arg" ;;
  esac
done
if [ "${#settings[@]}" -gt 0 ] && [ -n "$new_token$tag_arg" ]; then
  die "setting flags don't install anything; run them separately from --new-token or a release tag"
fi
if [ -n "$tag_arg" ]; then
  [[ "$tag_arg" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "release tag must look like v1.2.3"
  release_url="${API}/releases/tags/${tag_arg}"
else
  release_url="${API}/releases/latest"
fi

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# --- settings ------------------------------------------------------------

# Prints the stored value of $1, without quotes; nothing if unset.
stored_setting() {
  [ -e "$ENV_FILE" ] || return 0
  awk -v name="$1" '
    { line = $0; sub(/^[ \t]+/, "", line) }
    index(line, name "=") == 1 { value = substr(line, length(name) + 2) }
    END { gsub(/^[ \t"\x27]+|[ \t\r"\x27]+$/, "", value); print value }' "$ENV_FILE"
}

# Replaces $1 in the env file (or its empty template line) and keeps every
# other line. The old file stays if the new one can't be written in full.
store_setting() {
  mkdir -p "$CONFIG_DIR"
  rm -f "$ENV_FILE.new"
  (
    umask 077
    {
      if [ -e "$ENV_FILE" ]; then
        awk -v name="$1" '
          { line = $0; sub(/^[ \t]+/, "", line) }
          index(line, name "=") == 1 { next }
          { sub(/^#[ \t]*/, "", line); sub(/[ \t\r]+$/, "", line) }
          line == name "=" { next }
          { print }' "$ENV_FILE" || exit 1
      fi
      printf '%s=%s\n' "$1" "$2"
    } > "$ENV_FILE.new"
  ) || die "could not write $ENV_FILE"
  mv -f "$ENV_FILE.new" "$ENV_FILE" || die "could not write $ENV_FILE"
}

# fetch URL OUTPUT [HEADER]: prints the HTTP status, 000 without an answer.
# URL and header go through file descriptors: both can hold a secret.
fetch() {
  local status
  rm -f "$2"
  status="$(curl -sL --proto '=https' --max-time 30 --max-filesize 16777216 \
    -H @<(printf '%s\n' "${3:-Accept: */*}") -K <(printf 'url = "%s"\n' "$1") \
    -o "$2" -w '%{http_code}' 2>/dev/null)" || status=000
  printf '%s' "$status"
}

# The check_* functions print one line about the value and return 0 if it
# works, 1 if it is wrong (not saved), 2 if that can't be told now (saved).
http_verdict() {
  case "$1" in
    200) return 0 ;;
    400|401|403|404) echo "$2 refused it (HTTP $1)"; return 1 ;;
    429) echo "$2 says too many requests; not verified"; return 2 ;;
    *) echo "$2 gave no usable answer (HTTP $1); not verified"; return 2 ;;
  esac
}

check_api_key_format() {
  [[ "$1" =~ ^[A-Za-z0-9_-]{16,128}$ ]] && return
  echo "that doesn't look like an API key (16 or more letters, digits, - or _)"
  return 1
}

check_FOOTBALL_DATA_ORG_API_KEY() {
  check_api_key_format "$1" || return
  local status
  status="$(fetch "https://api.football-data.org/v4/competitions/SA/standings" \
    "$work/reply" "X-Auth-Token: $1")"
  http_verdict "$status" football-data.org || return
  echo "works, Serie A table received"
}

check_HIGHLIGHTLY_API_KEY() {
  check_api_key_format "$1" || return
  local status
  status="$(fetch "https://soccer.highlightly.net/leagues?leagueName=Allsvenskan&countryCode=SE" \
    "$work/reply" "x-rapidapi-key: $1")"
  http_verdict "$status" Highlightly || return
  python3 -I - "$work/reply" "$ROOT/current/board.toml" <<'PY' || { echo "accepted, but the answer was not understood"; return 2; }
import json, re, sys
ids = [int(league["id"]) for league in json.load(open(sys.argv[1]))["data"]
       if league["name"].strip().lower() == "allsvenskan"]
try:
    found = re.search(r"^\s*highlightly_league_id\s*=\s*(\d+)", open(sys.argv[2]).read(), re.M)
except OSError:
    found = None
if not ids:
    print("key accepted, but Highlightly lists no Allsvenskan")
elif found and int(found[1]) not in ids:
    print(f"key accepted, but Allsvenskan is league {ids[0]} there and board.toml says {found[1]}:"
          " the table needs highlightly_league_id corrected in the repository")
else:
    print(f"works, Allsvenskan is league {ids[0]}")
PY
}

check_CALENDAR_ICAL_URL() {
  # Only characters that need no quoting in curl's config or the env file.
  if ! [[ "$1" =~ ^https://[A-Za-z0-9._~:/?\&=@%+,-]+$ ]]; then
    echo "that is not an https:// address"
    return 1
  fi
  local status events
  status="$(fetch "$1" "$work/reply")"
  http_verdict "$status" "the calendar server" || return
  if ! grep -q '^BEGIN:VCALENDAR' "$work/reply"; then
    echo 'that address is not an iCal feed; copy "Secret address in iCal format" from the calendar'"'"'s settings'
    return 1
  fi
  events="$(grep -c '^BEGIN:VEVENT' "$work/reply" || true)"
  echo "works, the calendar holds $events events"
}

# The sheet in the installed board.toml, used while none is set here.
release_ideas_sheet() {
  [ -e "$ROOT/current/board.toml" ] || return 0
  awk -F'"' '/^\[/ { ideas = ($0 ~ /^\[ideas\]/) } ideas && /^spreadsheet_id/ { print $2 }' \
    "$ROOT/current/board.toml"
}

check_IDEAS_SHEET_ID() {
  if ! [[ "$1" =~ ^[A-Za-z0-9_-]{20,}$ ]]; then
    echo "paste the sheet's address (https://docs.google.com/spreadsheets/d/...) or its id"
    return 1
  fi
  # The same requests as the dashboard: the tabs Idéer and Förhållanden.
  local url="https://docs.google.com/spreadsheets/d/$1/gviz/tq?tqx=out:csv&headers=1&sheet=" status tab
  for tab in Id%C3%A9er F%C3%B6rh%C3%A5llanden; do
    status="$(fetch "$url$tab" "$work/$tab")"
    # An unshared sheet answers with an error or with Google's sign-in page.
    if [[ "$status" =~ ^40[13]$ ]] || { [ "$status" = 200 ] && grep -qi '<html' "$work/$tab"; }; then
      echo 'not readable; in the sheet, choose Share > General access > "Anyone with the link", Viewer'
      return 1
    fi
    http_verdict "$status" "Google Sheets" || return
  done
  python3 -I - "$work/Id%C3%A9er" "$work/F%C3%B6rh%C3%A5llanden" <<'PY'
import csv, sys
def rows(path):
    with open(path, encoding="utf-8-sig", errors="replace", newline="") as file:
        return list(csv.reader(file))
# Google answers with the first tab when there is none by the name.
ideas, conditions = map(rows, sys.argv[1:])
header = [cell.strip().lower() for cell in ideas[0]] if ideas else []
title = next((i for i, name in enumerate(header) if name in ("idé", "ide", "idea")), None)
if title is None:
    print('the tab "Idéer" with a column "Idé" is missing')
    sys.exit(1)
count = sum(1 for row in ideas[1:] if len(row) > title and row[title].strip())
names = [row[0].strip().lower() for row in conditions if row]
if not count:
    print('the tab "Idéer" holds no ideas')
    sys.exit(1)
missing = "" if any(name.startswith("snö") for name in names) else \
    '; the tab "Förhållanden" is missing, so snow and ice ideas never show'
print(f"works, {count} ideas{missing}")
PY
}

check_REMOTE_CONTROL_TOKEN() {
  if ! [[ "$1" =~ ^[A-Za-z0-9._~+/=-]{16,}$ ]]; then
    echo "use 16 or more letters, digits or . _ ~ + / = -"
    return 1
  fi
  echo "looks fine"
}

setting_help() {
  case "$1" in
    FOOTBALL_DATA_ORG_API_KEY)
      echo "football-data.org key (Serie A). Free: https://www.football-data.org/client/register" ;;
    HIGHLIGHTLY_API_KEY)
      echo "Highlightly key (Allsvenskan). Free: https://highlightly.net/login" ;;
    CALENDAR_ICAL_URL)
      echo 'Google Calendar: Settings > the calendar > Integrate calendar > "Secret address in iCal format".' ;;
    IDEAS_SHEET_ID)
      echo 'Ideas sheet: its address in Google Sheets, shared as "Anyone with the link: Viewer".' ;;
    REMOTE_CONTROL_TOKEN)
      echo "Password for the control page on port 8080. Type \"new\" to have one made." ;;
  esac
}

# Returns 1 if the setting is left with a value known to be wrong.
configure_setting() {
  local name="$1" old value message verdict=0
  old="$(stored_setting "$name")"
  if [ "$name" = IDEAS_SHEET_ID ] && [ -z "$old" ]; then
    old="$(release_ideas_sheet)"
  fi
  echo
  setting_help "$name"
  read -rsp "$name (not shown; Enter $([ -n "$old" ] && echo "keeps the current one" || echo skips)): " value || true
  echo
  value="${value#"${value%%[![:space:]]*}"}"
  value="${value%"${value##*[![:space:]]}"}"
  value="${value#"$name="}"
  if [ "$name" = IDEAS_SHEET_ID ] && [[ "$value" =~ /spreadsheets/(u/[0-9]+/)?d/([A-Za-z0-9_-]+) ]]; then
    value="${BASH_REMATCH[2]}"
  fi
  if [ "$name" = REMOTE_CONTROL_TOKEN ] && [ "$value" = new ]; then
    value="$(python3 -I -c 'import secrets; print(secrets.token_hex(16))')"
    echo "  Made one. Show it with: grep $name $ENV_FILE"
  fi
  if [ -z "${value:-$old}" ]; then
    echo "  Not set."
    return
  fi
  message="$("check_$name" "${value:-$old}")" || verdict=$?
  if [ "$verdict" -eq 1 ]; then
    if [ -z "$value" ]; then
      echo "  CURRENT VALUE DOES NOT WORK: $message"
    else
      echo "  NOT SAVED: $message"
    fi
    return 1
  fi
  if [ -z "$value" ] || [ "$value" = "$old" ]; then
    echo "  Unchanged: $message"
    return
  fi
  store_setting "$name" "$value"
  settings_changed=1
  echo "  Saved: $message"
}

note_calendar_switched_off() {
  local board="$ROOT/current/board.toml"
  if [ -e "$board" ] && [ -n "$(stored_setting CALENDAR_ICAL_URL)" ] \
    && ! grep -q '^\[calendar\]' "$board"; then
    echo "Note: the installed release has the calendar panel switched off in board.toml."
  fi
}

if [ "${#settings[@]}" -gt 0 ]; then
  settings_changed=""
  failed=""
  for name in "${settings[@]}"; do
    configure_setting "$name" || failed=1
  done
  [ ! -e "$ENV_FILE" ] || chmod 600 "$ENV_FILE"
  echo
  note_calendar_switched_off
  if [ -n "$settings_changed" ]; then
    if systemctl --user try-restart pi-dashboard.service; then
      echo "Restarted the dashboard with the new settings."
    else
      echo "Restart the dashboard to use them: systemctl --user restart pi-dashboard"
    fi
  fi
  [ -z "$failed" ] || die "some settings are wrong, see above"
  exit 0
fi

# --- install -------------------------------------------------------------

# github_get URL ACCEPT OUTPUT: prints the HTTP status. The token goes through
# a file descriptor, never the command line, where other users could see it;
# curl drops it when GitHub redirects a download to its storage host.
github_get() {
  curl -sSL --proto '=https' -H "Accept: $2" \
    -H @<(printf 'Authorization: Bearer %s\n' "$token") \
    -o "$3" -w '%{http_code}' "$1"
}

if [ -n "$new_token" ] || [ ! -e "$TOKEN_FILE" ]; then
  echo "$REPO is private, so installing and updating need a read-only token."
  echo "Create one here, with \"Only select repositories\" set to $REPO:"
  echo "  $NEW_TOKEN_URL"
  read -rsp "Paste the token (not shown): " token || die "no token given"
  echo
else
  token="$(cat "$TOKEN_FILE")"
fi
# Only fine-grained tokens can be limited to reading one repository.
[[ "$token" =~ ^github_pat_[A-Za-z0-9_]+$ ]] \
  || die "not a fine-grained token (github_pat_...); re-run with --new-token"
status="$(github_get "$API" application/vnd.github+json "$work/repo.json")" \
  || die "could not reach GitHub"
case "$status" in
  200) ;;
  401) die "GitHub rejected the token: expired, revoked or mistyped; re-run with --new-token" ;;
  404) die "the token cannot read $REPO; re-run with --new-token and select that repository" ;;
  *) die "GitHub answered HTTP $status" ;;
esac
mkdir -p "$CONFIG_DIR"
rm -f "$TOKEN_FILE.new"
(umask 077 && printf '%s\n' "$token" > "$TOKEN_FILE.new")
mv -f "$TOKEN_FILE.new" "$TOKEN_FILE"

status="$(github_get "$release_url" application/vnd.github+json "$work/release.json")" \
  || die "could not reach GitHub"
case "$status" in
  200) ;;
  403) die "the token lacks the Contents: read permission; re-run with --new-token" ;;
  404) die "release ${tag_arg:-latest} not found; publish one with the Release workflow first" ;;
  *) die "GitHub answered HTTP $status for $release_url" ;;
esac

# Prints: tag, bundle URL, digest URL (the bundle's .sha256 by exact name).
release_lines="$(python3 -I -c '
import json, sys
release = json.load(open(sys.argv[1]))
assets = {a["name"]: a["url"] for a in release["assets"]}
bundle = next(name for name in assets if name.endswith(".tar.gz"))
print(release["tag_name"]); print(assets[bundle]); print(assets[bundle + ".sha256"])
' "$work/release.json")" || die "release has no bundle with a .sha256 digest"
mapfile -t release <<<"$release_lines"
tag="${release[0]}"; bundle_url="${release[1]}"; digest_url="${release[2]}"

[[ "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "unexpected release tag: $tag"
for url in "$bundle_url" "$digest_url"; do
  [[ "$url" =~ ^"$API"/releases/assets/[0-9]+$ ]] || die "refusing asset URL: $url"
done

echo "Installing ${tag}…"
download_asset() {
  local status
  status="$(github_get "$1" application/octet-stream "$2")" || die "download failed: $1"
  [ "$status" = 200 ] || die "download failed with HTTP $status: $1"
}
download_asset "$digest_url" "$work/bundle.sha256"
download_asset "$bundle_url" "$work/bundle.tar.gz"
expected="$(awk 'NR == 1 { print tolower($1) }' "$work/bundle.sha256")"
actual="$(sha256sum "$work/bundle.tar.gz" | awk '{ print $1 }')"
[[ "$expected" =~ ^[0-9a-f]{64}$ ]] || die "malformed digest file"
[ "$expected" = "$actual" ] || die "digest mismatch: expected $expected, got $actual"

mkdir -p "$ROOT/releases"
partial="$ROOT/releases/.${tag}.partial"
rm -rf "$partial" && mkdir -p "$partial"
tar --no-same-owner -xzf "$work/bundle.tar.gz" -C "$partial"
for required in dashboard-pi reconcile_power update_agent board.toml systemd; do
  [ -e "$partial/$required" ] || die "bundle is missing $required"
done
rm -rf "$ROOT/releases/$tag"
mv "$partial" "$ROOT/releases/$tag"
ln -sfn "releases/$tag" "$ROOT/.current.new"
mv -Tf "$ROOT/.current.new" "$ROOT/current"
# The update agent starts over from what `current` points at.
rm -f "$ROOT/update-state.json" "$ROOT/health.txt"

mkdir -p "$UNIT_DIR" "$AUTOSTART_DIR" "$CONFIG_DIR"
install -m 0644 "$ROOT/current/systemd/"* "$UNIT_DIR/"
install -m 0644 "$ROOT/current/autostart/pi-dashboard.desktop" "$AUTOSTART_DIR/"

if [ ! -e "$ENV_FILE" ]; then
  (umask 077 && cat > "$ENV_FILE" <<'ENV'
# Secrets for the Pi Dashboard; never commit these. One NAME=value per line.
# FOOTBALL_DATA_ORG_API_KEY=
# HIGHLIGHTLY_API_KEY=
# REMOTE_CONTROL_TOKEN=
# CALENDAR_ICAL_URL=
# IDEAS_SHEET_ID=
ENV
  )
  echo "Created $ENV_FILE; fill in the keys with: bash $ROOT/current/install.sh --configure"
fi
chmod 600 "$ENV_FILE"

# The collector lives outside releases/, so updates and rollbacks keep it.
install_collector() {
  if [ "$(uname -m)" != "aarch64" ]; then
    echo "Not an arm64 Pi: skipping the telemetry collector."
    return
  fi
  if [ "$(cat "$OTELCOL_DIR/VERSION" 2>/dev/null)" = "$OTELCOL_VERSION" ]; then
    return
  fi
  echo "Installing telemetry collector ${OTELCOL_VERSION}…"
  curl -fsSL --proto '=https' "$OTELCOL_URL" -o "$work/otelcol.tar.gz" \
    || die "could not download the telemetry collector"
  local actual
  actual="$(sha256sum "$work/otelcol.tar.gz" | awk '{ print $1 }')"
  [ "$actual" = "$OTELCOL_SHA256" ] \
    || die "telemetry collector digest mismatch: expected $OTELCOL_SHA256, got $actual"
  local partial="${OTELCOL_DIR}.partial"
  rm -rf "$partial" && mkdir -p "$partial"
  tar --no-same-owner -xzf "$work/otelcol.tar.gz" -C "$partial" otelcol-contrib
  echo "$OTELCOL_VERSION" > "$partial/VERSION"
  rm -rf "$OTELCOL_DIR"
  mv "$partial" "$OTELCOL_DIR"
}
install_collector

if [ ! -e "$CONFIG_DIR/telemetry.env" ]; then
  (umask 077 && cat > "$CONFIG_DIR/telemetry.env.example" <<'ENV'
# Telemetry to Observable; never commit this. Copy to telemetry.env, fill in,
# then: systemctl --user restart pi-dashboard-otelcol
# Only the collector reads this file; the dashboard never sees the key.
OBSERVABLE_OTLP_ENDPOINT=http://127.0.0.1:4318
OBSERVABLE_API_KEY=
ENV
  )
  echo "Telemetry is off until $CONFIG_DIR/telemetry.env exists (template: telemetry.env.example)."
else
  chmod 600 "$CONFIG_DIR/telemetry.env"
fi
if ! id -nG | tr ' ' '\n' | grep -qxE 'adm|systemd-journal'; then
  echo "Note: add $(id -un) to the adm group to read the logs and for kernel warnings in telemetry: sudo usermod -aG adm $(id -un)"
fi

systemctl --user daemon-reload
systemctl --user enable pi-dashboard.service pi-dashboard-power.timer pi-dashboard-update.timer \
  pi-dashboard-otelcol.service
systemctl --user start pi-dashboard-update.timer
systemctl --user restart pi-dashboard-otelcol.service
if [ -n "${WAYLAND_DISPLAY:-}" ]; then
  systemctl --user restart pi-dashboard.service
  systemctl --user start pi-dashboard-power.timer
else
  echo "No desktop session here; the dashboard starts at the next desktop login."
fi

echo "Installed ${tag} in $ROOT."
# Not `journalctl --user`: it needs a persistent journal, and Raspberry Pi OS
# keeps the journal in memory.
echo "Logs:    journalctl --user-unit pi-dashboard --user-unit pi-dashboard-update --user-unit pi-dashboard-otelcol -f"
echo "Updates: checked every 5 min; state in $ROOT/update-state.json"
