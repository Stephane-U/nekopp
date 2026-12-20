#!/bin/sh
# Copies down everything a release exists only on GitHub for.
#
# A release is three things: a body nobody has a second copy of, a set of files
# nobody has a second copy of, and a tag, which is the only part git keeps. On
# 2026-12-20 a release entry was deleted with no copy taken, and the prose was
# gone: GitHub keeps no history of a deleted body, and a deleted asset cannot be
# fetched back either. So nothing is deleted before it is here.
#
# What lands under planning/releases/<tag>/:
#
#   release.json   the API's answer, so the original name, date and digests sit
#                  on disk rather than in a conversation
#   body.md        the notes, which is the part that was lost
#   assets.json    the file list the API reported, digests included
#   assets/        every file, each checked against that digest
#
# Usage: packaging/archive-release.sh [--body-only] <tag> [<tag>...]
#
# `--body-only` takes the notes and the metadata and leaves the files, which is
# what a whole history is archived with: the bodies are the part nothing can
# rebuild, and the bytes are one `git archive` and one build away from their tag.
#
# Needs curl and python3; `GITHUB_TOKEN_PRO` is used when it is set, which is
# only needed to stay above the anonymous rate limit.
set -eu
cd "$(dirname "$0")/.."

[ $# -ge 1 ] || { echo "usage: $0 <tag> [<tag>...]" >&2; exit 2; }

exec python3 - "$@" <<'PY'
import hashlib
import json
import os
import subprocess
import sys

REPO = "Stephane-U/nekopp"
DIR = "planning/releases"


def get(url, path=None):
    # `-L` because an asset URL answers 302 to a signed host, and `-f`
    # so an error page is a failure here rather than bytes on disk.
    args = ["curl", "-sS", "-L", "-f", "--http1.1",
            "-H", "Accept: application/vnd.github+json"]
    token = os.environ.get("GITHUB_TOKEN_PRO")
    if token:
        args += ["-H", f"Authorization: Bearer {token}"]
    if path:
        args += ["-o", path]
    r = subprocess.run(args + [url], capture_output=True, text=True)
    if r.returncode != 0:
        raise SystemExit(f"{url}: {r.stderr.strip()}")
    return r.stdout


args = sys.argv[1:]
body_only = bool(args) and args[0] == "--body-only"
if body_only:
    args = args[1:]

for tag in args:
    out = os.path.join(DIR, tag)
    subprocess.run(["rm", "-rf", out], check=True)
    os.makedirs(os.path.join(out, "assets"))

    meta = os.path.join(out, "release.json")
    get(f"https://api.github.com/repos/{REPO}/releases/tags/{tag}", meta)
    rel = json.load(open(meta))
    if "tag_name" not in rel:
        raise SystemExit(f"{tag}: {rel.get('message', 'not a release')}")

    body = rel.get("body") or ""
    open(os.path.join(out, "body.md"), "w").write(body)
    json.dump(rel["assets"], open(os.path.join(out, "assets.json"), "w"), indent=1)
    print(f"{tag}: body {len(body)} bytes, {len(rel['assets'])} assets")
    if body_only:
        continue

    for asset in rel["assets"]:
        name = asset["name"]
        path = os.path.join(out, "assets", name)
        get(asset["browser_download_url"], path)
        digest = hashlib.sha256(open(path, "rb").read()).hexdigest()
        want = (asset.get("digest") or "").replace("sha256:", "")
        if want and digest != want:
            raise SystemExit(
                f"{name}: digest {digest[:16]} is not the {want[:16]} GitHub reports"
            )
        print(f"  {name} {asset['size']} bytes")
PY
