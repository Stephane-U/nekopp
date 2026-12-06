#!/usr/bin/env bash
# Neko++ -- a GPU-rendered text editor.
# Copyright (C) 2026 Stéphane Urdy
#
# This program is free software: you can redistribute it and/or modify it under
# the terms of the GNU General Public License as published by the Free Software
# Foundation, version 3 of the License.
#
# This program is distributed in the hope that it will be useful, but WITHOUT
# ANY WARRANTY; without even the implied warranty of MERCHANTABILITY or FITNESS
# FOR A PARTICULAR PURPOSE. See the GNU General Public License for more
# details.
#
# You should have received a copy of the GNU General Public License along with
# this program. If not, see <https://www.gnu.org/licenses/>.

# Builds a self-contained AppImage.
#
# An AppImage is a squashfs image with a fixed layout: `AppRun` at the root, the
# program under `usr/bin`, a `.desktop` file and an icon beside it. The runtime
# mounts the image and runs `AppRun`, so nothing is installed and nothing is
# unpacked — the file is the program.
#
# The binary is statically linked against everything it can be. What it cannot
# avoid is the graphics stack: Vulkan, X11, and the C library are the host's
# business, and every desktop that can run a game can run this.
#
# Usage: packaging/build-appimage.sh [output-dir]

set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
out="${1:-$root/dist}"
here="$root/packaging"
appdir="$root/target/appimage/npp.AppDir"

export PATH=/opt/DEV/rust/cargo/bin:$PATH

echo "==> building release binaries"
cargo build --release --manifest-path "$root/Cargo.toml" \
    --bin npp --bin npp-tui --bin npp-mcp

echo "==> assembling AppDir"
rm -rf "$appdir"
mkdir -p "$appdir/usr/bin" "$appdir/usr/share/applications" \
    "$appdir/usr/share/icons/hicolor/256x256/apps" \
    "$appdir/usr/share/licenses/npp"
install -m 755 "$root/target/release/npp" "$appdir/usr/bin/npp"
install -m 755 "$root/target/release/npp-tui" "$appdir/usr/bin/npp-tui"
install -m 755 "$root/target/release/npp-mcp" "$appdir/usr/bin/npp-mcp"
# The translations, in the layout the editor looks for: `bin/npp` reads
# `../share/npp/localization`, which is where a package puts data.
mkdir -p "$appdir/usr/share/npp/localization"
install -m 644 "$root"/localization/*.xml "$appdir/usr/share/npp/localization/"
install -m 755 "$here/AppRun" "$appdir/AppRun"
install -m 644 "$here/npp.desktop" "$appdir/npp.desktop"
install -m 644 "$here/npp.desktop" "$appdir/usr/share/applications/npp.desktop"
install -m 644 "$here/npp-256.png" "$appdir/npp.png"
install -m 644 "$here/npp-256.png" \
    "$appdir/usr/share/icons/hicolor/256x256/apps/npp.png"
install -m 644 "$root/LICENSE" "$appdir/usr/share/licenses/npp/LICENSE"
ln -sf npp.png "$appdir/.DirIcon"

echo "==> fetching appimagetool"
tool="$root/target/appimagetool-x86_64.AppImage"
if [ ! -x "$tool" ]; then
    curl -sSL -o "$tool" \
        https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage
    chmod +x "$tool"
fi

echo "==> packing"
# The file keeps the name the release gives it, without the version, because
# that name is what the update information points at and what a reader's copy
# stays called after an update. The version is in the tag, and the binaries
# print it.
version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)"
image="$out/npp-x86_64.AppImage"
mkdir -p "$out"
# The update information names the release asset, so AppImageUpdate resolves
# `latest` on GitHub and fetches a delta rather than the whole image. It is
# embedded at build time; an image built without it cannot update itself.
# appimagetool writes the .zsync beside the image only when zsyncmake is on the
# PATH, which is the zsync package.
# --appimage-extract-and-run avoids needing FUSE, which is often missing in
# containers and on minimal desktops. The tool writes the .zsync into the
# directory it runs in, not beside the image, so it runs in the output directory.
(
    cd "$out"
    ARCH=x86_64 "$tool" --appimage-extract-and-run \
        --no-appstream \
        -u "gh-releases-zsync|Stephane-U|nekopp|latest|npp-x86_64.AppImage.zsync" \
        "$appdir" "$image"
)

echo "==> done ($version)"
ls -lh "$image"
if [ -f "$image.zsync" ]; then
    ls -lh "$image.zsync"
else
    echo "==> no .zsync beside it, so this image cannot update itself" >&2
    echo "    install zsync (which brings zsyncmake) and build again" >&2
fi
