#!/bin/bash
# First step of release.yml: reads the version, and stops if it cannot be published.
set -euo pipefail
version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)"
echo "version=$version" >> "$GITHUB_OUTPUT"
[ "$PUBLISH" = true ] || exit 0

fail() { echo "::error::$1"; exit 1; }
[ "$GITHUB_REF" = refs/heads/main ] || fail "Releases are made from main, not from $GITHUB_REF"
grep -qF "New in $version" .github/release-notes.md || fail ".github/release-notes.md is not about $version yet"
tag="$(git ls-remote origin "refs/tags/v$version")" # on its own line, so that a failure stops the script
[ -z "$tag" ] || fail "v$version already exists. Raise the version in Cargo.toml"
