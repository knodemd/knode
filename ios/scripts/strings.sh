#!/bin/sh
# Brings the texts of the last build into the String Catalogs and lists what has no Spanish yet.
#
# Usage: strings.sh [DerivedData folder]   (default: ios/build/DerivedData)
#
# Xcode does the first part by itself when it builds; this is for builds from the command line.
set -eu

ios_dir="$(cd "$(dirname "$0")/.." && pwd -P)"
derived="${1:-$ios_dir/build/DerivedData}"

for target in Knode KnodeShare KnodeWidgets; do
    catalog="$ios_dir/$target/Resources/Localizable.xcstrings"
    set --
    while IFS= read -r file; do
        set -- "$@" --stringsdata "$file"
    done <<EOF
$(find "$derived/Build/Intermediates.noindex/Knode.build" -path "*/$target.build/Objects-*" -name '*.stringsdata')
EOF
    [ "$#" -gt 0 ] || { echo "error: build the app first" >&2; exit 1; }
    xcrun xcstringstool sync "$catalog" "$@"
done

/usr/bin/python3 - "$ios_dir" <<'EOF'
import json, sys
missing = 0
for target in ("Knode", "KnodeShare", "KnodeWidgets"):
    path = f"{sys.argv[1]}/{target}/Resources/Localizable.xcstrings"
    for key, entry in sorted(json.load(open(path))["strings"].items()):
        if entry.get("shouldTranslate", True) and "es" not in entry.get("localizations", {}):
            print(f"{target}: no Spanish for {key!r}")
            missing += 1
sys.exit(1 if missing else 0)
EOF
