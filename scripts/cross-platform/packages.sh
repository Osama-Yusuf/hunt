#!/bin/sh
# CI on Linux: install the .deb and open it, then open the AppImage, and look at what each brings along.
#   sh scripts/cross-platform/packages.sh <bundle folder> <folder for the pictures>
set -eu
bundle=$1 out=$2
here=$(dirname "$0")
one() { [ $# = 1 ] && [ -f "$1" ] || { echo "Not one file: $*"; exit 1; }; echo "$1"; }
deb=$(one "$bundle"/deb/*.deb)
image=$(one "$bundle"/appimage/*.AppImage)
fail() { echo "$1"; exit 1; }

echo "== $deb"
dpkg-deb -I "$deb"
files=$(dpkg-deb -c "$deb")
echo "$files" | awk '{ print $3, $6 }' | grep -v '/public/' 
echo "$files" | grep -q 'public/index.html' || fail "The page isn't in it"
# the Mac's helpers, the updater's files and anything of the builder's own
if echo "$files" | grep -E 'hunt-key|hunt-media|\.sig$|latest\.json|/home/|settings\.json'; then fail "That doesn't belong in it"; fi
[ "$(dpkg-deb -f "$deb" Version)" = "$(node -p "require('./package.json').version")" ] || fail "Its version isn't package.json's"
sudo apt-get install -y "./$deb"
desktop-file-validate /usr/share/applications/Hunt.desktop
sh "$here/window.sh" /usr/bin/Hunt "$out/deb"
sudo apt-get remove -y "$(dpkg-deb -f "$deb" Package)"
[ ! -e /usr/bin/Hunt ] && [ ! -e /usr/lib/Hunt ] || fail "Removing it left files"

echo "== $image"
# what it starts gets this system's libraries, not its own: a tmux that notes its environment
seen=$(mktemp)
mkdir -p "$HOME/.local/bin"
[ ! -e "$HOME/.local/bin/tmux" ] || fail "There is a tmux in ~/.local/bin"
printf '#!/bin/sh\nenv > "%s"\nexit 1\n' "$seen" > "$HOME/.local/bin/tmux"
chmod +x "$HOME/.local/bin/tmux"
chmod +x "$image"
APPIMAGE_EXTRACT_AND_RUN=1 sh "$here/window.sh" "$(realpath "$image")" "$out/appimage"
rm "$HOME/.local/bin/tmux"
[ -s "$seen" ] || fail "Hunt didn't run tmux, so its environment wasn't seen"
if grep -vE '^(PATH|PWD|OLDPWD)=' "$seen" | grep -E '\.mount_|appimage|APPIMAGE|APPDIR|GTK_PATH|GDK_PIXBUF|LD_LIBRARY_PATH'; then fail "The AppImage's own environment reached a program it started"; fi
echo "Both packages work"
