#!/usr/bin/env bash
set -euo pipefail
# shellcheck source=linux/common.sh
source "$(dirname -- "${BASH_SOURCE[0]}")/common.sh"

mode=play
print_env=0
game=
while (($#)); do
    case $1 in
        --dry-run|--config)
            [[ $mode == play ]] || die 'Choose either --dry-run or --config.'
            mode=${1#--} ;;
        --print-env) print_env=1 ;;
        -h|--help)
            echo 'Usage: bash linux/run.sh [--print-env] [--dry-run] GAME_EXE_OR_DIR [-- bwcompat run options...]'
            echo '       bash linux/run.sh [--print-env] --config'
            echo 'Only --print-env skips Wine/Proton. --dry-run loads the title and stops after import binding.'
            exit 0 ;;
        --) shift; break ;;
        -*) die "Unknown option $1. Put bwcompat run options after --." ;;
        *) [[ -z $game ]] || die 'Pass one game path.'; game=$1 ;;
    esac
    shift
done

if [[ $mode == config ]]; then
    [[ -z $game && $# == 0 ]] || die '--config takes no game path or additional arguments.'
    args=(config)
else
    # Only the wrapper controls execution. The second separator belongs to
    # clap and everything beyond it is a literal argument for the title.
    for arg in "$@"; do
        [[ $arg != -- ]] || break
        [[ $arg != --execute && $arg != --execute=* ]] || die 'Do not forward --execute. Omit --dry-run to play.'
    done
    game=${game:-${BWCOMPAT_GAME_EXE:-}}
    [[ -n $game ]] || die 'Pass the game executable or folder, or set BWCOMPAT_GAME_EXE.'
    if [[ -d $game ]]; then
        [[ -f $game/game_scarlett_master.exe ]] || game=$game/game
        game=$game/game_scarlett_master.exe
    fi
    [[ -f $game && -r $game ]] || die "Game executable missing or unreadable: $game"
    game=$(linux_path "$game")
    args=(run "$(wine_path "$game")")
    if [[ $mode == play ]]; then args+=(--execute); fi
    args+=("$@")
fi

preflight
export BWCOMPAT_DATA_DIR BWCOMPAT_CACHE_DIR BWCOMPAT_SHADER_REPLACE
BWCOMPAT_DATA_DIR=$(wine_path "$data")
BWCOMPAT_CACHE_DIR=$(wine_path "$cache")
BWCOMPAT_SHADER_REPLACE=$(wine_path "$shaders")
# Explicit optional runtime folders and key bindings use Windows paths
# inside the CLI. Keep already translated Windows overrides intact.
extra_paths=()
for key in BWCOMPAT_FSR_PATH BWCOMPAT_DLSS_PATH BWCOMPAT_STREAMLINE_DIR BWCOMPAT_XESS_PATH BWCOMPAT_SDL_PATH BWCOMPAT_MODS_DIR BWCOMPAT_MNK_BINDINGS; do
    value=${!key:-}
    [[ $value == /* ]] || continue
    path=$(linux_path "$value")
    if [[ $key == BWCOMPAT_MNK_BINDINGS ]]; then
        extra_paths+=("$(dirname -- "$path")")
    else
        extra_paths+=("$path")
    fi
    mapped=$(wine_path "$path")
    export "$key=$mapped"
done
export VKD3D_CONFIG=${VKD3D_CONFIG-pipeline_library_app_cache,no_descriptor_heap}
if [[ $runner == proton ]]; then
    export STEAM_COMPAT_INSTALL_PATH=${STEAM_COMPAT_INSTALL_PATH:-$bin}
    expose_paths "$bin" "$shaders" "$data" "$cache" "$WINEPREFIX" "${extra_paths[@]}"
    if [[ -n $game ]]; then expose_paths "$(dirname -- "$game")"; fi
else
    export WINEDLLOVERRIDES="${WINEDLLOVERRIDES:+$WINEDLLOVERRIDES;}d3d12,d3d12core,dxgi=n"
fi
export WINEDLLOVERRIDES="${WINEDLLOVERRIDES:+$WINEDLLOVERRIDES;}d3dcompiler_47=n"
# Pass a Windows path to avoid GE-Proton routing the CLI via a GUI shim
# which loses stdout and the process exit status.
cmd=("$command_path" "$(wine_path "$bin/$exe")" "${args[@]}")
if ((print_env)); then
    printf 'Runner=%s\nWINEPREFIX=%s\nBWCOMPAT_DATA_DIR=%s\nBWCOMPAT_CACHE_DIR=%s\nBWCOMPAT_SHADER_REPLACE=%s\n' \
        "$runner" "$WINEPREFIX" "$BWCOMPAT_DATA_DIR" "$BWCOMPAT_CACHE_DIR" "$BWCOMPAT_SHADER_REPLACE"
    if [[ $runner == proton ]]; then printf 'PROTONPATH=%s\n' "$PROTONPATH"; fi
    if [[ -n ${BWCOMPAT_FSR_PATH:-} ]]; then printf 'BWCOMPAT_FSR_PATH=%s\n' "$BWCOMPAT_FSR_PATH"; fi
    printf '%q ' "${cmd[@]}"
    printf '\n'
    exit 0
fi
mkdir -p -- "$data" "$cache" "$WINEPREFIX"
cd -- "$data"
exec "${cmd[@]}"
