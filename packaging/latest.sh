#!/bin/sh
# Puts the newest build where it can be run without thinking about profiles.
#
# The shipped profile is `lto = "fat"` and `codegen-units = 1`, so this is one
# core for minutes: run it from the background runner, not from a shell that
# times out, and never pass `-j`. `latest_version/` is git-ignored; it is a copy
# of what `target/release` holds, with the commit it came from written beside it
# so a binary on disk can be told from the tree it claims to be.
set -eu
cd "$(dirname "$0")/.."

cargo build --release --offline

mkdir -p latest_version
for bin in npp npp-tui npp-mcp; do
    # Unlink first: `cp` writes into the existing file, and the kernel refuses
    # that with "Fichier texte occupe" (ETXTBSY) while a copy of that binary is
    # running -- which is the normal case for `latest_version/npp`. Removing the
    # name leaves the running process on the old inode and gives the copy a new
    # one, so a session open in the editor does not block the refresh.
    rm -f "latest_version/$bin"
    cp "target/release/$bin" "latest_version/$bin"
done

# The translations travel beside the binaries rather than inside them: the
# editor looks in `<its own directory>/localization` before its configuration
# directory, so a copy here is the one it reads.
rm -rf latest_version/localization
cp -r localization latest_version/localization

{
    printf 'version %s\n' "$(./latest_version/npp --version | head -1)"
    printf 'commit  %s %s\n' "$(git rev-parse --short HEAD)" "$(git log -1 --pretty=%s)"
    printf 'built   %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
} > latest_version/VERSION

chmod +x latest_version/npp latest_version/npp-tui latest_version/npp-mcp
cat latest_version/VERSION
