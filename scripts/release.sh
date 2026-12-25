#!/bin/sh
# Releases the version in crates/peekwire-app/Cargo.toml from this Mac: tests it, signs it, has Apple
# check it and puts it on GitHub. Installed copies of Peekwire find it there.
#
# Needs rune, rune-update-sign, cargo-about and gh, the "Developer ID Application" certificate in
# the keychain, and:
#   APPLE_NOTARY_PROFILE     the name that `xcrun notarytool store-credentials` saved the key under
#   UPDATE_SIGNING_KEY_FILE  the file with the seed that signs updates
# Usage: release.sh
set -eu

cd "$(dirname "$0")/.."
: "${APPLE_NOTARY_PROFILE:?}" "${UPDATE_SIGNING_KEY_FILE:?}"
export APPLE_NOTARY_PROFILE
repo=ihsanakbay/peekwire
identity="Developer ID Application"
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' crates/peekwire-app/Cargo.toml)
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT

if gh release view "v$version" --repo "$repo" > /dev/null 2>&1; then
  echo "$version is already released: raise the version in crates/peekwire-app/Cargo.toml." >&2
  exit 1
fi
awk -v title="## $version" '/^## /{on = $0 == title; next} on' CHANGELOG.md > "$out/notes.md"
grep -q '[^[:space:]]' "$out/notes.md" ||
  { echo "CHANGELOG.md does not say what is new in $version." >&2; exit 1; }
# The release points at a commit, so GitHub must have the one that is built here.
git fetch --quiet origin master
if [ -n "$(git status --porcelain)" ] || [ "$(git rev-parse HEAD)" != "$(git rev-parse origin/master)" ]; then
  echo "Commit and push everything to master first." >&2
  exit 1
fi

cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace

# The app only updates itself when it is made with these two.
PEEKWIRE_TEAM_ID=$(gh variable get PEEKWIRE_TEAM_ID --repo "$repo")
PEEKWIRE_UPDATE_KEY=$(gh variable get PEEKWIRE_UPDATE_KEY --repo "$repo")
export PEEKWIRE_TEAM_ID PEEKWIRE_UPDATE_KEY
scripts/make-licenses.sh "$out/licenses.html"
rune bundle --manifest-path crates/peekwire-app/Cargo.toml --format app,app-zip \
  --resource "$out/licenses.html" --sign-identity "$identity" --notarize -o "$out/bundle"
scripts/make-dmg.sh "$out/bundle/Peekwire.app" "$out/Peekwire-$version.dmg"
mv "$out"/bundle/*.app.zip "$out/Peekwire-$version.zip"
codesign --timestamp --sign "$identity" "$out/Peekwire-$version.dmg"
xcrun notarytool submit "$out/Peekwire-$version.dmg" --wait --keychain-profile "$APPLE_NOTARY_PROFILE"
xcrun stapler staple "$out/Peekwire-$version.dmg"

files=https://github.com/$repo/releases/download/v$version
# The sequence only has to grow from one release to the next.
rune-update-sign manifest --app peekwire --artifact desktop --channel stable \
  --version "$version" --sequence "$(date +%s)" --key-file "$UPDATE_SIGNING_KEY_FILE" \
  --target "darwin-aarch64=$out/Peekwire-$version.zip@$files/Peekwire-$version.zip" \
  --target "macos-arm64-dmg=$out/Peekwire-$version.dmg@$files/Peekwire-$version.dmg" \
  -o "$out/latest.json"
printf '\n%s\n' "To install Peekwire, open the .dmg and drag it to Applications. It updates itself." >> "$out/notes.md"
gh release create "v$version" --repo "$repo" --target "$(git rev-parse HEAD)" \
  --title "Peekwire $version" --notes-file "$out/notes.md" \
  "$out/Peekwire-$version.dmg" "$out/Peekwire-$version.zip" "$out/latest.json"
