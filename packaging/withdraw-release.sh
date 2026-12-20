#!/bin/sh
# Takes one release down, having first put everything it holds on disk.
#
# The rule this exists for: a withdrawal names exactly one version. On
# 2026-12-20 "remove the releases with the issue" was read as twenty-seven
# releases rather than one, and twenty-seven bodies and 152 files were deleted
# with no copy taken. This script makes that shape impossible -- it takes one
# tag, refuses a second argument rather than looping, archives the release
# before touching it, and leaves the git tag alone, because the tag is what
# makes the version rebuildable.
#
# Usage: packaging/withdraw-release.sh <tag>
#
# The tag is never deleted. If the release being withdrawn is the one marked
# latest, the script says so afterwards: the site then points its "latest" at
# whatever is newest, which is not necessarily what the user meant.
set -eu
cd "$(dirname "$0")/.."

[ $# -eq 1 ] || {
    echo "usage: $0 <tag>" >&2
    echo "one version per run: name the next one separately, on purpose." >&2
    exit 2
}

tag=$1
case $tag in
v*) ;;
*) echo "$tag: a tag looks like v0.16.0" >&2; exit 2 ;;
esac

repo=Stephane-U/nekopp

echo "== archiving $tag first"
sh packaging/archive-release.sh "$tag"

echo "== deleting the release for $tag (the tag itself stays)"
python3 - "$tag" "$repo" <<'PY'
import json, os, subprocess, sys

tag, repo = sys.argv[1], sys.argv[2]
token = os.environ.get("GITHUB_TOKEN_PRO")
if not token:
    raise SystemExit("this one needs GITHUB_TOKEN_PRO")

args = ["curl", "-sS", "--http1.1", "-H", f"Authorization: Bearer {token}",
        "-H", "Accept: application/vnd.github+json"]
meta = subprocess.run(args + [f"https://api.github.com/repos/{repo}/releases/tags/{tag}"],
                      capture_output=True, text=True).stdout
rel = json.loads(meta)
if "id" not in rel:
    raise SystemExit(f"{tag}: {rel.get('message', 'not a release')}")
code = subprocess.run(args + ["-o", "/dev/null", "-w", "%{http_code}", "-X", "DELETE",
                              f"https://api.github.com/repos/{repo}/releases/{rel['id']}"],
                      capture_output=True, text=True).stdout
print(f"{tag}: HTTP {code} (release {rel['id']})")
PY

{
    printf '\n## Withdrawn %s -- %s\n\n' "$tag" "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
    printf 'Archived first in `planning/releases/%s/` (body, metadata and the\n' "$tag"
    printf 'asset bytes, each checked against its digest). The git tag stays.\n'
} >> planning/withdrawn-releases.md

echo "== what the site says now"
sh packaging/check-releases.sh || true
