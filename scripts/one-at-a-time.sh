#!/bin/sh
# Runs a command while holding a lock every checkout on this machine shares.
# The tests create and drop databases named after each test on the one
# Postgres, so two worktrees testing at once collide on those names; with
# the lock they take turns. A lock left by a run that died is taken over.
set -u
lock="${TESTS_LOCK:-/tmp/sokkel-rs-tests.lock}"
while ! mkdir "$lock" 2>/dev/null; do
    holder=$(cat "$lock/pid" 2>/dev/null || true)
    if [ -n "$holder" ] && ! kill -0 "$holder" 2>/dev/null; then
        rm -rf "$lock"
        continue
    fi
    sleep 2
done
echo $$ > "$lock/pid"
trap 'rm -rf "$lock"' EXIT
trap 'exit 130' INT TERM
"$@"
