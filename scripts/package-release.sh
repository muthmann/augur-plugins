#!/usr/bin/env bash
#
# Package every plugin in plugins/ the way Augur's plugin updater expects:
#
#   package-release.sh check [vX.Y.Z]      validate manifests (and the tag)
#   package-release.sh libraries PLATFORM  build into dist/ for this platform
#   package-release.sh bundle PLATFORM...  add manifests, zips and SHA256SUMS
#
# PLATFORM is macos-universal, linux-x86_64 or windows-x86_64.

set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

target_dir="${CARGO_TARGET_DIR:-target}"

die() {
    echo "error: $*" >&2
    exit 1
}

# Read a `key = "value"` line.
field() {
    sed -n "s/^$2 *= *\"\([^\"]*\)\".*/\1/p" "$1" | head -n 1
}

library_file() {
    case "$2" in
        macos-universal) echo "lib$1.dylib" ;;
        linux-x86_64) echo "lib$1.so" ;;
        windows-x86_64) echo "$1.dll" ;;
        *) die "unknown platform: $2" ;;
    esac
}

asset_file() {
    local file
    file="$(library_file "$1" "$2")"
    echo "$1-$2.${file##*.}"
}

check() {
    local tag="${1:-}" version repo dir manifest key
    version="$(field Cargo.toml version)"
    repo="$(field Cargo.toml repository)"
    repo="${repo#https://github.com/}"

    [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] ||
        die "workspace version '$version' is not a stable X.Y.Z version"
    [[ -z "$tag" || "$tag" == "v$version" ]] ||
        die "tag $tag does not match workspace version $version"

    for dir in plugins/*/; do
        manifest="${dir}plugin.toml"
        [[ -f "$manifest" ]] || die "$manifest is missing"
        for key in id name library min_augur_version; do
            [[ -n "$(field "$manifest" "$key")" ]] || die "$manifest: '$key' is missing"
        done
        [[ "$(field "$manifest" version)" == "$version" ]] ||
            die "$manifest: version must be $version, like every plugin in this repository"
        grep -q '^version.workspace = true' "${dir}Cargo.toml" ||
            die "${dir}Cargo.toml: use 'version.workspace = true'"
        [[ "$(field "$manifest" github_repo)" == "$repo" ]] ||
            die "$manifest: [update] github_repo must be $repo"
        [[ "$(field "$manifest" asset_prefix)" == "$(field "$manifest" library)" ]] ||
            die "$manifest: [update] asset_prefix must equal library"
    done
    echo "Manifests are consistent at version $version"
}

libraries() {
    local platform="$1" dir library file out triple
    mkdir -p dist
    if [[ "$platform" == macos-universal ]]; then
        for triple in aarch64-apple-darwin x86_64-apple-darwin; do
            cargo build --release --workspace --target "$triple"
        done
    else
        cargo build --release --workspace
    fi

    for dir in plugins/*/; do
        library="$(field "${dir}plugin.toml" library)"
        file="$(library_file "$library" "$platform")"
        out="dist/$(asset_file "$library" "$platform")"
        if [[ "$platform" == macos-universal ]]; then
            lipo -create -output "$out" \
                "$target_dir/aarch64-apple-darwin/release/$file" \
                "$target_dir/x86_64-apple-darwin/release/$file"
            install_name_tool -id "@loader_path/$file" "$out"
            codesign --force --sign - "$out"
        else
            cp "$target_dir/release/$file" "$out"
        fi
        echo "Built $out"
    done
}

bundle() {
    local platform dir folder library staging sha256
    [[ $# -gt 0 ]] || die "bundle needs at least one platform"
    staging="$(mktemp -d)"
    sha256="sha256sum"
    command -v sha256sum > /dev/null || sha256="shasum -a 256"

    for dir in plugins/*/; do
        library="$(field "${dir}plugin.toml" library)"
        cp "${dir}plugin.toml" "dist/$library-plugin.toml"
    done

    # Zips are for the first installation; the updater uses the single files.
    for platform in "$@"; do
        for dir in plugins/*/; do
            folder="$staging/$platform/$(basename "$dir")"
            library="$(field "${dir}plugin.toml" library)"
            mkdir -p "$folder"
            cp "${dir}plugin.toml" "$folder/"
            cp "dist/$(asset_file "$library" "$platform")" \
                "$folder/$(library_file "$library" "$platform")"
        done
        (cd "$staging/$platform" && zip -qr - .) > "dist/augur-plugins-$platform.zip"
    done

    (cd dist && $sha256 $(ls | grep -vx SHA256SUMS)) > "$staging/SHA256SUMS"
    mv "$staging/SHA256SUMS" dist/SHA256SUMS
    cat dist/SHA256SUMS
}

command="${1:-}"
[[ $# -eq 0 ]] || shift
case "$command" in
    check) check "$@" ;;
    libraries) libraries "${1:?platform missing}" ;;
    bundle) bundle "$@" ;;
    *)
        sed -n '3,9s/^# \{0,1\}//p' "${BASH_SOURCE[0]}" >&2
        exit 2
        ;;
esac
