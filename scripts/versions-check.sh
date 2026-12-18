#!/bin/sh
# Fails unless every crate and @winterop-com/sokkel-api carry the workspace's
# version, the release's (CLAUDE.md, "One version for everything").
#
#   scripts/versions-check.sh
set -eu
cd "$(dirname "$0")/.."

want=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
if [ -z "$want" ]; then
	echo "Cargo.toml's [workspace.package] has no version" >&2
	exit 1
fi

status=0
for manifest in crates/*/Cargo.toml; do
	if ! grep -q '^version.workspace = true$' "$manifest"; then
		echo "$manifest has a version of its own: use version.workspace = true" >&2
		status=1
	fi
done

api=$(sed -n 's/^ *"version": "\(.*\)",$/\1/p' web/packages/sokkel-api/package.json | head -n 1)
if [ "$api" != "$want" ]; then
	echo "web/packages/sokkel-api/package.json is at $api, the crates at $want" >&2
	status=1
fi

[ "$status" -eq 0 ] && echo "every crate and sokkel-api at $want"
exit "$status"
