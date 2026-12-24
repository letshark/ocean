#!/usr/bin/env bash
# Checks the build image as a development environment: `sea dev` serving
# an application mounted from the host, as the host's user, building again
# on each edit. Works on a copy of docker/app in a temporary directory;
# Composer installs Ocean in the image from this checkout's composer.json
# and src/, where an application gets it from Packagist.
#
#   bash docker/check-dev.sh [IMAGE] [--poll]
#
# IMAGE is the build image [ocean:build]. --poll is passed to `sea dev`,
# for a file system that does not report changes (Docker Desktop's mounts
# from Windows or macOS).
#
# 1. Composer installs the application in the image, as the host's user.
# 2. `sea dev` builds it and serves /hello.
# 3. An edit to a method body reloads the workers: the new answer is
#    served.
# 4. A new route restarts the runtime on the new build.
# 5. A file that does not parse fails the build, and the last build keeps
#    serving; fixing it builds again.
# 6. What sea dev wrote belongs to the host's user.
# 7. docker stop: sea dev stops the runtime and exits with 0.
#
# Needs docker and curl. Exits 0 when every check passes, 1 when one fails,
# 2 on a bad argument.
set -uo pipefail

usage="usage: bash docker/check-dev.sh [IMAGE] [--poll]"
repo=$(cd "$(dirname "$0")/.." && pwd)
image=ocean:build
poll=()
for arg; do
    case $arg in
        --poll) poll=(--poll) ;;
        -*) echo "unknown argument $arg" >&2; echo "$usage" >&2; exit 2 ;;
        *) image=$arg ;;
    esac
done

failures=0
pass() { echo "ok    $*"; }
fail() { echo "FAIL  $*"; failures=$((failures + 1)); }
check() { local label=$1; shift; if "$@"; then pass "$label"; else fail "$label"; fi; }

work=$(mktemp -d)
name=ocean-check-dev-$$-$RANDOM
cleanup() {
    # A second Ctrl-C would stop the cleanup itself.
    trap '' INT TERM
    docker rm -f "$name" >/dev/null 2>&1
    rm -rf "$work"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

# The application, and Ocean as Composer would download it.
mkdir "$work/app" "$work/ocean"
cp -r "$repo/docker/app/." "$work/app/"
cp -r "$repo/composer.json" "$repo/src" "$work/ocean/"
as_user=(--user "$(id -u):$(id -g)")

echo "image $image${poll:+ (--poll)}"

# Polls PATH until it answers BODY, for up to $3 seconds.
answers() {
    local path=$1 body=$2 deadline=$(($(date +%s) + $3))
    until [ "$(curl -s --max-time 1 "$base$path")" = "$body" ]; do
        [ "$(date +%s)" -lt "$deadline" ] || return 1
        sleep 0.1
    done
}
# grep reads the whole log: with -q it would stop at the first match, and
# under pipefail the SIGPIPE docker logs then gets would fail the check.
logged() { docker logs "$name" 2>&1 | grep -F -- "$1" >/dev/null; }

# 1
docker run --rm "${as_user[@]}" -v "$work/app:/app" -v "$work/ocean:/ocean:ro" "$image" \
    composer update --no-interaction --no-progress --quiet
check "Composer installs the application as the host's user" test -f "$work/app/vendor/autoload.php"

# 2
docker run -d --name "$name" "${as_user[@]}" -v "$work/app:/app" -p 127.0.0.1::8080 "$image" \
    sea dev "${poll[@]}" -- --listen=0.0.0.0:8080 --workers=1 >/dev/null
base="http://127.0.0.1:$(docker port "$name" 8080/tcp | head -1 | sed 's/.*://')"
if ! answers /hello 'Hello, World!' 60; then
    fail "sea dev serves /hello within 60 s"
    docker logs "$name" 2>&1 | tail -20
    exit 1
fi
pass "sea dev builds the application and serves /hello"

# 3
sed -i 's/Hello, World!/Hello, Ocean!/' "$work/app/src/Hello.php"
check "an edit to a method body is served within 10 s" answers /hello 'Hello, Ocean!' 10
check "the edit reloaded the workers" logged "sea dev: the build is unchanged: reloading the PHP workers"

# 4
cat >"$work/app/src/Bye.php" <<'PHP'
<?php

declare(strict_types=1);

namespace App;

use Ocean\Http\Response;
use Ocean\Routing\Route;

#[Route('GET', '/bye')]
final readonly class Bye
{
    public function __invoke(): Response
    {
        return Response::text('Bye');
    }
}
PHP
check "a new route is served within 10 s" answers /bye Bye 10
check "the new route restarted the runtime" logged ": restarting the runtime"

# 5
printf '<?php\nfinal class Bye {\n' >"$work/app/src/Bye.php"
sleep 3
check "a file that does not parse fails the build" logged "error["
check "the last build keeps serving" answers /hello 'Hello, Ocean!' 1
cat >"$work/app/src/Bye.php" <<'PHP'
<?php

declare(strict_types=1);

namespace App;

use Ocean\Http\Response;
use Ocean\Routing\Route;

#[Route('GET', '/bye')]
final readonly class Bye
{
    public function __invoke(): Response
    {
        return Response::text('Bye again');
    }
}
PHP
check "fixing it builds again" answers /bye 'Bye again' 10

# 6
others=$(find "$work/app" ! -user "$(id -u)" | head -5)
check "what sea dev and Composer wrote belongs to the host's user${others:+ (not: $others)}" test -z "$others"

# 7
begin=$(date +%s)
docker stop -t 10 "$name" >/dev/null
code=$(docker inspect -f '{{.State.ExitCode}}' "$name")
check "docker stop: sea dev exits with 0 (got $code) within $(($(date +%s) - begin)) s" test "$code" -eq 0
check "sea dev stopped the runtime" logged "sea dev: stopping the runtime"

echo "$failures failures"
exit $((failures > 0))
