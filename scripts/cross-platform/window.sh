#!/bin/sh
# CI on Linux and Windows: open the app's window for 25 s on the runner's screen and take its picture.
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
"$bin" > "$HUNT_DATA/out.txt" 2>&1 &
app=$!
sleep 25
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
cat "$HUNT_DATA/out.txt"
kill "$app"
echo "The window stayed open"
