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
SHA=$(shasum -a 256 "$tmp/hunt.dmg")
SHA=${SHA%% *}
gh repo clone https://github.com/Osama-Yusuf/homebrew-tap.git "$tmp/tap" -- -q --depth 1
cd "$tmp/tap"
sed -i '' -E "s/^  version \".*\"/  version \"$V\"/; s/^  sha256 \".*\"/  sha256 \"$SHA\"/" Casks/hunt.rb
# both lines must have changed: a version with another release's checksum breaks every install
grep -Fxq "  version \"$V\"" Casks/hunt.rb || { echo "cask version line not updated" >&2; exit 1; }
grep -Fxq "  sha256 \"$SHA\"" Casks/hunt.rb || { echo "cask sha256 line not updated" >&2; exit 1; }
if git diff --quiet; then echo "tap already at $V"; exit 0; fi
# the tap is public: commit with the GitHub noreply address, never the local one
id=$(gh api user -q '"\(.id)+\(.login)@users.noreply.github.com"')
GIT_AUTHOR_EMAIL=$id GIT_COMMITTER_EMAIL=$id git commit -qam "chore: update Hunt to $V"
git -c credential.helper= -c credential.helper='!gh auth git-credential' push -q
echo "tap updated to $V"
