#!/bin/sh
# Collects the Linux and Windows beta of Hunt v<package.json version> into dist/desktop. GitHub builds and tries
# them from the commit checked out here, which must be pushed to main. It publishes nothing:
#   Hunt-<v>-windows-x64-setup.exe   Hunt-<v>-linux-{x86_64,arm64}.AppImage   hunt-desktop_<v>_{amd64,arm64}.deb
#   latest-desktop.json   what Hunt on Linux and Windows reads to say a newer version is out
# Upload everything in dist/desktop to the GitHub release v<v>, next to dist/app and dist/agent.
# Without it that release offers nothing to people on Linux and Windows.
set -eu
cd "$(dirname "$0")/.."
V=$(node -p "require('./package.json').version")
SHA=$(git rev-parse HEAD)
OUT=dist/desktop
git fetch -q origin main
[ "$SHA" = "$(git rev-parse origin/main)" ] && git diff --quiet HEAD || { echo "Check out main as it is on GitHub first"; exit 1; }

# the newest finished or running build of this very commit, else a new one
run_of() { gh run list --workflow "$1" --commit "$SHA" -L 20 --json databaseId,conclusion -q '[.[]|select(.conclusion=="" or .conclusion=="success")][0].databaseId // empty'; }
for w in packages.yml windows-installer.yml; do
  [ -n "$(run_of $w)" ] || gh workflow run "$w" --ref main
done
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
for w in packages.yml windows-installer.yml; do
  id=; for _ in 1 2 3 4 5 6 7 8 9 10 11 12; do id=$(run_of $w); [ -n "$id" ] && break; sleep 5; done
  [ -n "$id" ] || { echo "$w didn't start for $SHA"; exit 1; }
  echo "$w: run $id"
  gh run watch "$id" --exit-status --interval 30 > /dev/null || { echo "$w failed: gh run view $id"; exit 1; }
  gh run download "$id" -p 'hunt-*' -D "$tmp"
done

rm -rf "$OUT"; mkdir -p "$OUT"
one() { [ $# = 2 ] && [ -f "$1" ] || { echo "Expected one file for $2: $*"; exit 1; }; cp "$1" "$OUT/$2"; }
one "$tmp"/hunt-windows-unsigned/*_"$V"_*-setup.exe "Hunt-$V-windows-x64-setup.exe"
for a in x86_64:amd64 arm64:arm64; do
  d="$tmp/hunt-linux-${a%:*}"
  one "$d"/appimage/*_"$V"_*.AppImage "Hunt-$V-linux-${a%:*}.AppImage"
  one "$d"/deb/hunt-desktop_"$V"_"${a#*:}".deb "hunt-desktop_${V}_${a#*:}.deb"
done
printf '{ "version": "%s" }\n' "$V" > "$OUT/latest-desktop.json"
ls -lh "$OUT"
echo "v$V for Linux and Windows is in $OUT"
