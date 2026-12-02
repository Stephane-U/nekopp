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

set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
out="${1:-$root/dist}"

cd "$root"

echo "==> building the package"
# The build-dependency check wants `cargo` and `rustc` as dpkg packages, and a
# rustup install is neither: a machine that builds with one says
# `DEB_BUILD_FLAGS=-d`, which skips the check and nothing else. It is a
# variable rather than a flag in this line so that the default still refuses a
# machine that is missing a dependency in earnest.
# shellcheck disable=SC2086
dpkg-buildpackage -b -us -uc ${DEB_BUILD_FLAGS:-}

echo "==> collecting artefacts"
mkdir -p "$out"
src="$(dpkg-parsechangelog -S Source)"
version="$(dpkg-parsechangelog -S Version)"
arch="$(dpkg-architecture -q DEB_HOST_ARCH)"
for ext in buildinfo changes; do
    mv -f "$root/../${src}_${version}_${arch}.${ext}" "$out/" 2>/dev/null || true
done
shopt -s nullglob
for deb in "$root"/../*.deb; do
    mv -f "$deb" "$out/"
done
echo "==> done"
ls -lh "$out"/*.deb
