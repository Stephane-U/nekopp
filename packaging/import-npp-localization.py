#!/usr/bin/env python3
"""Turns a Notepad++ localization into one this editor reads.

    packaging/import-npp-localization.py english.xml hungarian.xml \
        --out localization/hungarian.xml

Notepad++ keys its files by `menuId` and this editor keys its own by the English
label, so the two are joined the way `nn_shared::i18n` joins a legacy pair: by
reading `english.xml` beside the translation and taking the English name each id
stands for.  The keys this editor has and Notepad++ does not -- its dialogs, its
panels, its own commands -- are left out rather than guessed: the catalogue falls
back to English for a key that is not there, so a partial file is a working file
and the report says how much of it landed.

The output is written only if it parses as a language, which is what `--check`
reports.  Nothing here touches the tree unless `--out` names a path in it.
"""

import argparse
import re
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LOCALIZATION = ROOT / "localization"

# An ampersand that marks the letter a menu draws underlined, as opposed to one
# that is part of the label.
ACCEL = re.compile(r"&(?=[^\s])")

# File names whose words do not read as a language name. Notepad++ labels the
# rest of them itself; these are the ones it leaves to the file name.
NAMES = {
    "spanish-ar": "Spanish (Arabic)",
}


def normalise(text):
    """The label as a key: no accelerators, no trailing dots, lower case.

    Only an `&` in front of a letter is the accelerator marker Notepad++ puts
    in a menu label; the ampersand in `Ignore Case & Whole Word` is a word, and
    both sides keep it so the two spellings still meet.
    """
    return ACCEL.sub("", text).replace("...", "").strip().lower()


def items(path):
    """(parent tag, first attribute, name) for every `<Item>` in `path`."""
    tree = ET.parse(path)
    found = []
    for parent in tree.iter():
        for child in parent:
            if child.tag != "Item":
                continue
            name = child.get("name")
            if name is None:
                continue
            ident = child.get("menuId") or child.get("id")
            if ident is None:
                continue
            found.append((parent.tag, ident, name))
    return found


def english_names(path):
    """(section, id) -> the English label that id stands for."""
    return {(section, ident): name for section, ident, name in items(path)}


def our_keys():
    """The labels this editor translates: the keys of a bundled file."""
    sample = sorted(LOCALIZATION.glob("*.xml"))[0]
    text = sample.read_text(encoding="utf-8")
    return re.findall(r'<Item id="([^"]*)"', text)


def build(english, target, keys):
    by_id = english_names(english)
    translated = {}
    for section, ident, name in items(target):
        english_name = by_id.get((section, ident))
        if english_name is None:
            continue
        translated.setdefault(normalise(english_name), name)
    rows = []
    for key in keys:
        value = translated.get(normalise(key))
        if value is None or value == key:
            continue
        rows.append((key, value))
    return rows


def header(target, out_name):
    """The native name and the English one, from the file or from its name.

    Notepad++ does not label every file in English -- `hongKongCantonese.xml` has
    a native name and nothing else -- so the name a reader sees in the menu comes
    from the name the file is written under: `hong-kong-cantonese.xml` reads
    `Hong Kong Cantonese`. The source's own spelling is no help there, because
    Notepad++ runs its words together.
    """
    tree = ET.parse(target)
    stem = Path(out_name).stem
    fallback = NAMES.get(stem) or " ".join(
        word.capitalize() for word in re.split(r"[-_]", stem)
    )
    for element in tree.iter("Native-Langue"):
        return element.get("name") or "", element.get("english") or fallback
    return "", fallback


def escape(text):
    return (
        text.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;").replace('"', "&quot;")
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("english", type=Path, help="Notepad++'s english.xml")
    parser.add_argument("target", type=Path, help="the translation to import")
    parser.add_argument("--out", type=Path, help="where to write; default is stdout")
    args = parser.parse_args()

    keys = our_keys()
    rows = build(args.english, args.target, keys)
    file = (args.out.name if args.out else args.target.name).lower()
    native, english = header(args.target, file)
    body = [
        '<?xml version="1.0" encoding="UTF-8" ?>\n',
        f"<!-- {english or native} ({native}), imported from Notepad++'s\n"
        f"     {args.target.name} by packaging/import-npp-localization.py.\n"
        f"     {len(rows)} of {len(keys)} labels are translated; the rest read\n"
        "     English, which is what a catalog does with a key it does not hold. -->\n",
        "<NotepadPlus>\n",
        f'    <Native-Langue name="{escape(native)}" english="{escape(english)}" '
        f'filename="{escape(file)}">\n',
        "        <Menu>\n",
        "            <Main>\n",
    ]
    for key, value in rows:
        # The accelerator marker is Notepad++'s: this editor draws a label as it
        # stands, so a `&` left in would be an ampersand on screen.
        body.append(
            f'                <Item id="{escape(key)}" name="{escape(ACCEL.sub("", value))}"/>\n'
        )
    body += ["            </Main>\n", "        </Menu>\n", "    </Native-Langue>\n", "</NotepadPlus>\n"]
    text = "".join(body)

    # A file the parser refuses is a file that does nothing; say so before it is
    # written rather than after the editor has failed to read it.
    ET.fromstring(text)
    if args.out is None:
        sys.stdout.write(text)
    else:
        args.out.write_text(text, encoding="utf-8")
    report = f"{args.target.name}: {len(rows)} of {len(keys)} labels translated"
    print(report, file=sys.stderr)


if __name__ == "__main__":
    main()
