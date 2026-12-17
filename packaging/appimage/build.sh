#!/usr/bin/env bash
# Builds SaveSync-<version>-x86_64.AppImage into dist/.
#
# Run it on the oldest distro you want to support (CI uses Ubuntu 22.04),
# because the AppImage needs a glibc at least as new as the one it was built
# against. On a rolling distro such as Arch, use build-in-container.sh instead.
#
# Needs: cargo, a C compiler, make, perl, curl, file.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"
ARCH="${ARCH:-x86_64}"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
DIST="$ROOT/dist"
WORK="$ROOT/packaging/appimage/build"
APPDIR="$WORK/SaveSync.AppDir"
# Lets AppImageUpdate and Gear Lever find new releases on GitHub.
UPDATE_INFO="${UPDATE_INFO:-gh-releases-zsync|Akiro-aki|dual-boot-save-sync|latest|SaveSync-*-$ARCH.AppImage.zsync}"

echo "==> Building savesync $VERSION (release)"
cargo build --release --locked -p savesync

echo "==> Assembling AppDir"
rm -rf "$APPDIR"
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share/applications" \
         "$APPDIR/usr/share/icons/hicolor/256x256/apps" "$APPDIR/usr/share/icons/hicolor/scalable/apps" \
         "$APPDIR/usr/share/metainfo"
install -m755 "$TARGET_DIR/release/savesync" "$APPDIR/usr/bin/savesync"
install -m755 packaging/appimage/AppRun "$APPDIR/AppRun"
install -m644 packaging/appimage/savesync.desktop "$APPDIR/savesync.desktop"
install -m644 packaging/appimage/savesync.desktop "$APPDIR/usr/share/applications/savesync.desktop"
install -m644 packaging/appimage/io.github.akiro_aki.savesync.metainfo.xml "$APPDIR/usr/share/metainfo/"
install -m644 assets/savesync-256.png "$APPDIR/savesync.png"
install -m644 assets/savesync-256.png "$APPDIR/usr/share/icons/hicolor/256x256/apps/savesync.png"
install -m644 assets/savesync.svg "$APPDIR/usr/share/icons/hicolor/scalable/apps/savesync.svg"
ln -sf savesync.png "$APPDIR/.DirIcon"

echo "==> Libraries the binary links to (OpenGL, X11 and Wayland come from the host at run time)"
ldd "$APPDIR/usr/bin/savesync" || true

TOOL="$WORK/appimagetool-$ARCH.AppImage"
if [ ! -x "$TOOL" ]; then
  echo "==> Downloading appimagetool"
  curl -fsSL -o "$TOOL" "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-$ARCH.AppImage"
  chmod +x "$TOOL"
fi

mkdir -p "$DIST"
OUT="$DIST/SaveSync-$VERSION-$ARCH.AppImage"
echo "==> Packing $OUT"
# Containers and CI often have no FUSE; extract-and-run avoids needing it.
( cd "$DIST" && APPIMAGE_EXTRACT_AND_RUN=1 ARCH="$ARCH" "$TOOL" --no-appstream -u "$UPDATE_INFO" "$APPDIR" "$OUT" )
echo "==> Done: $OUT"
ls -lh "$DIST"
