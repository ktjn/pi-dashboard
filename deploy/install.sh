#!/usr/bin/env bash
# Installs the Pi Dashboard from its latest GitHub release (or the release
# tag given as $1) and sets up the systemd user units that run it and keep
# it updated. Run on the Pi as the desktop user, not root. Re-running it
# re-installs the chosen release and refreshes the units.
#
#   curl -fsSLO https://raw.githubusercontent.com/ktjn/pi-dashboard/main/deploy/install.sh
#   less install.sh && bash install.sh            # latest release
#   bash install.sh v0.2.0                        # a specific release
set -euo pipefail

readonly REPO="ktjn/pi-dashboard"
readonly DOWNLOAD_PREFIX="https://github.com/${REPO}/releases/download/"
readonly ROOT="${HOME}/pi-dashboard"
readonly CONFIG_DIR="${HOME}/.config/pi-dashboard"
readonly UNIT_DIR="${HOME}/.config/systemd/user"
readonly AUTOSTART_DIR="${HOME}/.config/autostart"

die() { echo "install: $*" >&2; exit 1; }

[ "$(id -u)" -ne 0 ] || die "run as the desktop user, not root"
for cmd in curl tar sha256sum python3 systemctl; do
  command -v "$cmd" >/dev/null || die "missing required command: $cmd"
done

tag_arg="${1:-}"
if [ -n "$tag_arg" ]; then
  [[ "$tag_arg" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "release tag must look like v1.2.3"
  api="https://api.github.com/repos/${REPO}/releases/tags/${tag_arg}"
else
  api="https://api.github.com/repos/${REPO}/releases/latest"
fi

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

curl -fsSL --proto '=https' -H "Accept: application/vnd.github+json" "$api" -o "$work/release.json" \
  || die "could not read the release from GitHub ($api)"

# Prints: tag, bundle URL, digest URL (the bundle's .sha256 by exact name).
release_lines="$(python3 -I -c '
import json, sys
release = json.load(open(sys.argv[1]))
assets = {a["name"]: a["browser_download_url"] for a in release["assets"]}
bundle = next(name for name in assets if name.endswith(".tar.gz"))
print(release["tag_name"]); print(assets[bundle]); print(assets[bundle + ".sha256"])
' "$work/release.json")" || die "release has no bundle with a .sha256 digest"
mapfile -t release <<<"$release_lines"
tag="${release[0]}"; bundle_url="${release[1]}"; digest_url="${release[2]}"

[[ "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "unexpected release tag: $tag"
for url in "$bundle_url" "$digest_url"; do
  [[ "$url" == "$DOWNLOAD_PREFIX"* && "$url" != *..* ]] || die "refusing asset URL: $url"
done

echo "Installing ${tag}…"
curl -fsSL --proto '=https' "$digest_url" -o "$work/bundle.sha256"
curl -fsSL --proto '=https' "$bundle_url" -o "$work/bundle.tar.gz"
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

systemctl --user daemon-reload
systemctl --user enable pi-dashboard.service pi-dashboard-power.timer pi-dashboard-update.timer
systemctl --user start pi-dashboard-update.timer
if [ -n "${WAYLAND_DISPLAY:-}" ]; then
  systemctl --user restart pi-dashboard.service
  systemctl --user start pi-dashboard-power.timer
else
  echo "No desktop session here; the dashboard starts at the next desktop login."
fi

echo "Installed ${tag} in $ROOT."
echo "Logs:    journalctl --user -u pi-dashboard -u pi-dashboard-update -f"
echo "Updates: checked every 30 min; state in $ROOT/update-state.json"
