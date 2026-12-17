#!/usr/bin/env bash
# Build a portable package of the viewer for the host platform (task 9.2).
#
#   scripts/package.sh            -> dist/swann-dvr-viewer-<version>-<target>.{zip|tar.gz} + .sha256
#
# Needs: Rust (stable), cargo-about (`cargo install cargo-about --locked --features cli`),
# and on Windows either 7-Zip or PowerShell for the ZIP. Nothing else is bundled: video
# decoding (OpenH264) is compiled into the executable and the Linux credential store is
# reached over D-Bus by pure Rust code.
set -euo pipefail
cd "$(dirname "$0")/.."

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
target=$(rustc -vV | sed -n 's/^host: //p')
name="swann-dvr-viewer-${version}-${target}"
stage="dist/${name}"

case "$target" in
  *windows*) exe=".exe" ;;
  *) exe="" ;;
esac

if ! cargo about --version >/dev/null 2>&1; then
  echo "cargo-about is required for the licence notices:" >&2
  echo "  cargo install cargo-about --locked --features cli" >&2
  exit 1
fi

echo "==> building viewer ${version} for ${target}"
cargo build --release --locked -p viewer

rm -rf "$stage" "dist/${name}.zip" "dist/${name}.tar.gz" "dist/${name}".*.sha256
mkdir -p "$stage"
cp "target/release/viewer${exe}" "${stage}/swann-dvr-viewer${exe}"
cp README.md LICENSE-MIT LICENSE-APACHE "$stage/"
cp docs/packaging/NOTICE.md "$stage/NOTICE.md"
echo "==> generating third-party licence notices"
cargo about generate --fail -m apps/viewer/Cargo.toml about.hbs -o "${stage}/THIRD-PARTY-LICENSES.html"

case "$target" in
  *windows*)
    archive="dist/${name}.zip"
    # 7-Zip and PowerShell 7 write portable "/" paths; Windows PowerShell 5 is the fallback.
    if command -v 7z >/dev/null 2>&1; then
      (cd dist && 7z a -tzip -bso0 "${name}.zip" "${name}")
    elif command -v pwsh >/dev/null 2>&1; then
      pwsh -NoProfile -Command \
        "Compress-Archive -Path 'dist/${name}' -DestinationPath '${archive}' -Force"
    else
      powershell -NoProfile -Command \
        "Compress-Archive -Path 'dist/${name}' -DestinationPath '${archive}' -Force"
    fi
    ;;
  *)
    cp packaging/linux/swann-dvr-viewer.desktop "$stage/"
    cp assets/icon.svg "$stage/swann-dvr-viewer.svg"
    cp assets/icon-256.png "$stage/swann-dvr-viewer.png"
    archive="dist/${name}.tar.gz"
    tar -C dist -czf "$archive" "$name"
    ;;
esac

(cd dist && sha256sum "$(basename "$archive")" > "$(basename "$archive").sha256")
echo "==> ${archive}"
cat "${archive}.sha256"
