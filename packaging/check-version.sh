#!/bin/sh
# Neko++ -- a GPU-rendered text editor.
# Copyright (C) 2026 Stéphane Urdy
#
# This program is free software: you can redistribute it and/or modify it under
# the terms of the GNU General Public License as published by the Free Software
# Foundation, version 3 of the License.
#
# This program is distributed in the hope that it will be useful, but WITHOUT
# ANY WARRANTY; without even the implied warranty of MERCHANTABILITY or
# FITNESS FOR A PARTICULAR PURPOSE. See the GNU General Public License for
# more details.
#
# You should have received a copy of the GNU General Public License along with
# this program. If not, see <https://www.gnu.org/licenses/>.

# Checks that every place naming this release names the same one.
#
# Four files say what version the tree is: the workspace `Cargo.toml` (which the
# binaries print), `Cargo.lock` (which `cargo build` rewrites after a bump and
# which a release commit has to carry, or the tarball disagrees with itself),
# `debian/changelog` (which the package is named after), and the line under the
# title in `README.md`, which is the one a person reads first and therefore the
# one that goes stale first.
#
# Both of the last two went stale: 0.17.2 and 0.17.3 shipped with
# `Version 0.17.1. Linux.` in the README, and 0.17.3's commit carried a
# `Cargo.lock` that still named 0.17.2. Neither a build nor a test notices, which
# is why this is a script.
#
# Run it before the commit that names a release:
#
#     packaging/check-version.sh
#
# Exit 0 when the three agree, 1 with the disagreement named when they do not.

set -eu
cd "$(dirname "$0")/.."

cargo=$(sed -n 's/^version = "\([0-9][^"]*\)"$/\1/p' Cargo.toml | head -1)
# The lockfile's own entry for a workspace crate, which cargo keeps beside the
# dependency graph.
lock=$(sed -n '/^name = "nn-core"$/{n;s/^version = "\([0-9][^"]*\)"$/\1/p;}' Cargo.lock | head -1)
debian=$(dpkg-parsechangelog -S Version | sed 's/-[0-9]*$//')
readme=$(sed -n 's/^Version \([0-9][0-9.]*\)\. Linux\.$/\1/p' README.md | head -1)

if [ -z "$cargo" ] || [ -z "$lock" ] || [ -z "$debian" ] || [ -z "$readme" ]; then
    echo "check-version: could not read a version" >&2
    echo "  Cargo.toml        ${cargo:-<none>}" >&2
    echo "  Cargo.lock        ${lock:-<none>} (looked for the nn-core entry)" >&2
    echo "  debian/changelog  ${debian:-<none>}" >&2
    echo "  README.md         ${readme:-<none>} (expected a line: Version X.Y.Z. Linux.)" >&2
    exit 1
fi

status=0
for pair in "Cargo.lock:$lock" "debian/changelog:$debian" "README.md:$readme"; do
    where=${pair%:*}
    there=${pair#*:}
    [ "$cargo" = "$there" ] || {
        echo "check-version: Cargo.toml says $cargo, $where says $there" >&2
        status=1
    }
done

if [ "$status" -eq 0 ]; then
    echo "check-version: $cargo, in Cargo.toml, Cargo.lock, debian/changelog and README.md"
fi
exit "$status"
