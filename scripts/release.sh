#!/bin/sh
# Builds Hunt v<package.json version> for Apple silicon into dist/app:
#   Hunt-<v>-arm64.dmg          what people download
#   Hunt-<v>-arm64.app.tar.gz   what the in-app updater downloads, and its .sig
#   latest.json                    what the updater checks: releases/latest/download/latest.json
# Upload everything in dist/app (and dist/agent, see agent/release.sh) to the GitHub release v<v>.
#
# Needs the updater key (~/.config/hunt/updater.key, or $TAURI_SIGNING_PRIVATE_KEY): without
# it no installed Hunt would accept the update. Keep it off GitHub and backed up.
# Signing: HUNT_SIGN_IDENTITY, else this Mac's "Developer ID Application" certificate, else the
# self-made "Hunt Local Signing" one (back it up: Keychain Access, export as .p12; losing it resets
# every user's permissions). A stable identity keeps Automation and the login item across updates;
# ad-hoc signing ties them to one build. Local Network may still ask again after an update: macOS
# tracks that one per build (unverified). HUNT_ADHOC=1 builds unsigned on purpose. With a Developer ID,
# set APPLE_API_KEY, APPLE_API_ISSUER and APPLE_API_KEY_PATH (or APPLE_ID, APPLE_PASSWORD and
# APPLE_TEAM_ID), here or in ~/.config/hunt/notary.env: Tauri notarizes and staples the app,
# so the updater's copy is stapled too, and this script does the same for the dmg.
set -eu
cd "$(dirname "$0")/.."
release_file() {
  current="$HOME/.config/hunt/$1"
  legacy="$HOME/.config/devdock/$1"
  if [ -f "$current" ] || [ ! -f "$legacy" ]; then echo "$current"; else echo "$legacy"; fi
}
N=$(release_file notary.env); [ -f "$N" ] && . "$N"
V=$(node -p "require('./package.json').version")
OUT=dist/app
T=src-tauri/target/release/bundle

KEY=${TAURI_SIGNING_PRIVATE_KEY:-$(cat "$(release_file updater.key)")}
export TAURI_SIGNING_PRIVATE_KEY="$KEY" TAURI_SIGNING_PRIVATE_KEY_PASSWORD="${TAURI_SIGNING_PRIVATE_KEY_PASSWORD:-}"
ID=${HUNT_SIGN_IDENTITY-${DEVDOCK_SIGN_IDENTITY:-$(security find-identity -v -p codesigning | sed -n 's/.*"\(Developer ID Application: [^"]*\)".*/\1/p' | head -1)}}
if [ -z "$ID" ] && security find-identity -p codesigning | grep -q '"Hunt Local Signing"'; then ID="Hunt Local Signing"; fi
if [ -z "$ID" ] && security find-identity -p codesigning | grep -q '"DevDock Local Signing"'; then ID="DevDock Local Signing"; fi
[ -n "$ID" ] || [ "${HUNT_ADHOC-${DEVDOCK_ADHOC:-}}" = 1 ] || { echo "No signing identity: users would lose Hunt's permissions on this update. Unlock the keychain, or set HUNT_ADHOC=1"; exit 1; }
# a Developer ID (by name or hash) must be notarized, so check the credentials before a long build
DEVID=; [ -n "$ID" ] && security find-identity -v -p codesigning | grep -F "$ID" | grep -q '"Developer ID Application' && DEVID=1
if [ -n "$DEVID" ] && ! { [ -n "${APPLE_API_KEY:-}" ] && [ -n "${APPLE_API_ISSUER:-}" ] && [ -n "${APPLE_API_KEY_PATH:-}" ]; } \
   && ! { [ -n "${APPLE_ID:-}" ] && [ -n "${APPLE_PASSWORD:-}" ] && [ -n "${APPLE_TEAM_ID:-}" ]; }; then
  echo "Developer ID found but no notarization credentials: set APPLE_API_KEY, APPLE_API_ISSUER and APPLE_API_KEY_PATH"; exit 1
fi

npm run -s build:prep
if [ -n "$ID" ]; then
  export APPLE_SIGNING_IDENTITY="$ID"
  # Tauri signs the app and its main binary but not this helper in Resources; notarization needs it signed too
  if [ -n "$DEVID" ]; then TS=--timestamp; else TS=--timestamp=none; fi # Apple timestamps only its own certificates
  codesign --force --options runtime "$TS" -s "$ID" native/hunt-key
  codesign --force --options runtime "$TS" -s "$ID" build/LoginMigration.app
fi
[ "$(uname -m)" = arm64 ] || { echo "Build on Apple silicon: the release is arm64"; exit 1; }
(cd src-tauri && cargo tauri build --bundles app,dmg)

rm -rf "$OUT"; mkdir -p "$OUT"
# Tauri names build outputs after productName. Keep the published download names stable.
DMG="$OUT/Hunt-$V-arm64.dmg"
# Edit a writable copy of the Tauri layout, then seal the finished volume.
(
  stage=$(mktemp -d)
  mount="$stage/volume"
  mkdir "$mount"
  mounted=
  cleanup() {
    if [ -n "$mounted" ]; then hdiutil detach "$mount" || return 1; fi
    rm -f "$stage/layout.dmg"
    if [ -d "$mount" ]; then rmdir "$mount"; fi
    rmdir "$stage"
  }
  trap cleanup EXIT
  trap 'exit 1' HUP INT TERM
  hdiutil convert "$T/dmg/Hunt_${V}_aarch64.dmg" -format UDRW -o "$stage/layout.dmg"
  hdiutil attach "$stage/layout.dmg" -readwrite -nobrowse -noautoopen -mountpoint "$mount"
  mounted=1
  cp src-tauri/icons/icon.icns "$mount/.VolumeIcon.icns"
  SetFile -a C "$mount"
  hdiutil detach "$mount"
  mounted=
  hdiutil convert "$stage/layout.dmg" -format UDZO -o "$DMG"
  mkdir -p "$mount"
  hdiutil attach "$DMG" -readonly -nobrowse -noautoopen -mountpoint "$mount"
  mounted=1
  cmp src-tauri/icons/icon.icns "$mount/.VolumeIcon.icns"
  [ "$(GetFileInfo -aC "$mount")" = 1 ]
  hdiutil detach "$mount"
  mounted=
)
if [ -n "$ID" ]; then
  codesign --force "$TS" -s "$ID" "$DMG"
  codesign --verify "$DMG"
fi
cp "$T/macos/Hunt.app.tar.gz" "$OUT/Hunt-$V-arm64.app.tar.gz"
cp "$T/macos/Hunt.app.tar.gz.sig" "$OUT/Hunt-$V-arm64.app.tar.gz.sig"

if [ -n "$DEVID" ]; then
  if [ -n "${APPLE_API_KEY:-}" ]; then set -- --key "$APPLE_API_KEY_PATH" --key-id "$APPLE_API_KEY" --issuer "$APPLE_API_ISSUER"
  else set -- --apple-id "$APPLE_ID" --password "$APPLE_PASSWORD" --team-id "$APPLE_TEAM_ID"; fi
  xcrun notarytool submit "$DMG" "$@" --wait
  xcrun stapler staple "$DMG"
fi

# notes: the release's text, filled in on GitHub; the app shows a link to it
node -e '
const fs = require("fs"), [V, out] = process.argv.slice(1);
const name = `Hunt-${V}-arm64.app.tar.gz`;
fs.writeFileSync(`${out}/latest.json`, JSON.stringify({
  version: V, pub_date: new Date().toISOString(), notes: "",
  platforms: { "darwin-aarch64": {
    signature: fs.readFileSync(`${out}/${name}.sig`, "utf8").trim(),
    url: `https://github.com/Osama-Yusuf/hunt/releases/download/v${V}/${name}`,
  } },
}, null, 2));
' "$V" "$OUT"
ls -lh "$OUT"
echo "v$V ready in $OUT"
