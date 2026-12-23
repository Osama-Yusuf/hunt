#!/bin/sh
# Points the Homebrew cask at the published release v<package.json version>.
# Run it after `gh release create`. Needs push access to Osama-Yusuf/homebrew-tap through gh.
set -eu
cd "$(dirname "$0")/.."
V=$(node -p "require('./package.json').version")
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
# hash what people will download, not the local build
curl -fsSL -o "$tmp/hunt.dmg" "https://github.com/Osama-Yusuf/hunt/releases/download/v$V/Hunt-$V-arm64.dmg"
SHA=$(shasum -a 256 "$tmp/hunt.dmg" | cut -d' ' -f1)
gh repo clone Osama-Yusuf/homebrew-tap "$tmp/tap" -- -q --depth 1
cd "$tmp/tap"
sed -i '' -E "s/^  version \".*\"/  version \"$V\"/; s/^  sha256 \".*\"/  sha256 \"$SHA\"/" Casks/hunt.rb
grep -q "version \"$V\"" Casks/hunt.rb && grep -q "sha256 \"$SHA\"" Casks/hunt.rb
if git diff --quiet; then echo "tap already at $V"; exit 0; fi
# the tap is public: commit with the GitHub noreply address, never the local one
id=$(gh api user -q '"\(.id)+\(.login)@users.noreply.github.com"')
git -c user.email="$id" commit -qam "chore: update Hunt to $V"
git push -q
echo "tap updated to $V"
