#!/usr/bin/env bash
# Run a command (normally target/release/media-spike) against the libVLC from
# the VLC Flatpak instead of the system one. Debian and Ubuntu build VLC with
# --disable-live555, so their libVLC cannot play rtsp:// at all.
#
#   flatpak install flathub org.videolan.VLC
#   tools/media-spike/with-flatpak-vlc.sh target/release/media-spike --compare --seconds 60
#
# The Flatpak's lib directory goes first on LD_LIBRARY_PATH. Libraries the
# Flatpak takes from its runtime and the host lacks (for example libvpx.so.11)
# are linked into a cache directory one by one; the runtime's lib directory is
# never added as a whole, so the host's libc and friends stay in use.
set -euo pipefail

APP_ID=org.videolan.VLC
[ $# -gt 0 ] || { echo "usage: $0 <command> [args...]" >&2; exit 2; }
command -v flatpak >/dev/null || { echo "flatpak is not installed" >&2; exit 1; }
app=$(flatpak info --show-location "$APP_ID" 2>/dev/null)/files \
    || { echo "$APP_ID is not installed: flatpak install flathub $APP_ID" >&2; exit 1; }
runtime_ref=$(flatpak info --show-runtime "$APP_ID")
runtime=$(flatpak info --show-location "runtime/$runtime_ref")/files
runtime_lib=$runtime/lib/$(uname -m)-linux-gnu
[ -d "$runtime_lib" ] || runtime_lib=$runtime/lib

# One cache per installed VLC commit; rebuilt automatically after an update.
commit=$(flatpak info --show-commit "$APP_ID")
shim=${XDG_CACHE_HOME:-$HOME/.cache}/media-spike/flatpak-vlc-$commit
if [ ! -f "$shim/.done" ]; then
    mkdir -p "$shim"
    find "$app/lib" -maxdepth 1 -name 'libvlc*.so*' -print0 \
        | cat - <(find "$app/lib/vlc/plugins" -name '*.so' -print0) \
        | xargs -0 env LD_LIBRARY_PATH="$app/lib:$app/lib/vlc" ldd 2>/dev/null \
        | awk '/=> not found/ { print $1 }' | sort -u \
        | while read -r soname; do
            if [ -e "$runtime_lib/$soname" ]; then
                ln -sf "$runtime_lib/$soname" "$shim/$soname"
            else
                echo "note: $soname not found in host or runtime; some VLC plugins will not load" >&2
            fi
        done
    touch "$shim/.done"
fi

# Restored for child processes (the ffmpeg engine) so they keep the host's
# FFmpeg libraries rather than the Flatpak's ones of the same soname.
export MEDIA_SPIKE_HOST_LD_LIBRARY_PATH=${LD_LIBRARY_PATH:-}
export LD_LIBRARY_PATH=$app/lib:$app/lib/vlc:$shim${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}
export VLC_PLUGIN_PATH=$app/lib/vlc/plugins
exec "$@"
