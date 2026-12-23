#!/bin/sh
set -eu
target="$(uname -m)-apple-macos13.0"
swiftc -target "$target" -O native/hunt-key.swift -o native/hunt-key
codesign --force --sign - native/hunt-key
swiftc -target "$target" -O native/hunt-media.swift -o native/hunt-media
codesign --force --sign - native/hunt-media
bridge=build/LoginMigration.app
mkdir -p "$bridge/Contents/MacOS"
cp native/login-migration/Info.plist "$bridge/Contents/Info.plist"
swiftc -target "$target" -O native/login-migration/main.swift -o "$bridge/Contents/MacOS/login-migration"
codesign --force --sign - "$bridge"
