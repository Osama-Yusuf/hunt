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
if [ ! -e /etc/ssl/certs/ca-certificates.crt ]; then
  # the page's socket: what it is told about the plan limits, which come from the web
  python3 - "$(awk '/HttpOnly|127/ && NF >= 7 {print $6 "=" $7}' /tmp/x/jar | tail -1)" > /tmp/x/limits <<'P'
import re, socket, sys, time
s = socket.create_connection(("127.0.0.1", 4609)); s.settimeout(1)
s.sendall(("GET / HTTP/1.1\r\nHost: 127.0.0.1:4609\r\nOrigin: http://127.0.0.1:4609\r\nCookie: " + sys.argv[1] + "\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: AAAAAAAAAAAAAAAAAAAAAA==\r\n\r\n").encode())
got, end = b"", time.time() + 20
while time.time() < end and b"Claude Code" not in got[-9000:]:
    try: got += s.recv(65536)
    except socket.timeout: pass
print(got[:12], (re.findall(rb'"error":"[^"]*"', got) or [b"no error told"])[-1].decode())
P
  grep -q 'Install ca-certificates' /tmp/x/limits || { echo "without certificates: $(cat /tmp/x/limits)"; exit 1; }
  echo "ok: without certificates it says: $(cat /tmp/x/limits)"
fi
ask $base/ | grep -q '<title>' || { echo "no page"; exit 1; }
Y
  me "sh /tmp/x/use" || { cat /tmp/x/serve; fail "using it"; }
  pkill -u me -f ' serve$' || true
  grep -q huntCheck "$data/hunt-settings.json" || fail "the setting isn't in $data"
  ok "listed a port, kept a setting, ended a server, offered no update"
}
# a Hunt with its window and one without, both open while apt does <command>: neither ends or changes,
# whatever happens to the files under them
#   during <name> <what the installer on disk is afterwards: new|gone> <command...>
during() {
  case=$1 then=$2; shift 2
  rm -f /tmp/x/go /tmp/x/first /tmp/x/second
  cat > /tmp/x/both <<'Y'
/usr/bin/Hunt > /tmp/x/first 2>&1 & p=$!
until [ -e /tmp/x/go ]; do sleep 1; done
sleep 3
# opened again from the menu: the one that runs shows its window
if [ -x /usr/bin/Hunt ]; then timeout 20 /usr/bin/Hunt > /tmp/x/second 2>&1; echo "opened again: $?" >> /tmp/x/second; fi
sleep 3
import -window root "$1"
kill -0 $p && echo "still running" >> /tmp/x/first
kill $p
Y
  me "timeout -k 5 240 dbus-run-session -- xvfb-run -a -s '-screen 0 1440x900x24' sh /tmp/x/both $out/$case.png" & both=$!
  me "HUNT_PORT=4609 HUNT_RES=/usr/lib/Hunt /usr/bin/Hunt serve > /tmp/x/serve 2>&1" & serve=$!
  for _ in $(seq 60); do grep -q "the page is connected" /tmp/x/first 2> /dev/null && grep -q __auth /tmp/x/serve && break; sleep 1; done
  grep -q "the page is connected" /tmp/x/first || { cat /tmp/x/first; fail "$case: the page never connected"; }
  (cd /usr/lib/Hunt/public && find . -type f ! -name index.html | sed 's|^\./||') > /tmp/x/names
  installer=$(sha256sum < /usr/lib/Hunt/agent/migration/v2/install-agent.sh | cut -d' ' -f1)
  cat > /tmp/x/served <<'Y'
base=http://127.0.0.1:4609
[ -e /tmp/x/jar2 ] || curl -sS -o /dev/null -c /tmp/x/jar2 "$(grep -o 'http:.*__auth/.*' /tmp/x/serve)"
curl -sSf -b /tmp/x/jar2 $base/ | sha256sum
while read -r f; do echo "$f $(curl -sSf -b /tmp/x/jar2 "$base/$f" | sha256sum)"; done < /tmp/x/names
Y
  rm -f /tmp/x/jar2
  me "sh /tmp/x/served" > /tmp/x/before 2>&1
  if grep -q "curl:" /tmp/x/before; then head -5 /tmp/x/before; fail "$case: a page file isn't served"; fi
  data_before=$(sum)
  "$@" > /tmp/x/apt 2>&1 || { tail -20 /tmp/x/apt; fail "$case: apt failed"; }
  now=$(sha256sum < /usr/lib/Hunt/agent/migration/v2/install-agent.sh 2> /dev/null | cut -d' ' -f1 || true)
  if [ "$then" = gone ]; then [ ! -e /usr/lib/Hunt ] || fail "$case: the files are still there"; else [ "$now" != "$installer" ] || fail "$case: the installer is the same"; fi
  me "sh /tmp/x/served" > /tmp/x/after 2>&1
  cmp -s /tmp/x/before /tmp/x/after || { diff /tmp/x/before /tmp/x/after | head -5; fail "$case: it serves other files than it started with"; }
  # the command that sends the agent checks the download against the copy this Hunt came with
  me "curl -sS -b /tmp/x/jar2 -H 'Origin: http://127.0.0.1:4609' -H 'Content-Type: application/json' -d '{\"host\":\"$case.example\",\"scope\":{\"system\":true}}' http://127.0.0.1:4609/api/sources/machines/add" > /tmp/x/add
  grep -q "$installer" /tmp/x/add || { head -c 600 /tmp/x/add; fail "$case: the agent's installer isn't the one it came with"; }
  [ "$(sum)" = "$data_before" ] || fail "$case: the person's data changed"
  touch /tmp/x/go; wait $both || true
  pkill -u me -f ' serve$' || fail "$case: the one without a window ended"
  wait $serve || true
  grep -q "still running" /tmp/x/first || { cat /tmp/x/first; fail "$case: the window's Hunt ended"; }
  if [ "$then" = new ]; then grep -q "opened again: 0" /tmp/x/second || { cat /tmp/x/second; fail "$case: opening it again"; }; fi
  if grep -h -i panicked /tmp/x/first /tmp/x/serve; then fail "$case: it panicked"; fi
  ok "$case while running: both go on with the $(wc -l < /tmp/x/names) page files and the installer they started with, the data as it was"
}
sum() { (cd "$data" && sha256sum hunt-settings.json own-file); }

if [ "$kind" = deb ]; then
  # Debian and Ubuntu have a hunt of their own, a network tool: both live side by side
  apt-get install -y -qq --no-install-recommends hunt > /tmp/x/apt 2>&1 || { tail -20 /tmp/x/apt; fail "the system's own hunt doesn't install"; }
  theirs="$(dpkg-query -W -f '${Version}' hunt) $(sha256sum /usr/sbin/hunt)"
  both() {
    [ "$(dpkg-query -W -f '${Version}' hunt) $(sha256sum /usr/sbin/hunt)" = "$theirs" ] || fail "$1: the system's own hunt changed"
    dpkg -L hunt | sort > /tmp/x/theirs; dpkg -L "$name" | sort | comm -12 - /tmp/x/theirs | while read -r p; do [ -d "$p" ] || echo "$p"; done > /tmp/x/shared
    [ ! -s /tmp/x/shared ] || { cat /tmp/x/shared; fail "$1: both have that file"; }
    ok "$1: beside the system's own hunt ${theirs%% *}, no file in both"
  }
  name=$(dpkg-deb -f "$file" Package) new=$(dpkg-deb -f "$file" Version)
  dpkg-deb -R "$file" /tmp/old
  sed -i 's/^Version: .*/Version: 0.0.1/' /tmp/old/DEBIAN/control
  echo old > /tmp/old/usr/lib/Hunt/public/old.js
  for f in public/js/dashboard.js agent/migration/v2/install-agent.sh; do [ -e "/tmp/old/usr/lib/Hunt/$f" ] || fail "no $f in the package"; done
  echo '// old' >> /tmp/old/usr/lib/Hunt/public/js/dashboard.js
  echo '# old' >> /tmp/old/usr/lib/Hunt/agent/migration/v2/install-agent.sh
  dpkg-deb -b /tmp/old /tmp/old.deb > /dev/null
  apt-get install -y -qq --no-install-recommends /tmp/old.deb > /tmp/x/apt 2>&1 || { tail -20 /tmp/x/apt; fail "it doesn't install"; }
  ok "installed $name 0.0.1"
  both installed
  use /usr/bin/Hunt /usr/lib/Hunt
  echo mine > "$data/own-file"; chown me "$data/own-file"
  before=$(sum)
  during upgrade new apt-get install -y -qq --no-install-recommends "$file"
  [ "$(dpkg-query -W -f '${Version}' "$name")" = "$new" ] && [ ! -e /usr/lib/Hunt/public/old.js ] || fail "the upgrade left the old one"
  [ "$(sum)" = "$before" ] || fail "the upgrade changed the person's data"
  ok "upgraded to $new, the data as it was"
  both upgraded
  window /usr/bin/Hunt deb
  before=$(sum)
  apt-get purge -y -qq hunt > /dev/null 2>&1 # so that nothing of theirs is taken for ours
  [ -x /usr/bin/Hunt ] || fail "removing the system's own hunt took ours"
  during removal gone apt-get purge -y -qq "$name"
  left=$(find / -xdev \( -path /proc -o -path /sys -o -path /tmp -o -path "$out" -o -path /home/me \) -prune -o -iname '*hunt*' -print | grep -v -e "$file" -e '^/work' || true)
  [ -z "$left" ] || fail "removing it left $left"
  [ "$(sum)" = "$before" ] || fail "removing it changed the person's data"
  ok "removed, nothing left but the data"
else
  # what every desktop has and an AppImage therefore doesn't bring
  apt-get install -y -qq --no-install-recommends libgl1 libegl1 libgles2 libgbm1 fontconfig fonts-dejavu-core libharfbuzz0b libfribidi0 libgpg-error0 libcom-err2 libexpat1 libx11-6 libx11-xcb1 libstdc++6 > /dev/null 2>&1
  install -m 755 "$file" /usr/local/bin/Hunt.AppImage
  [ ! -e /dev/fuse ] || fail "this container has FUSE"
  me "timeout -k 5 20 xvfb-run -a /usr/local/bin/Hunt.AppImage" > /tmp/x/plain 2>&1 || true
  echo "without FUSE it says: $(head -c 600 /tmp/x/plain)"
  me "cd /tmp/x && /usr/local/bin/Hunt.AppImage --appimage-extract > /dev/null"
  # nor certificates here: Hunt runs, and says so where it needs the web
  [ ! -e /etc/ssl/certs/ca-certificates.crt ] || fail "this container has certificates"
  me 'mkdir -p ~/.claude; echo "{\"claudeAiOauth\":{\"accessToken\":\"made-up\"}}" > ~/.claude/.credentials.json'
  use "/usr/local/bin/Hunt.AppImage --appimage-extract-and-run" /tmp/x/squashfs-root/usr/lib/Hunt
  window "/usr/local/bin/Hunt.AppImage --appimage-extract-and-run" appimage
fi
