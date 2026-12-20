#!/bin/sh
# Says whether the site presents the releases in the order a reader expects.
#
# GitHub decides two things by itself and gets both wrong for a bulk edit: the
# list order (newest *created* first) and "latest" (the newest created entry
# unless one is flagged). Recreating a set of releases in descending version
# order therefore put 0.3.0 on top, and the badge with it -- which is what
# happened on 2026-12-20, after the withdrawal that should not have happened.
# A pass that touches the releases runs this afterwards and reads the answer.
#
# Checks, in the order they matter:
#
#   1. `releases/latest` is the highest version there is
#   2. the first entry of the list is that same version
#   3. the whole list runs newest to oldest, not by creation date
#   4. every release carries an AppImage and a deb, so a page is not a promise
#      of a file that is not there
#
# Usage: packaging/check-releases.sh
#        packaging/check-releases.sh --selftest
#
# Exit 0 when all four hold, 1 with one line per thing that does not. The
# self-test runs the same checks over two canned answers -- the good order and
# the 0.3.0-on-top order -- because a check that cannot fail says nothing.
set -eu
cd "$(dirname "$0")/.."

exec python3 - "$@" <<'PY'
import json
import os
import re
import subprocess
import sys

REPO = "Stephane-U/nekopp"


def get(url):
    # `-L` because an asset URL answers 302 to a signed host, and `-f`
    # so an error page is a failure here rather than bytes on disk.
    args = ["curl", "-sS", "-L", "-f", "--http1.1",
            "-H", "Accept: application/vnd.github+json"]
    token = os.environ.get("GITHUB_TOKEN_PRO")
    if token:
        args += ["-H", f"Authorization: Bearer {token}"]
    r = subprocess.run(args + [url], capture_output=True, text=True)
    if r.returncode != 0:
        raise SystemExit(f"{url}: {r.stderr.strip()}")
    return json.loads(r.stdout)


def version(tag):
    return tuple(int(part) for part in re.findall(r"\d+", tag))


def check(releases, latest):
    """Every way the site can present the wrong thing, as a list of sentences."""
    problems = []
    published = [r for r in releases if not r["draft"] and not r["prerelease"]]
    if not published:
        return ["no release is published at all"]
    newest = max(published, key=lambda r: version(r["tag_name"]))
    if latest.get("tag_name") != newest["tag_name"]:
        problems.append(
            f'latest is {latest.get("tag_name")}, the highest version is '
            f'{newest["tag_name"]} -- set make_latest on it'
        )
    if releases[0]["tag_name"] != newest["tag_name"]:
        problems.append(
            f"the list opens with {releases[0]['tag_name']}, not {newest['tag_name']}"
        )
    order = [r["tag_name"] for r in releases]
    if order != sorted(order, key=version, reverse=True):
        problems.append("the list is not in version order: " + " ".join(order))
    for release in releases:
        names = {a["name"] for a in release["assets"]}
        if not any(n.startswith("npp") and n.endswith(".AppImage") for n in names):
            problems.append(f"{release['tag_name']}: no AppImage")
        if not any(n.endswith(".deb") for n in names):
            problems.append(f"{release['tag_name']}: no .deb")
    return problems


def selftest():
    def release(tag, assets=("npp-x86_64.AppImage", "npp_1_amd64.deb")):
        return {"tag_name": tag, "draft": False, "prerelease": False,
                "assets": [{"name": name} for name in assets]}

    good = [release("v0.16.1"), release("v0.14.5"), release("v0.3.0")]
    cases = [
        ("the shipped order", good, {"tag_name": "v0.16.1"}, []),
        ("0.3.0 recreated last", [release("v0.3.0"), release("v0.16.1")],
         {"tag_name": "v0.3.0"},
         ["latest is v0.3.0", "the list opens with v0.3.0",
          "the list is not in version order"]),
        ("a release with no file", [release("v0.16.1", assets=())],
         {"tag_name": "v0.16.1"}, ["no AppImage", "no .deb"]),
    ]
    broken = 0
    for name, releases, latest, expected in cases:
        found = check(releases, latest)
        missing = [want for want in expected if not any(want in got for got in found)]
        if missing:
            print(f"selftest: {name}: {missing} not reported: {found}", file=sys.stderr)
            broken += 1
        elif not expected and found:
            print(f"selftest: {name}: reported {found}", file=sys.stderr)
            broken += 1
        else:
            print(f"selftest: {name}: as expected")
    return 1 if broken else 0


if sys.argv[1:] == ["--selftest"]:
    sys.exit(selftest())

releases, page = [], 1
while True:
    batch = get(f"https://api.github.com/repos/{REPO}/releases?per_page=100&page={page}")
    if not isinstance(batch, list) or not batch:
        break
    releases += batch
    page += 1
latest = get(f"https://api.github.com/repos/{REPO}/releases/latest")

problems = check(releases, latest)
order = [r["tag_name"] for r in releases]
print(f"{len(releases)} releases")
print(f"  latest: {latest.get('tag_name')}")
print(f"  order: " + " ".join(order[:4]) + (" ..." if len(order) > 4 else ""))
for problem in problems:
    print(f"  NOT RIGHT: {problem}", file=sys.stderr)
sys.exit(1 if problems else 0)
PY
