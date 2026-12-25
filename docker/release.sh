#!/usr/bin/env bash
#
# The release of the production images (ADR-0018), as
# .github/workflows/release.yml runs it, one subcommand per stage:
#
#   bash docker/release.sh verify [TAG]             the release's version, checked
#   bash docker/release.sh moves VERSION            the moving tag's name, if it moves
#   bash docker/release.sh build VERSION            builds ocean:runtime, :slim, :build
#   bash docker/release.sh push VERSION DIR         pushes them by digest, into DIR
#   bash docker/release.sh publish VERSION DIR [MOVING]   tags DIR's digests
#   bash docker/release.sh indexes VERSION          the full tags' digests
#   bash docker/release.sh smoke VERSION            pulls the full tags and runs them
#
# - verify: with TAG (`v0.1.1`), the tag must be `v` and the workspace
#   version in Cargo.toml, and the commit must be on a version branch
#   (`origin/0.x`, ...). CHANGELOG.md must have the version's section.
#   Prints the version.
# - moves: the moving tag (`0.1`) moves to a release only when no
#   higher release of that minor version is tagged, so running an older
#   release again does not take it back. A pre-release (`0.2.0-beta.1`)
#   never moves it. Prints `0.1`, or nothing.
# - build: the three images, labelled with VERSION and the commit, loaded
#   into Docker as ocean:runtime, ocean:slim and ocean:build, for
#   docker/check-image.sh and docker/check-dev.sh to check.
# - push: builds them again from the same cache, pushes each by digest
#   and without a tag, and checks that what was pushed has the layers of
#   the image that was checked. Writes `<image>-<arch>` files holding the
#   digests into DIR.
# - publish: joins the digests of every architecture in DIR into one
#   index per image and tags it, full tags first:
#
#   | Image   | Never moves   | Moves (MOVING) |
#   | ------- | ------------- | -------------- |
#   | runtime | 0.1.1         | 0.1            |
#   | slim    | 0.1.1-slim    | 0.1-slim       |
#   | build   | 0.1.1-build   | 0.1-build      |
#
#   A full tag that exists with other images stops it before any tag is
#   written; with the same images it is passed over, so a release that
#   failed midway can run again. The images are not built reproducibly:
#   a fresh builder, as on a new runner, pushes other digests, so only
#   "Re-run failed jobs", which keeps those already pushed, can resume.
# - indexes: prints `runtime=sha256:...`, `slim=...` and `build=...`,
#   the digests of the indexes the full tags name, for the workflow's
#   attestations ($GITHUB_OUTPUT).
# - smoke: pulls the three full tags and checks the versions the binaries
#   and the labels give.
#
# OCEAN_IMAGE names the repository [ghcr.io/letshark/ocean], OCEAN_BUILDER
# the buildx builder [ocean-release], made with a pinned BuildKit when it
# does not exist. Logging in is the caller's.

set -euo pipefail

image=${OCEAN_IMAGE:-ghcr.io/letshark/ocean}
builder=${OCEAN_BUILDER:-ocean-release}
# moby/buildkit v0.35.2, by the digest of its multi-architecture index.
buildkit=moby/buildkit:v0.35.2@sha256:806a47f64ca083ba5729962932a9a5221cce2caf09948e20e671161835091f0c
variants=(runtime slim build)
usage="usage: bash docker/release.sh verify [TAG] | moves VERSION | build VERSION | push VERSION DIR | publish VERSION DIR [MOVING] | indexes VERSION | smoke VERSION"

die() { echo "release: $*" >&2; exit 1; }
cd "$(dirname "$0")/.."

# The tag suffix of each image.
suffix() { case $1 in runtime) echo "" ;; *) echo "-$1" ;; esac; }

# A release version: 0.1.1, or a pre-release such as 0.2.0-beta.1.
release_version() { [[ $1 =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]]; }

verify() {
    local tag=${1:-} version branches
    version=$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml", "rb"))["workspace"]["package"]["version"])')
    release_version "$version" || die "Cargo.toml: $version is not a release version"
    if [ -n "$tag" ]; then
        [ "$tag" = "v$version" ] || die "the tag $tag is not v and Cargo.toml's version, v$version"
        # grep reads a string, not a pipe: under pipefail, grep -q ending
        # first would fail the pipe on a match.
        branches=$(git branch -r --contains HEAD --format='%(refname:short)')
        grep -qE '^origin/[0-9]+\.x$' <<<"$branches" \
            || die "$tag is not on a version branch (origin/0.x, origin/1.x, ...)"
    fi
    grep -qE "^## \[${version//./\\.}\]( |$)" CHANGELOG.md || die "CHANGELOG.md has no section for $version"
    echo "$version"
}

moves() {
    local version=$1 minor higher
    release_version "$version" || die "$version is not a release version"
    [[ $version == *-* ]] && return 0
    minor=${version%.*}
    # No release of the minor version tagged yet is no match, not a failure.
    higher=$({ git tag -l "v$minor.*" | sed 's/^v//' | grep -E '^[0-9]+\.[0-9]+\.[0-9]+$' || true
        echo "$version"; } | sort -V | tail -1)
    [ "$higher" = "$version" ] && echo "$minor"
    return 0
}

# The buildx builder, made once.
use_builder() {
    docker buildx inspect "$builder" >/dev/null 2>&1 \
        || docker buildx create --name "$builder" --driver docker-container \
            --driver-opt "image=$buildkit" --driver-opt network=host >/dev/null
}

# docker buildx build of VARIANT at VERSION, then the given outputs.
build_variant() {
    local variant=$1 version=$2
    shift 2
    docker buildx build --builder "$builder" -f docker/production.Dockerfile --target "$variant" \
        --build-arg "VERSION=$version" --build-arg "REVISION=$(git rev-parse HEAD)" \
        --provenance=false --sbom=false "$@" .
}

build() {
    local version=$1 variant
    use_builder
    for variant in "${variants[@]}"; do
        build_variant "$variant" "$version" --load -t "ocean:$variant"
    done
}

# The JSON of `docker buildx imagetools inspect REF --format TEMPLATE`,
# read by the Python expression EXPR on `j`.
inspect() {
    local out
    out=$(docker buildx imagetools inspect --builder "$builder" "$1" --format "$2" 2>&1) || die "$1: $out"
    python3 -c "import json, sys; j = json.loads(sys.argv[1]); print($3)" "$out"
}

push() {
    local version=$1 dir=$2 variant arch digest metadata want got
    use_builder
    mkdir -p "$dir"
    metadata=$(mktemp)
    arch=$(docker version -f '{{.Server.Arch}}')
    for variant in "${variants[@]}"; do
        build_variant "$variant" "$version" --metadata-file "$metadata" \
            --output "type=image,name=$image,push-by-digest=true,name-canonical=true,push=true"
        digest=$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["containerimage.digest"])' "$metadata")
        want=$(docker image inspect -f '{{json .RootFS.Layers}}' "ocean:$variant" \
            | python3 -c 'import json, sys; print(" ".join(json.load(sys.stdin)))')
        got=$(inspect "$image@$digest" '{{json .Image}}' '" ".join(j["rootfs"]["diff_ids"])')
        [ "$want" = "$got" ] || die "$image@$digest has other layers than the ocean:$variant checked"
        echo "$digest" >"$dir/$variant-$arch"
        echo "pushed ocean:$variant ($arch) as $image@$digest"
    done
    rm -f "$metadata"
}

# The manifest digests the tag REF names, sorted, one per line; nothing
# when it does not exist.
tagged() {
    local out
    if ! out=$(docker buildx imagetools inspect --builder "$builder" "$1" --format '{{json .Manifest}}' 2>&1); then
        [[ $out == *"not found"* ]] && return 0
        die "$1: $out"
    fi
    python3 -c '
import json, sys
m = json.loads(sys.argv[1])
digests = [d["digest"] for d in m.get("manifests", [])] or [m["digest"]]
print("\n".join(sorted(digests)))' "$out"
}

publish() {
    local version=$1 dir=$2 moving=${3:-} variant tag files want have
    local -a create=() sources
    use_builder
    # Every full tag is looked at before any tag is written.
    for variant in "${variants[@]}"; do
        files=("$dir/$variant"-*)
        [ -e "${files[0]}" ] || die "$dir has no digest for $variant"
        want=$(cat "${files[@]}" | sort)
        tag="$version$(suffix "$variant")"
        have=$(tagged "$image:$tag")
        if [ -z "$have" ]; then
            create+=("$variant")
        elif [ "$have" = "$want" ]; then
            echo "$image:$tag already names these images: passed over"
        else
            die "$image:$tag exists with other images; a full version's tag is never pushed twice"
        fi
    done
    for variant in "${create[@]}"; do
        tag="$version$(suffix "$variant")"
        mapfile -t sources < <(sed "s|^|$image@|" "$dir/$variant"-*)
        docker buildx imagetools create --builder "$builder" -t "$image:$tag" "${sources[@]}"
        echo "tagged $image:$tag"
    done
    [ -n "$moving" ] || return 0
    for variant in "${variants[@]}"; do
        docker buildx imagetools create --builder "$builder" -t "$image:$moving$(suffix "$variant")" \
            "$image:$version$(suffix "$variant")"
        echo "moved $image:$moving$(suffix "$variant") to $version"
    done
}

indexes() {
    local version=$1 variant ref digest
    use_builder
    for variant in "${variants[@]}"; do
        ref="$image:$version$(suffix "$variant")"
        # An assignment, so that a failed inspect stops the script.
        digest=$(inspect "$ref" '{{json .Manifest}}' 'j["digest"]')
        [[ $digest =~ ^sha256:[0-9a-f]{64}$ ]] || die "$ref: no digest"
        echo "$variant=$digest"
    done
}

smoke() {
    local version=$1 variant ref arch label
    arch=$(docker version -f '{{.Server.Arch}}')
    for variant in "${variants[@]}"; do
        ref="$image:$version$(suffix "$variant")"
        docker pull -q "$ref" >/dev/null
        [ "$(docker image inspect -f '{{.Architecture}}' "$ref")" = "$arch" ] || die "$ref is not $arch"
        label=$(docker image inspect -f '{{index .Config.Labels "org.opencontainers.image.version"}}' "$ref")
        [ "$label" = "$version" ] || die "$ref is labelled $label"
        if [ "$variant" = build ]; then
            [ "$(docker run --rm "$ref" sea --version)" = "sea $version" ] || die "$ref: sea is not $version"
            [ "$(docker run --rm "$ref" ocean-runtime --version)" = "ocean-runtime $version" ] \
                || die "$ref: ocean-runtime is not $version"
        else
            [ "$(docker run --rm "$ref" --version)" = "ocean-runtime $version" ] \
                || die "$ref: ocean-runtime is not $version"
        fi
        echo "ok    $ref ($arch)"
    done
}

case ${1:-} in
    verify) [ $# -le 2 ] || die "$usage"; verify "${2:-}" ;;
    moves) [ $# -eq 2 ] || die "$usage"; moves "$2" ;;
    build) [ $# -eq 2 ] || die "$usage"; build "$2" ;;
    push) [ $# -eq 3 ] || die "$usage"; push "$2" "$3" ;;
    publish) [ $# -eq 3 ] || [ $# -eq 4 ] || die "$usage"; publish "$2" "$3" "${4:-}" ;;
    indexes) [ $# -eq 2 ] || die "$usage"; indexes "$2" ;;
    smoke) [ $# -eq 2 ] || die "$usage"; smoke "$2" ;;
    *) die "$usage" ;;
esac
