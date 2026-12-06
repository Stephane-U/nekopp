#!/bin/sh
# Copies the draft translations beside the user's settings, where the editor
# reads them.
#
#   packaging/install-translations.sh            install them
#   packaging/install-translations.sh --remove   take them back out
#
# The drafts are partial on purpose. Notepad++'s own translations cover between
# a fifth and a half of the six hundred and sixty-eight labels this editor has
# (`packaging/import-npp-localization.py` reported the count for each), and a
# catalogue falls back to English for a label it does not hold -- so a draft
# reads its own language where Notepad++ had a word and English everywhere this
# editor says something Notepad++ does not.
#
# That is why they are not compiled in. A bundled translation is a promise that
# the window is in one language, and the suite holds every bundled file to it
# (`every_bundled_language_translates_every_menu_label`). A draft installed here
# is a promise only to try, and deleting the file is the whole undo.
set -eu
cd "$(dirname "$0")"
dir="${XDG_CONFIG_HOME:-$HOME/.config}/npp/localization"

case "${1:-install}" in
    --remove|remove)
        for file in translations/*.xml; do
            rm -f "$dir/$(basename "$file")"
        done
        echo "removed the drafts from $dir"
        ;;
    *)
        mkdir -p "$dir"
        for file in translations/*.xml; do
            cp "$file" "$dir/$(basename "$file")"
        done
        echo "installed $(ls translations/*.xml | wc -l) drafts in $dir"
        ;;
esac
