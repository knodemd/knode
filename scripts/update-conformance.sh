#!/bin/sh
# Copies the conformance suite of the format into core/conformance, where the core's tests run it.
#
# Usage: scripts/update-conformance.sh <checkout of knodemd/format>
#        scripts/update-conformance.sh --check     fail if the copy was changed here
#
# The copy says which commit it is from. Change the suite in knodemd/format, never here.
set -eu

copy="$(cd "$(dirname "$0")/../core" && pwd -P)/conformance"
if [ "${1:-}" = --check ]; then
    cd "$copy"
    find . -type f ! -name SHA256SUMS ! -path '*/__pycache__/*' | LC_ALL=C sort | xargs shasum -a 256 |
        diff SHA256SUMS - || {
        echo "error: core/conformance is not the copy it was; run scripts/update-conformance.sh" >&2
        exit 1
    }
    exit
fi

format="$(cd "${1:?a checkout of knodemd/format}" && pwd -P)"
if [ -n "$(git -C "$format" status --porcelain -- conformance)" ]; then
    echo "error: $format/conformance has changes that are not committed" >&2
    exit 1
fi
rm -rf "$copy"
mkdir -p "$copy"
# What runs it, without what makes it.
git -C "$format" archive HEAD:conformance run.py schema.json cases spaces 'loro/*.loro' | tar x -C "$copy"
echo "https://github.com/knodemd/format/tree/$(git -C "$format" rev-parse HEAD)/conformance" > "$copy/SOURCE"
cd "$copy"
find . -type f ! -name SHA256SUMS | LC_ALL=C sort | xargs shasum -a 256 > SHA256SUMS
