#!/bin/sh
# CI, as root in an empty container of one Ubuntu or Debian: install an older .deb, use it, upgrade, remove it,
# and open the AppImage without FUSE, which a container hasn't. A person's data must outlive all of it.
#   sh packages-try.sh deb|appimage <file> <folder for the pictures>
# The older one is this same package with a lower version and one more file: there is no real older one yet.
set -eu
[ -n "${CI:-}" ] || { echo "This installs and removes packages: only on a CI machine"; exit 1; }
kind=$1 file=$2 out=$3
export DEBIAN_FRONTEND=noninteractive LC_ALL=C.UTF-8
fail() { echo "MISS: $1"; exit 1; }
ok() { echo "ok: $1"; }
apt-get update -qq
apt-get install -y -qq --no-install-recommends xvfb xauth imagemagick curl python3 procps dbus > /dev/null 2>&1
useradd -m me
mkdir -p "$out" /tmp/x && chmod 777 "$out" /tmp/x
me() { su me -c "$1"; }
data=/home/me/.local/share/hunt

# the window opens and its page connects, with the person's own data folder
window() {
  me "timeout -k 5 45 dbus-run-session -- xvfb-run -a -s '-screen 0 1440x900x24' sh -c '$1 > /tmp/x/out 2>&1 & sleep 30; import -window root $out/$2.png; kill \$!'" || true
  grep -q "the page is connected" /tmp/x/out || { cat /tmp/x/out; fail "$2: the page never connected"; }
  ok "$2: the window opened and its page connected"
}

# looks at a port, changes a setting, ends the server
use() {
  me "python3 -m http.server 45871 --bind 127.0.0.1 > /dev/null 2>&1 & HUNT_PORT=4609 HUNT_RES=$2 $1 serve > /tmp/x/serve 2>&1 & sleep 8"
  cat > /tmp/x/use <<'Y'
base=http://127.0.0.1:4609
ask() { curl -sS -b /tmp/x/jar -H "Origin: $base" -H 'Content-Type: application/json' "$@"; }
curl -sS -o /dev/null -c /tmp/x/jar "$(grep -o 'http:.*__auth/.*' /tmp/x/serve)"
pid=$(pgrep -f 'http.server 45871' | head -1)
ask $base/api/ports | grep -q 45871 || { echo "the port isn't listed"; exit 1; }
ask -X PUT -d '{"huntCheck":"kept"}' $base/api/settings > /dev/null
code=$(ask -o /tmp/x/killed -w '%{http_code}' -X POST -d '{}' $base/api/kill/$pid)
sleep 2
if pgrep -f 'http.server 45871' > /dev/null; then echo "it didn't end the server: $code $(cat /tmp/x/killed)"; exit 1; fi
# no Mac update for Linux
code=$(ask -o /tmp/x/update -w '%{http_code}' $base/api/update)
echo "asked for an update: $code $(cat /tmp/x/update)"
if grep -q '"available":true' /tmp/x/update; then exit 1; fi
code=$(ask -o /tmp/x/update -w '%{http_code}' -X POST -d '{}' $base/api/update/install)
echo "told to install one: $code $(cat /tmp/x/update)"
[ "$code" != 200 ] || exit 1
ask $base/ | grep -q '<title>' || { echo "no page"; exit 1; }
Y
  me "sh /tmp/x/use" || { cat /tmp/x/serve; fail "using it"; }
  pkill -u me -f ' serve$' || true
  grep -q huntCheck "$data/hunt-settings.json" || fail "the setting isn't in $data"
  ok "listed a port, kept a setting, ended a server, offered no update"
}
sum() { (cd "$data" && sha256sum hunt-settings.json own-file); }

if [ "$kind" = deb ]; then
  name=$(dpkg-deb -f "$file" Package) new=$(dpkg-deb -f "$file" Version)
  dpkg-deb -R "$file" /tmp/old
  sed -i 's/^Version: .*/Version: 0.0.1/' /tmp/old/DEBIAN/control
  echo old > /tmp/old/usr/lib/Hunt/public/old.js
  dpkg-deb -b /tmp/old /tmp/old.deb > /dev/null
  apt-get install -y -qq --no-install-recommends /tmp/old.deb > /tmp/x/apt 2>&1 || { tail -20 /tmp/x/apt; fail "it doesn't install"; }
  ok "installed $name 0.0.1"
  use /usr/bin/Hunt /usr/lib/Hunt
  echo mine > "$data/own-file"; chown me "$data/own-file"
  before=$(sum)
  apt-get install -y -qq --no-install-recommends "$file" > /tmp/x/apt 2>&1 || { tail -20 /tmp/x/apt; fail "it doesn't upgrade"; }
  [ "$(dpkg-query -W -f '${Version}' "$name")" = "$new" ] && [ ! -e /usr/lib/Hunt/public/old.js ] || fail "the upgrade left the old one"
  [ "$(sum)" = "$before" ] || fail "the upgrade changed the person's data"
  ok "upgraded to $new, the data as it was"
  window /usr/bin/Hunt deb
  before=$(sum)
  apt-get purge -y -qq "$name" > /dev/null 2>&1
  left=$(find / -xdev \( -path /proc -o -path /sys -o -path /tmp -o -path "$out" -o -path /home/me \) -prune -o -iname '*hunt*' -print | grep -v -e "$file" -e '^/work' || true)
  [ -z "$left" ] || fail "removing it left $left"
  [ "$(sum)" = "$before" ] || fail "removing it changed the person's data"
  ok "removed, nothing left but the data"
else
  # what every desktop has and an AppImage therefore doesn't bring
  apt-get install -y -qq --no-install-recommends libgl1 libegl1 libgles2 libgbm1 fontconfig fonts-dejavu-core libharfbuzz0b libfribidi0 libgpg-error0 libcom-err2 libexpat1 libx11-6 libx11-xcb1 libstdc++6 ca-certificates > /dev/null 2>&1
  install -m 755 "$file" /usr/local/bin/Hunt.AppImage
  [ ! -e /dev/fuse ] || fail "this container has FUSE"
  me "timeout -k 5 20 xvfb-run -a /usr/local/bin/Hunt.AppImage" > /tmp/x/plain 2>&1 || true
  echo "without FUSE it says: $(head -c 600 /tmp/x/plain)"
  me "cd /tmp/x && /usr/local/bin/Hunt.AppImage --appimage-extract > /dev/null"
  use "/usr/local/bin/Hunt.AppImage --appimage-extract-and-run" /tmp/x/squashfs-root/usr/lib/Hunt
  window "/usr/local/bin/Hunt.AppImage --appimage-extract-and-run" appimage
fi
