#!/usr/bin/env bash

set -euo pipefail

usage() {
    cat <<'EOF'
Usage: scripts/install-built-plugins.sh [--profile <name>] [--dest <dir>] [--emit-manifest]

Copy every compiled runtime plugin into the AugurRS plugin directory layout.

Options:
  --profile <name>  Cargo profile directory under target/ (default: release)
  --dest <dir>      Destination plugin directory (default: ~/.augur/plugins)
  --emit-manifest   Write plugins-manifest.json in <dest> describing staged plugins
  -h, --help        Show this help text
EOF
}

profile="release"
dest_dir="${HOME}/.augur/plugins"
emit_manifest=0

while [[ $# -gt 0 ]]; do
    case "$1" in
        --profile)
            profile="${2:-}"
            shift 2
            ;;
        --dest)
            dest_dir="${2:-}"
            shift 2
            ;;
        --emit-manifest)
            emit_manifest=1
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            echo "Unknown argument: $1" >&2
            usage >&2
            exit 1
            ;;
    esac
done

if [[ -z "${profile}" || -z "${dest_dir}" ]]; then
    echo "Both --profile and --dest require values." >&2
    exit 1
fi

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "${script_dir}/.." && pwd)"
target_profile_dir="${profile}"
if [[ "${target_profile_dir}" == "dev" ]]; then
    target_profile_dir="debug"
fi
target_dir="${repo_root}/target/${target_profile_dir}"

if [[ ! -d "${target_dir}" ]]; then
    echo "Build directory not found: ${target_dir}" >&2
    echo "Run ./scripts/build-runtime-plugins.sh --profile ${profile} first." >&2
    exit 1
fi

library_extension() {
    case "$(uname -s)" in
        Darwin) echo "dylib" ;;
        Linux) echo "so" ;;
        MINGW*|MSYS*|CYGWIN*) echo "dll" ;;
        *)
            echo "Unsupported OS: $(uname -s)" >&2
            exit 1
            ;;
    esac
}

find_library_path() {
    local library_base="$1"
    local extension="$2"
    local candidates=()

    if [[ "${library_base}" == *".${extension}" ]]; then
        candidates+=("${target_dir}/${library_base}")
    else
        candidates+=("${target_dir}/${library_base}.${extension}")
    fi

    if [[ "${library_base}" != lib* ]]; then
        candidates+=("${target_dir}/lib${library_base}.${extension}")
    fi

    local candidate
    for candidate in "${candidates[@]}"; do
        if [[ -f "${candidate}" ]]; then
            printf '%s\n' "${candidate}"
            return 0
        fi
    done

    return 1
}

rewrite_macos_install_name() {
    local installed_library_path="$1"

    if [[ "$(uname -s)" != "Darwin" ]]; then
        return 0
    fi

    if ! command -v install_name_tool >/dev/null 2>&1; then
        echo "warning: install_name_tool not found; leaving ${installed_library_path} with Cargo build id" >&2
        return 0
    fi

    install_name_tool -id "@loader_path/$(basename "${installed_library_path}")" "${installed_library_path}"
}

toml_str_field() {
    local file="$1"
    local key="$2"
    sed -n "s/^${key} *= *\"\\(.*\\)\"$/\\1/p" "${file}" | head -n 1
}

sha256_file() {
    local file="$1"
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "${file}" | awk '{print $1}'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "${file}" | awk '{print $1}'
    else
        openssl dgst -sha256 "${file}" | awk '{print $NF}'
    fi
}

json_escape() {
    local raw="$1"
    raw="${raw//\\/\\\\}"
    raw="${raw//\"/\\\"}"
    printf '%s' "${raw}"
}

library_extension="$(library_extension)"
mkdir -p "${dest_dir}"

installed=0
skipped_not_runtime=0
skipped_not_built=0
manifest_entries=()

for plugin_dir in "${repo_root}"/plugins/*; do
    [[ -d "${plugin_dir}" ]] || continue

    plugin_folder="$(basename "${plugin_dir}")"
    manifest_path="${plugin_dir}/plugin.toml"
    [[ -f "${manifest_path}" ]] || continue

    library_base="$(toml_str_field "${manifest_path}" "library")"
    if [[ -z "${library_base}" ]]; then
        echo "Skipping ${plugin_folder}: no runtime library declared in plugin.toml"
        skipped_not_runtime=$((skipped_not_runtime + 1))
        continue
    fi

    if ! library_path="$(find_library_path "${library_base}" "${library_extension}")"; then
        echo "Skipping ${plugin_folder}: no built .${library_extension} found in ${target_dir}"
        skipped_not_built=$((skipped_not_built + 1))
        continue
    fi

    install_dir="${dest_dir}/${plugin_folder}"
    mkdir -p "${install_dir}"
    cp "${manifest_path}" "${install_dir}/plugin.toml"
    library_filename="$(basename "${library_path}")"
    installed_library_path="${install_dir}/${library_filename}"
    cp "${library_path}" "${installed_library_path}"
    rewrite_macos_install_name "${installed_library_path}"

    if [[ ${emit_manifest} -eq 1 ]]; then
        plugin_id="$(toml_str_field "${manifest_path}" "id")"
        plugin_name="$(toml_str_field "${manifest_path}" "name")"
        plugin_version="$(toml_str_field "${manifest_path}" "version")"
        min_augur_version="$(toml_str_field "${manifest_path}" "min_augur_version")"
        lib_sha256="$(sha256_file "${installed_library_path}")"
        manifest_entries+=("    {
      \"id\": \"$(json_escape "${plugin_id:-$plugin_folder}")\",
      \"folder\": \"$(json_escape "${plugin_folder}")\",
      \"name\": \"$(json_escape "${plugin_name:-$plugin_folder}")\",
      \"version\": \"$(json_escape "${plugin_version}")\",
      \"min_augur_version\": \"$(json_escape "${min_augur_version}")\",
      \"abi_version\": 7,
      \"library\": \"$(json_escape "${library_filename}")\",
      \"sha256\": \"${lib_sha256}\"
    }")
    fi

    echo "Installed ${plugin_folder} -> ${install_dir}"
    installed=$((installed + 1))
done

if [[ ${emit_manifest} -eq 1 ]]; then
    manifest_out="${dest_dir}/plugins-manifest.json"
    {
        echo "{"
        echo "  \"abi_version\": 7,"
        echo "  \"plugins\": ["
        for idx in "${!manifest_entries[@]}"; do
            if [[ ${idx} -lt $((${#manifest_entries[@]} - 1)) ]]; then
                printf '%s,\n' "${manifest_entries[$idx]}"
            else
                printf '%s\n' "${manifest_entries[$idx]}"
            fi
        done
        echo "  ]"
        echo "}"
    } > "${manifest_out}"
    echo "Wrote plugin manifest: ${manifest_out}"
fi

echo
echo "Installed ${installed} runtime plugin(s) into ${dest_dir}"
echo "Skipped ${skipped_not_runtime} non-runtime plugin(s)"
echo "Skipped ${skipped_not_built} plugin(s) without a built library in ${target_dir}"
