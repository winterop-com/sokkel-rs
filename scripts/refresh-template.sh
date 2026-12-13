#!/bin/sh
# Write the template's generated files again: the example settings files,
# the OpenAPI document and the web app's types, and the lock files. It
# makes a project from the template, has it write them, and copies them
# back with its name turned into the placeholders.
#
#   scripts/refresh-template.sh
#
# Run it after changing the template's settings or routes, or when the
# sokkel crates change what they generate; scripts/test-template.sh says
# when the files are behind. Needs cargo, bun and a token for GitHub
# Packages (NODE_AUTH_TOKEN, or gh signed in), as `make web` does.
set -eu

here=$(cd "$(dirname "$0")/.." && pwd -P)
project="$here/templates/sokkel-app/project"
# Made inside this checkout, so the paths to the sokkel crates and to
# @winterop-com/sokkel-api come out relative, as they do for a project made
# beside it, and can be turned back into their placeholders.
mkdir -p "$here/target"
work=$(mktemp -d "$here/target/template-refresh.XXXXXX")
trap 'rm -rf "$work"' EXIT

# A name no file of the template says otherwise, so turning it back is exact.
name=zz-template
SOKKEL_PATH="$here" "$here/scripts/new-project.sh" "$name" "$work/$name" >/dev/null
cd "$work/$name"
export CARGO_TARGET_DIR="${TEMPLATE_TARGET_DIR:-$here/target/template}"

echo "Building the server..."
cargo build -q -p "$name-server" --bin "$name"
bin="$CARGO_TARGET_DIR/debug/$name"
"$bin" config template toml >"$name.example.toml"
"$bin" config template yaml >"$name.example.yaml"
"$bin" config template env >.env.example
"$bin" openapi >web/packages/api/openapi.json

echo "Installing the web packages..."
(cd web && NODE_AUTH_TOKEN="${NODE_AUTH_TOKEN:-$(gh auth token)}" bun install --silent && bun run --silent api)

# Where the generated project reads @winterop-com/sokkel-api: as its
# package.json says, and as bun's lock file writes it from web/.
api_path=$(sed -n 's|.*"@winterop-com/sokkel-api": "file:\([^"]*\)".*|\1|p' web/packages/api/package.json)
api_from_web=$(sed -n 's|.*"@winterop-com/sokkel-api@file:\([^"]*\)".*|\1|p' web/bun.lock | head -n 1)
[ -n "$api_path" ] && [ -n "$api_from_web" ] || {
    echo "Did not find where the lock file reads @winterop-com/sokkel-api." >&2
    exit 1
}

back() {
    LC_ALL=C sed \
        -e "s|$api_path|@SOKKEL_API@|g" \
        -e "s|$api_from_web|@SOKKEL_API_FROM_WEB@|g" \
        -e 's|Zz Template|App Name|g' \
        -e 's|ZZ_TEMPLATE|APP_NAME|g' \
        -e 's|zz_template|app_name|g' \
        -e 's|zz-template|app-name|g' \
        "$1" >"$project/$2"
    echo "  $2"
}
echo "Written in templates/sokkel-app/project:"
back "$name.example.toml" app-name.example.toml
back "$name.example.yaml" app-name.example.yaml
back .env.example .env.example
back Cargo.lock Cargo.lock
back web/bun.lock web/bun.lock
back web/packages/api/openapi.json web/packages/api/openapi.json
back web/packages/api/src/schema.d.ts web/packages/api/src/schema.d.ts
