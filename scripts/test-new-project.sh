#!/bin/sh
# Checks a project that depends on a release of sokkel, as
# scripts/new-project.sh makes it by default. It tags the last commit in a
# temporary clone as the release, and makes a project from there. Changes
# that are not committed are not in it.
#
#   scripts/test-new-project.sh
#
# scripts/test-template.sh builds and tests the project of a checkout. The
# code is the same in both, so nothing is compiled here.
set -eu

here=$(cd "$(dirname "$0")/.." && pwd -P)
work=$(mktemp -d "${TMPDIR:-/tmp}/sokkel-release.XXXXXX")
trap 'rm -rf "$work"' EXIT
trap 'exit 130' INT TERM

fail() {
    echo "$1" >&2
    exit 1
}

git clone -q --no-tags "file://$here" "$work/sokkel-rs"
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$work/sokkel-rs/Cargo.toml" | head -n 1)
git -C "$work/sokkel-rs" -c tag.gpgsign=false tag "v$version"

unset SOKKEL_PATH SOKKEL_VERSION
project="$work/a-project"
SOKKEL_URL="file://$work/sokkel-rs" "$work/sokkel-rs/scripts/new-project.sh" a-project "$project" >"$work/said"
grep -q "at $version\." "$work/said" || fail "The script does not say the version $version."

if grep -rnE '@SOKKEL_|sokkel:[a-z]+ [{}]|SOKKEL_TOKEN|app-name|app_name' "$project"; then
    fail "These lines are still those of the template."
fi
crates=$(grep -c "^sokkel-.* = { git = .*, tag = \"v$version\"" "$project/Cargo.toml")
[ "$crates" = "$(grep -c '^sokkel-' "$project/Cargo.toml")" ] || fail "A crate has no tag v$version in Cargo.toml."
grep -q "\"@winterop-com/sokkel-api\": \"$version\"" "$project/web/packages/api/package.json" ||
    fail "sokkel-api is not at $version in package.json."
(cd "$project" && cargo metadata --locked --format-version 1 >/dev/null) || fail "Cargo.lock is not current."

# Without a release, and at a release that is not there, the script stops.
if SOKKEL_VERSION=0.0.1 "$work/sokkel-rs/scripts/new-project.sh" b-project "$work/b-project" 2>/dev/null; then
    fail "The script made a project at a release that does not exist."
fi
[ ! -e "$work/b-project" ] || fail "The script left files of a project that it did not make."

echo "A new project depends on $version: $crates crates and sokkel-api."
