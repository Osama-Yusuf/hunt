#!/bin/sh
# Release settings shared with installations made under the previous name.
previous_agent=devdock-agent

release_file() {
  current="$HOME/.config/hunt/$1"
  legacy="$HOME/.config/devdock/$1"
  if [ -f "$current" ] || [ ! -f "$legacy" ]; then echo "$current"; else echo "$legacy"; fi
}

release_identity() {
  ID=${HUNT_SIGN_IDENTITY-${DEVDOCK_SIGN_IDENTITY:-$(security find-identity -v -p codesigning | sed -n 's/.*"\(Developer ID Application: [^"]*\)".*/\1/p' | head -1)}}
  if [ -z "$ID" ] && security find-identity -p codesigning | grep -q '"Hunt Local Signing"'; then ID="Hunt Local Signing"; fi
  if [ -z "$ID" ] && security find-identity -p codesigning | grep -q '"DevDock Local Signing"'; then ID="DevDock Local Signing"; fi
  echo "$ID"
}

release_adhoc() {
  echo "${HUNT_ADHOC-${DEVDOCK_ADHOC:-}}"
}
