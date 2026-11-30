#!/usr/bin/env bash
# Resolve the single version one workflow run uses for both the injected build
# version and, when it publishes, the release tag (panel-gha-dispatch-version).
#
# A tag push uses the tag's version, a manual run that publishes and an
# automatic pre-release build (a push to main with --auto-prerelease true) use
# the UTC date form already used by the release tags, and every other run keeps
# the development version.
set -euo pipefail

event=""
ref=""
create_release=""
auto_prerelease="false"

while [ "$#" -gt 0 ]; do
    case "$1" in
        --event)
            event="${2:?--event needs a value}"
            shift 2
            ;;
        --ref)
            ref="${2:?--ref needs a value}"
            shift 2
            ;;
        --create-release)
            create_release="${2-}"
            shift
            if [ "$#" -gt 0 ]; then
                shift
            fi
            ;;
        --auto-prerelease)
            auto_prerelease="${2:?--auto-prerelease needs a value}"
            shift 2
            ;;
        *)
            echo "resolve-version: unknown argument: $1" >&2
            exit 2
            ;;
    esac
done

# Same form as the release tags: the year, the month without a leading zero
# followed by the two-digit day, and the UTC time of day as a plain number,
# so no numeric component has a leading zero (SemVer 2.0.0, item 2). An
# instant in RESOLVE_VERSION_NOW (any form date -d reads) replaces the clock
# in tests.
date_version() {
    if [ -n "${RESOLVE_VERSION_NOW-}" ]; then
        stamp="$(date -u -d "$RESOLVE_VERSION_NOW" "+%Y %m %d %H%M%S")"
    else
        stamp="$(date -u "+%Y %m %d %H%M%S")"
    fi
    read -r year month day clock <<<"$stamp"
    printf '%s.%d%s.%d\n' "$year" "$((10#$month))" "$day" "$((10#$clock))"
}

if [[ "$ref" == refs/tags/v* ]]; then
    printf '%s\n' "${ref#refs/tags/v}"
elif [ "$event" = "workflow_dispatch" ] && [ "$create_release" = "true" ]; then
    date_version
elif [ "$event" = "push" ] && [ "$ref" = "refs/heads/main" ] && [ "$auto_prerelease" = "true" ]; then
    # An automatic pre-release of a push to main (panel-gha-auto-prerelease).
    date_version
else
    printf '%s\n' "0.0.0-dev"
fi
