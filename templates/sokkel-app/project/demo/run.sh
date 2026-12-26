#!/usr/bin/env bash
# The demo, in a database of its own (app_name_demo on the server
# DATABASE_URL names), so nobody's own data is touched. `make demo` runs it:
# it migrates the database (making it the first time), serves it, starts
# the web app, makes a demo account with a note when there is none, and
# says what to open; Ctrl-C stops everything it started.
#
# DEMO_API_PORT and DEMO_WEB_PORT move it off 8080 and 5173.
#
# Needs Postgres (`make db`). Written for the bash macOS ships (3.2).
set -euo pipefail

cd "$(dirname "$0")/.."

base="${DATABASE_URL:-postgres://app_name:app_name@127.0.0.1:54330/app_name}"
export DATABASE_URL="${base%/*}/app_name_demo"
api_port="${DEMO_API_PORT:-8080}"
web_port="${DEMO_WEB_PORT:-5173}"
export APP_NAME_SERVER__LISTEN="127.0.0.1:$api_port"
# The API reference is off by default (docs/development.md). The demo turns it on.
export APP_NAME_SERVER__API_REFERENCE=true
# Where the web app's dev server hands /api: the demo's server.
export APP_NAME_API="http://127.0.0.1:$api_port"
export APP_NAME_WEB_PORT="$web_port"
api="http://127.0.0.1:$api_port"
web="http://localhost:$web_port"
logs="data/demo"
email="demo@example.org"
password="demo password"

answers() { curl -s -o /dev/null --max-time 2 "$1"; }

# Telemetry goes to the local stack (`make observe`) when it is up.
if [ -z "${OTEL_EXPORTER_OTLP_ENDPOINT:-}" ] && answers http://127.0.0.1:4318; then
    export OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318
    export APP_NAME_TELEMETRY__ENVIRONMENT="${APP_NAME_TELEMETRY__ENVIRONMENT:-demo}"
    echo "Telemetry goes to the local stack: Grafana at http://127.0.0.1:3000."
fi

for url in "$api/api/health" "$web"; do
    if answers "$url"; then
        echo "Something answers at $url already: stop it, or set DEMO_API_PORT and DEMO_WEB_PORT." >&2
        exit 1
    fi
done
if [ ! -d web/node_modules ]; then
    echo "Installing the web packages (make web)..."
    make web
fi

echo "Building the server..."
cargo build -q -p app-name-server --bin app-name
server_bin() { cargo run -q -p app-name-server --bin app-name -- "$@"; }
server_bin migrate

mkdir -p "$logs"
pids=""

# A process and everything it started, children first.
kill_tree() {
    local child
    for child in $(pgrep -P "$1" 2>/dev/null); do
        kill_tree "$child"
    done
    kill "$1" 2>/dev/null || true
}

stop() {
    trap - EXIT INT TERM
    echo
    echo "Stopping the demo..."
    for pid in $pids; do
        kill_tree "$pid"
    done
    wait 2>/dev/null || true
    echo "The demo has stopped."
}
trap stop EXIT
# Ctrl-C is how the demo ends, not a failure.
trap 'exit 0' INT
trap 'exit 143' TERM

# Gives up when `$1` (a pid) dies or 60 seconds pass before `$2` answers.
wait_for() {
    local pid="$1" url="$2" log="$3" n=0
    until answers "$url"; do
        if ! kill -0 "$pid" 2>/dev/null; then
            echo "It stopped; the end of $log:" >&2
            tail -n 20 "$log" >&2
            exit 1
        fi
        n=$((n + 1))
        if [ "$n" -gt 60 ]; then
            echo "Nothing answered at $url in 60 s; see $log." >&2
            exit 1
        fi
        sleep 1
    done
}

echo "Starting the server..."
server_bin serve >"$logs/server.log" 2>&1 &
pids="$pids $!"
wait_for "$!" "$api/api/health" "$logs/server.log"

# The demo account, with a first note, made once.
body="{\"email\": \"$email\", \"password\": \"$password\"}"
token=$(curl -s "$api/api/auth/sign-up" -H 'content-type: application/json' -d "$body" |
    sed -n 's/.*"token":"\([0-9a-f]*\)".*/\1/p')
if [ -n "$token" ]; then
    curl -s -o /dev/null "$api/api/notes" -H 'content-type: application/json' \
        -H "authorization: Bearer $token" \
        -d '{"title": "Welcome", "text": "This note was written by the demo. Write another above."}'
fi

echo "Starting the web app..."
(cd web/apps/app && exec bun run dev) >"$logs/web.log" 2>&1 &
pids="$pids $!"
wait_for "$!" "$web" "$logs/web.log"

cat <<EOF

The demo is running. Ctrl-C stops it all.

  The app          $web
  API reference    $api/api/docs

Sign in as $email with the password "$password".
Logs: $logs/
EOF

# Keep going until Ctrl-C, or until something stops by itself.
while sleep 2; do
    for pid in $pids; do
        if ! kill -0 "$pid" 2>/dev/null; then
            echo "A part of the demo stopped by itself (pid $pid); see $logs/." >&2
            exit 1
        fi
    done
done
