#!/usr/bin/env bash
#
# Build every plugin and install it for the AugurRS on this computer.
# Usage: install-local.sh [plugins directory]   (default: ~/.augur/plugins)

set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

dest="${1:-$HOME/.augur/plugins}"
case "$(uname -s)" in
    Darwin) prefix=lib extension=dylib ;;
    Linux) prefix=lib extension=so ;;
    *) prefix="" extension=dll ;;
esac

cargo build --release --workspace
for dir in plugins/*/; do
    library="$(sed -n 's/^library *= *"\([^"]*\)".*/\1/p' "${dir}plugin.toml")"
    file="$prefix$library.$extension"
    folder="$dest/$(basename "$dir")"
    mkdir -p "$folder"
    cp "${dir}plugin.toml" "$folder/plugin.toml"
    # Copy next to the old library, then swap: AugurRS may still have it mapped.
    cp "${CARGO_TARGET_DIR:-target}/release/$file" "$folder/$file.new"
    mv -f "$folder/$file.new" "$folder/$file"
    echo "Installed $folder"
done
echo "Now choose Plugins > Scan for New Plugins in AugurRS."
