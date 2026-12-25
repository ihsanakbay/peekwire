#!/bin/sh
# Writes the licenses of all packages in Peekwire to a page. Needs cargo-about.
# Usage: make-licenses.sh licenses.html
set -eu

log=$(mktemp)
trap 'rm -f "$log"' EXIT
app=$(dirname "$0")/../crates/peekwire-app
if ! cargo about generate --locked --fail --manifest-path "$app/Cargo.toml" --config "$app/about.toml" \
  --output-file "$1" "$app/about.hbs" 2> "$log"; then
  cat "$log" >&2
  exit 1
fi
cat "$log" >&2
# cargo-about only warns, and then leaves out whom the package belongs to.
if grep -q "failed to validate" "$log"; then
  echo "A license file has changed: update its checksum in about.toml." >&2
  exit 1
fi
