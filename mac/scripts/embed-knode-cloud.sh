#!/bin/sh
# Copies knode-cloud into the app, at Knode.app/Contents/Helpers/knode-cloud, and signs it as
# embed-knode-cli.sh signs knode. Takes it out when this build has none.
#
# Usage: embed-knode-cloud.sh <built knode-cloud> <path inside the app> <stamp to write>
set -eu

source="$1"
destination="$2"
identity="${EXPANDED_CODE_SIGN_IDENTITY:-}"
[ -n "$identity" ] || identity="-"

if [ "$(cat "$source.stamp")" = none ]; then
    rm -f "$destination"
else
    mkdir -p "$(dirname "$destination")"
    ditto "$source" "$destination"
    if [ "$identity" = "-" ]; then
        codesign --force --sign - --options runtime --identifier md.knode.knode-cloud --timestamp=none "$destination"
    else
        codesign --force --sign "$identity" --options runtime --identifier md.knode.knode-cloud --timestamp "$destination"
    fi
fi
cp "$source.stamp" "$3"
