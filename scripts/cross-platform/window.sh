#!/bin/sh
# CI on Linux and Windows: open the app's window on the runner's screen, wait until the page
# in it has its socket to Hunt, and take its picture. An error dialog or a blank page never connects.
#   sh scripts/cross-platform/window.sh <hunt binary> <folder for the picture>
set -eu
bin=$1 out=$2
mkdir -p "$out"
HUNT_DATA=$(mktemp -d)
export HUNT_DATA HUNT_PORT=4604
printf '{"onboarded":true}' > "$HUNT_DATA/hunt-settings.json"

if [ "$(uname)" = Linux ]; then
  Xvfb :97 -screen 0 1440x900x24 >/dev/null 2>&1 &
  screen=$!
  trap 'kill $screen' EXIT
  export DISPLAY=:97
  sleep 2
fi
echo "<!-- beside the program -->" >> "$(dirname "$bin")/views/lock.html" # the build's copy, to tell it from the repo's
"$bin" > "$HUNT_DATA/out.txt" 2>&1 &
app=$!
connected=
for _ in $(seq 60); do
  if grep -q "the page is connected" "$HUNT_DATA/out.txt"; then connected=1; break; fi
  sleep 1
done
sleep 5 # first scans
if [ "$(uname)" = Linux ]; then
  import -window root "$out/window.png"
else
  HUNT_SHOT=$(cygpath -w "$out")\\window.png powershell -NoProfile -Command '
    Add-Type -AssemblyName System.Windows.Forms, System.Drawing
    $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $i = New-Object System.Drawing.Bitmap $b.Width, $b.Height
    [System.Drawing.Graphics]::FromImage($i).CopyFromScreen(0, 0, 0, 0, $i.Size)
    $i.Save($env:HUNT_SHOT)
    Get-Process hunt | Format-Table Id, MainWindowTitle, Responding'
fi
if ! kill -0 "$app" 2>/dev/null; then echo "Hunt ended by itself:"; cat "$HUNT_DATA/out.txt"; exit 1; fi
if [ -z "$connected" ]; then cat "$HUNT_DATA/out.txt"; kill "$app"; echo "The page in the window never connected"; exit 1; fi
own=$(curl -fsS "http://127.0.0.1:$HUNT_PORT/lock" | grep -c "beside the program" || true)
if [ "$(uname)" = Linux ]; then kill "$app"; else
  ok=1
  powershell -NoProfile -ExecutionPolicy Bypass -File scripts/cross-platform/tray.ps1 -Port "$HUNT_PORT" || ok=
  kill "$app" 2>/dev/null || true
fi
cat "$HUNT_DATA/out.txt"
if [ "${ok-1}" != 1 ]; then echo "The tray icon doesn't do what it should"; exit 1; fi
if [ "$own" != 1 ]; then echo "The window serves other files than those beside the program"; exit 1; fi
echo "The window serves the files beside the program"
echo "The window opened and its page connected"
