#!/bin/sh
# Keeps templates/sokkel-app honest: makes a project from it with
# scripts/new-project.sh, in a temporary directory, and runs that project's
# `make check` against the local Postgres, in a fresh database dropped
# afterwards. `make template-check` runs it.
#
#   scripts/test-template.sh [--rust-only]
#
# --rust-only runs the project's Rust checks alone (format, lint, docs,
# tests), for where the sokkel-ui packages cannot be read; otherwise the
# web packages are installed too, which needs NODE_AUTH_TOKEN or gh signed
# in, as `make web` does.
#
# The Postgres is the one DATABASE_URL names (this repository's, from
# `make db`, by default); the project's tests take turns with this
# repository's through the same lock. The build is kept in
# target/template (TEMPLATE_TARGET_DIR), so a second run builds only what
# changed: the first takes about five minutes, later ones under a minute.
set -eu

rust_only=false
case "${1:-}" in
--rust-only) rust_only=true ;;
"") ;;
*)
    echo "usage: scripts/test-template.sh [--rust-only]" >&2
    exit 2
    ;;
esac

here=$(cd "$(dirname "$0")/.." && pwd -P)
work=$(mktemp -d "${TMPDIR:-/tmp}/sokkel-template.XXXXXX")
server="${DATABASE_URL:-postgres://sokkel:sokkel@127.0.0.1:54331/sokkel}"
server="${server%/*}"
database="template_check_$$"

# Make or drop a database on the server, with Bun's Postgres client: no
# psql needed.
db() {
    bun -e '
        const [mode, url, name] = process.argv.slice(1)
        const sql = new (await import("bun")).SQL(url)
        await sql.unsafe(mode === "create" ? `create database ${name}` : `drop database if exists ${name} with (force)`)
        await sql.close()
    ' "$1" "$server/postgres" "$database"
}

cleanup() {
    db drop || echo "Could not drop the database $database." >&2
    rm -rf "$work"
}

started=$(date +%s)
db create
trap cleanup EXIT
trap 'exit 130' INT TERM

name=template-check
SOKKEL_PATH="$here" "$here/scripts/new-project.sh" "$name" "$work/$name" >/dev/null
cd "$work/$name"

export CARGO_TARGET_DIR="${TEMPLATE_TARGET_DIR:-$here/target/template}"
export DATABASE_URL="$server/$database"
export TESTS_LOCK="${TESTS_LOCK:-/tmp/sokkel-rs-tests.lock}"

# The project's own Postgres is not started: this one stands in for it.
if $rust_only; then
    make check-rust MAKE="make -o db"
else
    make web
    make check MAKE="make -o db"
fi

echo "The template's project passed its checks in $(($(date +%s) - started)) s."
