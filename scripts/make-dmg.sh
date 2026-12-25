#!/bin/sh
# Packs an app into a disk image with a link to Applications beside it, to drag the app there.
# Usage: make-dmg.sh Peekwire.app Peekwire.dmg
set -eu

contents=$(mktemp -d)
trap 'rm -rf "$contents"' EXIT
ditto "$1" "$contents/$(basename "$1")"
ln -s /Applications "$contents/Applications"
hdiutil create -volname "$(basename "$1" .app)" -srcfolder "$contents" -format UDZO -ov "$2"
