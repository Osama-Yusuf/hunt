#!/bin/sh
# CI on Linux: look at what the .deb and the AppImage bring along, and open the AppImage as someone does who has FUSE.
# packages-try.sh then installs and uses both on the systems Hunt is for.
#   sh scripts/cross-platform/packages.sh <bundle folder>
set -eu
one() { [ $# = 1 ] && [ -f "$1" ] || { echo "Not one file: $*"; exit 1; }; realpath "$1"; }
deb=$(one "$1"/deb/*.deb)
image=$(one "$1"/appimage/*.AppImage)
fail() { echo "$1"; exit 1; }
tmp=$(mktemp -d)

ls -l "$deb" "$image"
dpkg-deb -I "$deb"
[ "$(dpkg-deb -f "$deb" Package)" = hunt-desktop ] || fail "Its name isn't hunt-desktop: hunt is another program's package in Debian and Ubuntu"
[ "$(dpkg-deb -f "$deb" Version)" = "$(node -p "require('./package.json').version")" ] || fail "Its version isn't package.json's"
dpkg-deb -x "$deb" "$tmp/deb"
desktop-file-validate "$tmp/deb/usr/share/applications/Hunt.desktop"
grep -qx "Name=Hunt" "$tmp/deb/usr/share/applications/Hunt.desktop" || fail "The menu wouldn't say Hunt"
chmod +x "$image"
(cd "$tmp" && "$image" --appimage-extract >/dev/null)

# both carry what tauri.conf.json lists, less what tauri.linux.conf.json takes out, and nothing else. Tauri adds a part for GStreamer to the .deb
# shellcheck disable=SC2016 # that's JavaScript
node -e '
  const { readFileSync: read, readdirSync, statSync } = require("fs"), { join } = require("path");
  const of = f => JSON.parse(read(`src-tauri/${f}`)).bundle.resources, files = {};
  const all = d => readdirSync(d).flatMap(n => statSync(join(d, n)).isDirectory() ? all(join(d, n)).map(x => join(n, x)) : n);
  for (const [from, to] of Object.entries({ ...of("tauri.conf.json"), ...of("tauri.linux.conf.json") })) {
    if (to === null) continue;
    for (const f of from.endsWith("/") ? all(join("src-tauri", from)).map(x => join(to, x)) : [to]) files[f] = 1;
  }
  console.log(Object.keys(files).join("\n"));' | LC_ALL=C sort > "$tmp/want"
for at in deb squashfs-root; do
  (cd "$tmp/$at/usr/lib/Hunt" && find . -type f | sed 's|^\./||' | grep -v '^gstreamer-1.0/libgsttauriasset.so$' | LC_ALL=C sort) > "$tmp/have"
  diff "$tmp/want" "$tmp/have" || fail "$at: the resources (>) aren't the ones listed (<)"
  echo "$at: $(wc -l < "$tmp/have") resources, as listed"
done
find "$tmp/deb" -type f | sed "s|^$tmp/deb||" | grep -v '^/usr/lib/Hunt/public/'
if find "$tmp/deb" "$tmp/squashfs-root" | sed "s|^$tmp||" | grep -E '\.sig$|latest\.json|\.dylib$|\.app(/|$)|/home/'; then fail "That doesn't belong in it"; fi

# with FUSE. What it starts gets this system's libraries, not its own: a tmux that notes its environment
[ -e /dev/fuse ] || fail "This machine has no FUSE"
mkdir -p "$HOME/.local/bin"
[ ! -e "$HOME/.local/bin/tmux" ] || fail "There is a tmux in ~/.local/bin"
printf '#!/bin/sh\nenv > "%s"\nexit 1\n' "$tmp/seen" > "$HOME/.local/bin/tmux"
chmod +x "$HOME/.local/bin/tmux"
HUNT_DATA="$tmp" timeout -k 5 40 xvfb-run -a "$image" > "$tmp/out" 2>&1 || true
rm "$HOME/.local/bin/tmux"
cat "$tmp/out"
grep -q "the page is connected" "$tmp/out" || fail "The AppImage's page never connected"
[ -s "$tmp/seen" ] || fail "Hunt didn't run tmux, so its environment wasn't seen"
grep '^PATH=' "$tmp/seen"
if grep -vE '^(PWD|OLDPWD)=' "$tmp/seen" | grep -E '\.mount_|appimage|APPIMAGE|APPDIR|GTK_PATH|GDK_PIXBUF|LD_LIBRARY_PATH|PYTHONDONTWRITEBYTECODE'; then fail "The AppImage's own environment reached a program it started"; fi
echo "Both hold what they should, and the AppImage opens"
