#!/bin/sh
# Make a new project on the sokkel foundation from templates/sokkel-app.
#
#   scripts/new-project.sh [--title "My App"] [--art street-route|flow-lines] <name> <dest>
#
# <name> is the project's name in lowercase letters, digits and dashes,
# such as my-app: it names the crates (my-app-server, my-app-domain), the
# binary, the web packages (@my-app/api), the settings files (my-app.toml)
# and, as my_app and MY_APP, the database and the variables. --title is the
# name people read (My App by default, from the name). --art picks the
# sign-in screen's picture.
#
# The sokkel crates, and the web client package @winterop-com/sokkel-api,
# are depended on by path, from a checkout of the repository that holds
# them: SOKKEL_PATH, or this repository when it is not set. The paths are
# written relative to <dest>, so generate beside that checkout (such as
# ~/dev/my-app beside ~/dev/<this repository>).
#
# Plain POSIX sh with sed, find and tar: macOS and Linux alike.
set -eu

usage() {
    echo "usage: scripts/new-project.sh [--title \"My App\"] [--art street-route|flow-lines] <name> <dest>" >&2
    exit 2
}

title=""
art="street-route"
while [ $# -gt 0 ]; do
    case "$1" in
    --title)
        [ $# -ge 2 ] || usage
        title="$2"
        shift 2
        ;;
    --art)
        [ $# -ge 2 ] || usage
        art="$2"
        shift 2
        ;;
    -h | --help) usage ;;
    --*) usage ;;
    *) break ;;
    esac
done
[ $# -eq 2 ] || usage
name="$1"
dest="$2"

here=$(cd "$(dirname "$0")/.." && pwd -P)
template="$here/templates/sokkel-app/project"
sokkel="${SOKKEL_PATH:-$here}"

if ! printf '%s' "$name" | grep -Eq '^[a-z][a-z0-9]*(-[a-z0-9]+)*$'; then
    echo "The name is lowercase letters, digits and single dashes, starting with a letter: such as my-app." >&2
    exit 2
fi
case "$art" in
street-route | flow-lines) ;;
*)
    echo "--art is street-route or flow-lines." >&2
    exit 2
    ;;
esac
if [ -z "$title" ]; then
    title=$(printf '%s' "$name" | awk -F- '{ for (i = 1; i <= NF; i++) $i = toupper(substr($i, 1, 1)) substr($i, 2); print }')
fi
if ! printf '%s' "$title" | grep -Eq '^[A-Za-z0-9][A-Za-z0-9 .-]*$'; then
    echo "The title is letters, digits, spaces, dots and dashes." >&2
    exit 2
fi
if [ ! -f "$sokkel/crates/sokkel-settings/Cargo.toml" ]; then
    echo "No sokkel crates in $sokkel/crates: set SOKKEL_PATH to a checkout that has them." >&2
    exit 1
fi
if [ ! -f "$sokkel/web/packages/sokkel-api/package.json" ]; then
    echo "No @winterop-com/sokkel-api in $sokkel/web/packages: set SOKKEL_PATH to a checkout that has it." >&2
    exit 1
fi
if [ -e "$dest" ] && [ -n "$(ls -A "$dest" 2>/dev/null)" ]; then
    echo "$dest is there and not empty." >&2
    exit 1
fi

snake=$(printf '%s' "$name" | tr '-' '_')
upper=$(printf '%s' "$snake" | tr '[:lower:]' '[:upper:]')

mkdir -p "$dest"
dest=$(cd "$dest" && pwd -P)
sokkel=$(cd "$sokkel" && pwd -P)

# The path from directory $1 to directory $2, both absolute and physical.
relative() {
    from="$1"
    up=""
    while :; do
        case "$2/" in
        "$from"/*) break ;;
        esac
        [ "$from" = / ] && break
        from=$(dirname "$from")
        up="../$up"
    done
    if [ "$from" = / ]; then
        printf "%s" "$2"
        return
    fi
    rest="${2#"$from"}"
    rest="${rest#/}"
    printf '%s%s' "$up" "$rest"
}

sokkel_dir=$(relative "$dest" "$sokkel")
sokkel_dir="${sokkel_dir%/}"
# @winterop-com/sokkel-api: from the package that depends on it, and from
# web/, as bun's lock file writes it.
sokkel_api=$(relative "$dest/web/packages/api" "$sokkel/web/packages/sokkel-api")
sokkel_api_from_web=$(relative "$dest/web" "$sokkel/web/packages/sokkel-api")
# owner/repository of the sokkel checkout's origin, for the project's CI.
repository=$(git -C "$sokkel" remote get-url origin 2>/dev/null |
    sed -E 's#^(git@[^:]+:|[a-z+]+://([^@/]*@)?[^/]+/)##; s#\.git$##' || true)
[ -n "$repository" ] || repository="OWNER/REPOSITORY"

# The template's files, without what a build left in it.
(cd "$template" && tar cf - --exclude node_modules --exclude target --exclude dist .) |
    (cd "$dest" && tar xf -)

# Names first: the deepest paths before the directories holding them.
find "$dest" -depth -name '*app-name*' | while IFS= read -r path; do
    base=$(basename "$path")
    mv "$path" "$(dirname "$path")/$(printf '%s' "$base" | sed "s/app-name/$name/g")"
done

# Then every file's text. The placeholders: app-name, app_name, APP_NAME,
# App Name, and where the sokkel crates are.
find "$dest" -type f | while IFS= read -r file; do
    if grep -Eq 'app-name|app_name|APP_NAME|App Name|@SOKKEL_' "$file"; then
        LC_ALL=C sed \
            -e "s|App Name|$title|g" \
            -e "s|APP_NAME|$upper|g" \
            -e "s|app_name|$snake|g" \
            -e "s|app-name|$name|g" \
            -e "s|@SOKKEL_CRATES@|$sokkel_dir/crates|g" \
            -e "s|@SOKKEL_API_FROM_WEB@|$sokkel_api_from_web|g" \
            -e "s|@SOKKEL_API@|$sokkel_api|g" \
            -e "s|@SOKKEL_DIR@|$sokkel_dir|g" \
            -e "s|@SOKKEL_REPOSITORY@|$repository|g" \
            "$file" >"$file.new"
        # Written over rather than moved, so a script keeps its mode.
        cat "$file.new" >"$file"
        rm "$file.new"
    fi
done

brand="$dest/web/apps/app/src/brand.ts"
LC_ALL=C sed "s|^export const SIGN_IN_ART: SignInArt = .*|export const SIGN_IN_ART: SignInArt = '$art'|" "$brand" >"$brand.new"
cat "$brand.new" >"$brand"
rm "$brand.new"

# Formatting follows the name (imports sort by it, lines grow with it), so
# the Rust is formatted for it once here.
if command -v cargo >/dev/null 2>&1; then
    (cd "$dest" && cargo fmt --all) || echo "cargo fmt did not run: run it in $dest before the first commit." >&2
fi

cat <<EOF
Made $title ($name) in $dest.
The sokkel crates are read from $sokkel_dir/crates (relative to $dest),
and @winterop-com/sokkel-api from $sokkel_api (relative to web/packages/api).

Next:
  cd $dest
  git init && git add . && git commit -m "chore: start from the sokkel template"
  make db      # Postgres in Docker
  make web     # the web packages (needs NODE_AUTH_TOKEN, or gh signed in)
  make check   # everything CI runs
  make demo    # the server and the app, on a database of their own

README.md says what is there; templates/sokkel-app/README.md here says what to change first.
EOF
