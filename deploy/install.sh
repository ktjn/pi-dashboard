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
set -euo pipefail

readonly REPO="ktjn/pi-dashboard"
readonly API="https://api.github.com/repos/${REPO}"
readonly NEW_TOKEN_URL="https://github.com/settings/personal-access-tokens/new?name=pi-dashboard-updates&target_name=${REPO%%/*}&expires_in=366&contents=read"
readonly ROOT="${HOME}/pi-dashboard"
readonly CONFIG_DIR="${HOME}/.config/pi-dashboard"
readonly TOKEN_FILE="${CONFIG_DIR}/github-token"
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
if [ "${1:-}" = "--new-token" ]; then new_token=1; shift; fi
tag_arg="${1:-}"
if [ -n "$tag_arg" ]; then
  [[ "$tag_arg" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "release tag must look like v1.2.3"
  release_url="${API}/releases/tags/${tag_arg}"
else
  release_url="${API}/releases/latest"
fi

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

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

if [ ! -e "$CONFIG_DIR/env" ]; then
  (umask 077 && cat > "$CONFIG_DIR/env" <<'ENV'
# Secrets for the Pi Dashboard; never commit these. One NAME=value per line.
# FOOTBALL_DATA_ORG_API_KEY=
# HIGHLIGHTLY_API_KEY=
# REMOTE_CONTROL_TOKEN=
# CALENDAR_ICAL_URL=
ENV
  )
  echo "Created $CONFIG_DIR/env; fill in the keys, then: systemctl --user restart pi-dashboard"
fi
chmod 600 "$CONFIG_DIR/env"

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
