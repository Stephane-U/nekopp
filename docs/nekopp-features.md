# Neko++ Feature Reference

Every feature the editor has, where it lives, and what it does. The inventory is
taken from the source: the menu tree in `crates/nn-app/src/menu.rs`, the default
keymap in `crates/nn-app/src/keymap.rs`, and one section per subsystem, each
written against the module that implements it.

## About This Document

Neko++ is a Notepad++ workalike for Linux, written in Rust, with a GPU renderer
and a software fallback behind the same interface. There are three programs
built from one workspace, `nn`: `npp` is the window, `npp-tui` is the same
editor drawn in characters, and `npp-mcp` serves this document and the editor's
commands over the Model Context Protocol. `nn-core` holds the document model,
the lexers, the search engine and the pure logic, `nn-app` holds the window, the
renderer and the widgets, `nn-tui` the cell grid and the escape sequences, and
`nn-shared` the decisions both front-ends make -- the action table, the menu
tree, the keymap, the settings list and the sentences on the status bar.

Neko++ is written and maintained by Stéphane Urdy, who wrote this reference as
well. The copyright line at the top of every source file names him, and the
program is under the GNU General Public License, version 3.

This document is the source of truth for the feature inventory, and it is also
served, section by section, by the `npp-mcp` Model Context Protocol server that
ships beside it (`crates/nn-mcp`). That is why the headings are stable and why
every menu row appears literally, with its label and its shortcut: a reader
looking for "Sort Lines By Length Ascending" should find that exact string.

Three rules were followed while writing it.

- A row that exists in the menu is listed, even when the row does something
  small. The menu is the contract.
- A feature that is deliberately absent is listed too, in "Deliberate
  Omissions", with the reason. An editor that silently lacks a row is harder to
  trust than one that says why.
- Where the editor deviates from Notepad++, the deviation is named. A clone that
  pretends to be identical is a clone whose users cannot tell a bug from a
  decision.

Counts quoted in this document are counts of things in the source, not
estimates: 147 built-in languages, 41 single-byte code pages in 13 character-set
groups, 50 theme choices, 74 default key bindings, 23 bundled localisations, 16
style slots, and 13 top-level menus.

## Overview

Neko++ opens text files, edits them, and puts them back on disk. That sentence
describes a hundred editors, so the interesting part is what sits underneath it.

### The shape of the program

Two crates, one binary.

- `nn-core` is the editor without a window: a rope-backed document, the caret
  and selection model, undo, search, folding, lexers, code pages, printing
  layout and the WebAssembly plugin interpreter. It has no GPU, windowing or
  event-loop dependency, which is what lets it be tested properly.
- `nn-app` is everything that needs a screen: the wgpu renderer, the widgets
  drawn in an overlay pass, the menu bar, the dialogs, the file browser, the
  session, the settings, and the dispatcher that turns a menu click into an
  editor call.

The split is not decoration. Every behaviour with a decision in it lives in a
library module with tests; `main.rs` is a thin shell that owns the winit event
loop and the GPU surface, and it is the only file in the tree without a test
module.

### Rendering

Text is shaped by cosmic-text and drawn through glyphon on wgpu. Shaped lines
are cached per line and invalidated by edit, so a frame that scrolls reuses
every glyph run it can. Rectangles -- the caret, selections, the current-line
band, the gutter, fold markers -- go through an instanced quad renderer. Icons
are vector paths flattened and rasterised once into an alpha atlas rather than
loaded as bitmaps.

Shaping is bounded by the pane, not by the line. An unwrapped line is shaped only
as far as it can be drawn -- the columns on screen plus a margin -- and reshaped
when the scroll leaves that window, so one record of thirty thousand characters
in a log costs what a line of code does. The cost of a frame follows the size of
the screen, not the length of the longest line in the file. A line indented with
tabs, or holding characters wider than a column, is laid out from its start and
cut at the right edge instead, because neither can be placed by counting columns.

The window is drawn on demand rather than on a clock. Coming back to the front,
or regaining the focus after another application had it, draws one frame, so the
pane shows the editor as it is rather than as the compositor remembered it.

The GPU is the primary path, not the only one. `npp --software` selects the
software rasteriser for machines with no usable adapter, remote sessions and
containers; both backends draw the same scene.

### Footprint and speed

The design target is an editor that starts in well under a second and stays
responsive on files far larger than a screen. Four decisions carry most of
that: the document is a rope, so an insert in the middle of a 200 MB file does
not copy it; highlighting and folding are incremental and stop as soon as their
state converges with what is already stored; the view keeps a per-line shaping
cache instead of re-shaping the visible page every frame; and a file is read on
a thread, with its first megabyte on screen in under ten milliseconds whatever
the file's size, so the tab is readable long before the read is done.

### Compatibility

Notepad++ is the reference for behaviour and for the shape of the menus. The
editor reads Notepad++'s `config.xml`, `shortcuts.xml`, `stylers.xml` and
`userDefineLang.xml`, and it reads Notepad++'s localisation files. It writes
`shortcuts.xml` back. Compatibility is behavioural, not binary: plugins are
WebAssembly, not DLLs, and the reason is in "Plugins".

## Installing and Running

Each Neko++ front-end is a single binary. There is no data directory to install
beside it, no runtime to satisfy and no service to start; the translations and
the Hangul font are compiled in.

### The package and the AppImage

Both ways of installing carry the same three programs, each with its man page:
`npp` is the window, `npp-tui` the same editor in a terminal, and `npp-mcp` this
document and the editor's commands served over MCP.

The Debian package, `npp`, is one file. Installing it puts the three on the
path, and a terminal is as good a place to start from as a file manager.

The AppImage is one file too, and a shell chooses which program starts. With no
argument the image starts the window; `--tui` starts the terminal editor and
`--mcp` the server. A link named after one of them starts that one with no flag
at all, because the runtime hands the shell the name the image was called by:

```sh
ln -s npp-x86_64.AppImage npp-tui
./npp-tui some/file.txt
```

The flag is read as the first word only, so `--tui -n file.txt` reaches the
terminal editor with the rest of the line unchanged, and every other argument
goes to the program that started. A document whose name is exactly `--tui` has
to be named as a path, `./--tui`, or opened from the package, where the three
are ordinary commands and nothing has to be chosen.

### Updating

The AppImage updates itself. Help > Check for Updates... asks the project's
release page for the newest published version, and when there is one it offers
the download; choosing Install fetches it, checks it against the SHA-256 the
release publishes for that file, and writes it over the image that is running.
The new version starts the next time the program does, because the process that
did the install is still the old build in memory.

Nothing is installed that did not match the digest. The bytes are held until the
hash of what arrived equals the hash the release published, and a download that
fails that comparison is dropped rather than written: a truncated AppImage would
replace a working editor with a file that does not start. The check is the
security boundary, so the transport does not have to be one -- which is why the
download is `curl`'s or `wget`'s job and not a TLS stack vendored into this
program.

The check runs once a day by itself, on a thread, while the window is already
usable; it opens nothing unless it has an install to offer, and it offers each
version once. "Later" answers for that version, so the same question is not put
up again tomorrow. A machine with neither `curl` nor `wget` is told so in one
sentence rather than left waiting.

Two kinds of copy are told that they cannot update themselves, because they
cannot. A copy the package manager installed says so and names the release page:
replacing `/usr/bin/npp` behind `dpkg`'s back would leave the package database
describing a file that is no longer there. A copy built from source says the
same, because it belongs to whoever built it. In both cases the answer comes
from `APPIMAGE`, which only the AppImage runtime sets.

The terminal front-end runs the same check through the same code, with the same
sentences in the same order: the question it puts up has the same two answers,
the sheet that follows reports the same phases, and the status line carries the
result if the box was dismissed. The one difference is how the check wakes the
event loop -- an event in the window, the next frame in the terminal, which
already wakes for its clock.

### Command line

```
usage: npp [switches] [file ...]

A file named - reads the document from standard input.

--call sends a JSON call to the editor that is already running and
prints its answer: `npp --call '{"method":"document.list"}'`.
Nothing opens.

--rest serves the same calls over HTTP on 127.0.0.1, for a client that
would rather fetch a URL: `--rest=8085`, then `GET /status`. The port
goes straight after the switch, so a file called 8085 still opens.

switches:
  -n, --new-instance    start a new process even if one is running
  -w, --wait            block until the document is closed
  -l, --line            put the caret on this line (one-based)
  -c, --column          put the caret on this column (one-based)
  -s, --software        draw with the software rasterizer, not the GPU
  -L, --language        highlight the documents opened with this language
  -p, --position        put the caret on LINE,COLUMN (one-based)
  -C, --call            send a JSON call to the running editor and print the answer
      --rest            serve the REST face on 127.0.0.1 (--rest=PORT names the port)
      --udl             highlight with this user-defined language
      --full-read-only  open every document this run opens read-only
      --quick-print     print the document in front and exit
      --no-plugin       read no plugin for this run
      --plugin-message  hand this string to every plugin at startup
  -h, --help            print this text
  -V, --version         print the version

single-dash spellings:
      -ro              open the documents read-only
      -fullReadOnly    open every document this run opens read-only
      -udl             the Notepad++ spelling of --udl (-udl=NAME)
      -nosession       neither read the session nor write it
      -openFoldersAsWorkspace  show a folder named on the command line as the workspace
      -noPlugin        read no plugin for this run
      -monitor         open the files named here monitored (tail -f)
      -monitoringMode  monitor every document this run opens, sessions included
      -pluginMessage   the Notepad++ spelling of --plugin-message (-pluginMessage=STRING)
      -quickPrint      print the document in front and exit
      -notepadStyleCmdline  read /p, the shell's print word, as -quickPrint
```

`npp-tui` reads the same switches from the same parser, so a command line works
in either program and `-ro` cannot come to mean two things.

The ten single-dash words are spelled the way Notepad++ spells them, and a
word after one dash is a switch rather than a cluster of letters: `-ro` is
read-only, not `-r -o`. Two of them take a value: `-udl=My UDL Name`, with the
quotes the shell needs for the spaces and none for a name without any, which is
what the manual says, and `-pluginMessage=NAME_ARG=VALUE`, which is quoted as a
whole because a semicolon ends a shell command.

`--language` takes a name from the language table, so `-L Python` and
`--language=Rust` do what they say. It is spelled `-L` rather than Notepad++'s
`-l` because `-l` is the line switch here, and a value that switched meaning
with its type would make a language called `20` unreachable; `-l python` says so
and names the switch that works.

`--position` is the line and the column in one word, `-p 3,7`, and the two can
also be given apart. A line after a position wins for the line alone.

`-ro` protects the buffer rather than the file, which is what `Edit > Read-Only`
does: the document is marked, and freeing it again is the same menu row.
`-fullReadOnly` marks every document the run opens, the session's tabs among
them, and leaves the same menu row able to unmark them -- Notepad++'s wording is
that saving stays allowed once the mark is off, and a switch that locked the
mark would be a different feature wearing the old name.

`-udl` names a user-defined language and wins over `-L`, because a document has
one highlighter and the switch naming a rule set of the user's own is the more
specific of the two. A name that matches no installed language is said out loud
rather than falling back in silence. Both front-ends look the name up in the same
file, so a language defined for the window is one the terminal can be started
with.

`-nosession` covers both directions. The session file is shared with every other
window, so a run that did not read it must not be the run that replaces it.

A folder named on the command line is refused with a message unless
`-openFoldersAsWorkspace` says it was meant as the workspace: an editor cannot
open a directory as a document, and guessing which of the two a path was would
be guessing at the user's intent.

The switches that describe a document -- the language, the user-defined
language, either read-only flag, the workspace and the session -- start a window
of their own rather than handing their files to one that is already running,
because the bus carries paths and a caret and nothing else. `-p` is not one of
them: the bus carries a caret.

`-quickPrint` prints the document in front and leaves, and the window prints for
real: the page is laid out, rendered and handed to the spooler. A print that
fails keeps the window open with the reason on the status line, because a launch
that exited would take the one sentence that says why with it. The terminal has
no page to print, so it refuses the switch by name.

`-notepadStyleCmdline` exists for the one word a notepad replacement is handed:
Notepad++ passes `/p` when a file is printed from a shell menu, and a path
starting with a slash is a real path here. The switch says that word means
print, and it is converted to `-quickPrint` rather than dropped. Without the
switch `/p` is a file, which is the honest reading of a path.

`-monitor` starts with the watcher on for the files the line named, which is
`View > Monitoring (tail -f)` pressed by a recipe instead of by hand.
`-monitoringMode` is the same watcher over every document the run opens, the
tabs a session brings back among them: the reference added it in 8.9.8 for
exactly that case, since a command line cannot know what a session holds.
Neither takes a value, and `-monitor=1` is refused rather than read as a file
called `=1`.

`-noPlugin` reads no plugin for the run. The folder is not scanned at all, since
a scan runs each module's `init` and a plugin that ran and was then dropped is
the switch doing nothing; the reload row says so rather than undoing it.

`-pluginMessage=...` hands one string to every plugin once, after the documents
the launch names are open and before the first frame. It is Notepad++'s switch
and Notepad++'s protocol: `Namespace_Arg=Value` pairs separated by semicolons,
with each plugin using its own folder name as the prefix so that two of them
cannot collide. This side never parses it -- only a plugin knows what its own
arguments mean -- so a malformed pair is the plugin's to ignore. A launch that
carries one opens a window of its own, for the same reason `-noPlugin` does:
the window that is already up read its plugins at start-up, and handing it the
string over the single-instance bus would drop it silently.

`--call` is the one switch that opens nothing while the editor runs: it hands a
JSON request to the window that is already running and prints the answer.
"Commands over the API" is what it is for.

`--rest` opens a listener instead, and it is the only switch whose port must be
attached: `--rest 8085` is a listener on the default port and a file called
`8085`, because an editor that guesses which of the two a word meant is an editor
that has opened the wrong thing. "The REST face" describes what it serves.

The parser follows the conventions a shell user expects. `--` ends the switches,
so a file called `-w` can still be opened. A lone `-` means standard input, and
the document it produces is marked as unnamed until it is saved. Short switches
cluster (`-nw` is `-n -w`), a switch that takes a number accepts it attached
(`-l20`) or separate (`-l 20`), and `--line=7` works as well as `--line 7`.
`--line` and `--column` are one-based because compiler errors and `grep -n` are
one-based; the editor converts once, in one place.

`--wait` is what makes `npp` usable as `$EDITOR`: the process stays alive until
every document it opened is closed, so a tool that shells out to an editor can
wait for the edit to finish.

A file named on the command line that does not exist yet opens an empty buffer
of that name, and the first save creates it, the way `vim` and `nano` do. The
buffer is not dirty until something is typed, the file only enters the recent
list once it exists, and a path that is there but cannot be read -- a directory,
a file without permission -- is still reported as an error rather than replaced
by a blank page.

### One editor per session

A second launch does not open a second window by default. The first process owns
the session bus name `org.npp.Editor`, and a later launch calls `Open` on it with
absolute paths, the requested caret position, and whether the caller wants to be
told when the document closes. The second process then exits.

The handoff also ends the desktop's startup notification. A launcher that starts
a program puts the pointer into its busy state and waits for the program to say
the launch is over, which a program normally does by opening a window. A launch
that hands its files to a running editor opens no window, so the second process
sends the message itself before it exits. Without it the pointer kept turning
until the desktop's own timeout gave up, seconds after the file had opened,
which is what made the file manager feel slow.

**An arriving file wakes the window.** The queue is emptied between events, and
an idle window with a clean buffer has no timer, no autosave and nothing to
draw: without a knock it would only look at its mailbox when the pointer moved
over it or a key was pressed, which is exactly the late, uneven open the file
manager used to show. The bus answers `Open` by queueing the request and then
sending one event to the event loop, which is all it takes -- the queue itself
is read a moment later, where it always was.

The bus is optional. A bare TTY, a container or a CI run with no session bus gets
a standalone editor rather than an error. `--new-instance` skips the handoff and
starts a second full editor, which is what a user wants when comparing two files
side by side on two monitors.

### Files the editor writes

Configuration follows the XDG specification: `$XDG_CONFIG_HOME/npp`, or
`~/.config/npp` when that variable is unset or empty.

| File | Contents |
|---|---|
| `settings.txt` | every preference, the keymap, the Run menu, the print setup |
| `langs-user.txt` | the extensions and words the user added to a built-in language |
| `api.yaml` | what the REST listener serves, as described under "Over HTTP" |
| `session.txt` | the recent file list, the open tabs, their carets, their colours,
their languages, their folds, their bookmarks and their scroll |
| `plugins/` | one `.wasm` file per plugin |
| `backup/` | timestamped copies, when verbose backups are on |
| `snapshot/` | the unsaved buffers written by the autosave timer |

## The Window

The window is a menu bar, a toolbar, a tab strip, the editor pane, optional
docked panels, and a status bar. Every piece of furniture can be turned off,
because a text editor's job is the text.

The furniture is drawn at the density the display reports, so a 4K monitor whose
desktop is set to 200% gets a menu bar, icons and text at twice the size rather
than fifteen-pixel labels on a dense panel. Where the desktop reports a density
of one on such a screen, the "Window Scale" row in Preferences says what to use
instead -- ×1.5, ×1.75 or ×2 -- and its first choice, "Follow the display", is
the default and asks the display. The same choice can be written as `ui_scale` in
`settings.txt`, where zero means follow the display. Panels, dialogs and every
length measured in pixels grow with it, so no label is cut off at the larger
sizes. The document's text follows the same number, and zoom stays what it was: a
property of the text, not of the window.

### Menu bar

Thirteen menus: File, Edit, Search, View, Encoding, Language, Settings, Tools,
Macro, Run, Plugins, Window, Help. The bar is laid out from the monospace
advance width, so a dropdown is exactly as wide as its longest label plus its
shortcut, and the shortcut column is read from the keymap rather than stored
with the row -- a rebinding cannot leave the menu advertising a chord the editor
does not honour.

Menus can be reached from the keyboard: Alt and the menu's first letter opens
it, the arrow keys walk the rows, Enter opens a submenu and Escape closes one
level. Pressing the same chord twice cycles between two menus that share a
letter rather than closing and reopening one.

### Toolbar

A row of icon buttons under the menu bar, in Notepad++'s order and its nine
groups: file, clipboard, history, search, zoom, scroll sync, view toggles,
panels, monitoring, and the macro recorder. `Ctrl+Alt+T` is not it -- the
toolbar's switch is in Preferences, and it is remembered.

The buttons are: New, Open, Save, Save All, Close, Close All, Print, Cut, Copy,
Paste, Undo, Redo, Find, Replace, Zoom In, Zoom Out, Sync Vertical Scroll, Sync
Horizontal Scroll, Word Wrap, Show All Characters, Show Indent Guide, User
Defined Language, Document Map, Document List, Function List, Folder as
Workspace, Monitoring, Start Recording, Stop Recording, Playback, Run Multiple
Macros, Save Current Macro.

Each button has a tooltip that appears after the pointer rests on it, and the
tooltip is the only text in the bar that is translated -- the icons are not.

Any of the thirty-two can be hidden, one at a time, from the `Toolbar Buttons`
row in Preferences: a modal list of the bar's own buttons in the bar's own order,
with `Shown` or `Hidden` beside each, Space or Enter to flip the lit one and
Escape to close. The bar follows every press rather than at the close, so the
list is a preview of the bar and not a promise about it. A hidden button takes
no room: the ones after it move left, the bar closes up rather than leaving a
hole, and the group separator that stood before it goes too -- a rule with
nothing on one side of it divides nothing. What is hidden is remembered per
button in the settings file, keyed by the English label so that changing the
language does not change which button is which. The last button cannot be
hidden: an empty bar is the `Toolbar` switch turned off, which is a row of its
own, and this dialog is the only way back into itself. A terminal says so on the
row rather than pretending: it has no toolbar at all.

### Tab strip

One tab per document, with the title, a modified marker, an optional pin and an
optional colour. Three arrangements, cycled by "Tab Layout" (`Ctrl+Alt+B`):
Single Row, Multi-line, and Vertical down the left edge.

Tabs can be pinned, so "Close All but Pinned Documents" keeps them; coloured
with five preset colours; reordered by "Move Tab Forward" and "Move Tab
Backward"; and moved to the start or the end. A right-click opens the tab
strip's context menu. With more tabs than fit, the strip clips rather than
shrinks, and the document peeker (`Ctrl+Tab`) is the way to find one.

A middle click closes the tab under the pointer, through the same path the cross
and `Ctrl+W` take, so a pinned tab stays and unsaved work is asked about. It is
not a double click and does not wait for the preference below: the middle button
has no other use in the strip. Resting the pointer on a tab opens a tooltip with
the document's full path, which is the one thing its title cannot show -- a
buffer that has never been saved has no path and gets no tooltip.

Two Tab Bar rows change what a tab does. "Tab Double Click Closes" makes the
second press on a tab close its document, through the same path the cross and
`Ctrl+W` take, so a pinned tab stays and unsaved work is asked about; the
terminal has no mouse and ignores the row. "Tab Exit On Last" makes closing the
last document close the editor instead of leaving a blank page. "Tab Label
Length" cuts every drawn title to that many characters, the three dots
counted inside the limit and `0` meaning no limit at all.

### Status bar

Left: the caret's line and column, the selection length, the document length and
the number of lines. Right: the encoding, the line ending and the
insert/overwrite label, then any one-off message -- "Column mode on", "Hid 4
block(s)", a save failure. A message takes the right-hand labels' place until
the next action.

The three right-hand labels take a click. The encoding opens the Encoding menu,
the line ending opens the menu that holds EOL Conversion, and `INS`/`OVR`
switches the mode where it stands, because that one is a switch rather than a
list. A press on a label opens the rows that change what the label says, so
there is no second set of rows to keep in step, and a message showing means
there is no label under the pointer to press.

The terminal's bar carries the same fields without the presses: a cell grid is
driven from the keyboard, and the menus are one keystroke away.

### Editor pane

The text area itself: a gutter with line numbers and fold markers, the mark on
the line the caret stands on, the selection, the caret and any additional
carets, the minimap on the right edge when it is on, and the whitespace and
end-of-line marks when they are on.

The word under the caret is the other thing the pane lights up: every other
occurrence of it takes a tint, which is the highlight that answers "where else is
this name used?" without a search being opened. A selection wins over the word,
so a phrase highlights as a phrase. What counts as the same word -- whether case
matters, and whether `foo` inside `foobar` counts -- is what the four Smart rows
in Preferences say, and the terminal draws the same tint from the same rows.

The pane keeps its place when the window changes shape. The line under the top
edge is still the line under the top edge after a resize, a zoom or a toggle of
word wrap, whatever the caret was doing; the caret is scrolled back into view
only when it was on screen already and the window has left it no room to be.

### Layout

Without a split there is one pane filling the window. A vertical split puts two
panes side by side with a draggable divider; a horizontal split stacks them.
Each pane has its own tab strip, its own active document, its own scroll
position and its own caret. The arithmetic that decides which rectangle belongs
to which pane is a pure function in `layout.rs` with tests, because a click that
lands in the wrong document is the kind of bug nobody notices until it edits the
wrong file.

### Overlays

Modal and semi-modal widgets are drawn in an overlay pass after the text: the
menu dropdowns, the completion popup, the document peeker, the preferences
dialog, the shortcut editor, the style configurator, the file browser, the
context menus, the path prompt, the find bar, the About box, the tooltip, the
character panel, the change history panel, the function list, the folder tree,
the results panel and the print preview.

## The Terminal

Neko++ has two front-ends over one editor. `npp` draws a window; `npp-tui` draws
the same thing in characters, for a machine with no GPU, a session over SSH, or a
reader who would rather stay in a terminal. It is its own crate and its own
binary, `nn-tui`, so a program that cannot open a window does not link `wgpu` --
the same argument that made `npp-mcp` its own crate.

It is not a cut-down editor. The document model, the lexers, the search engine,
the command table, the menu tree, the keymap, the preference list and the status
sentences are the window's own: they live in `nn-shared` and `nn-core`, and each
front-end keeps only what it is alone in -- shaping glyphs on one side, writing
escape sequences into a grid of cells on the other. One `match` runs a command
for both programs, so a command added to the window is a compile error in the
terminal until the terminal answers it rather than a row that quietly does
nothing.

**The screen.** A cell grid on the alternate screen, redrawn by difference: the
frame is compared with the previous one and only the cells that changed are
written. A keystroke costs a few dozen bytes; a whole repaint is what happens when
the screen really did change. There is no acceleration to buy in a terminal --
what decides the speed is how few bytes are written -- so the difference writer is
the design and not a later optimisation.

**The view follows the caret by the least that will do it.** A caret that steps
off the bottom moves the text up by one line rather than by a screen: pressing
Enter on the last row is how a paragraph is written, and answering it with a
jump would hide every line above the caret. With wrapping on a line is several
rows, so the line that leaves the top can free fewer rows than the caret's line
needs -- an empty line after a long one, which is exactly what Enter makes -- and
the pane is drawn again until the caret lands, because a reader must not be
typing somewhere they cannot see. A jump is the other case: Go to Line and a
search hit put the caret's line at the bottom, which is the least that can show
it.

**A document shorter than the pane never scrolls.** A frame that ran out of lines
leaves empty rows below the document, and the line an Enter makes lands in them:
nothing there has left the screen, so the top line stays where it is. Reading the
end of the document as the end of the screen scrolled an empty buffer one row per
Enter, which looked like every new line hiding the one before it.

**A dropdown taller than the screen scrolls to its cursor.** The box is capped
at the rows the screen has left under the bar, and from then on it keeps the
highlighted row inside itself rather than always drawing the menu from its
first row: Down walks past the bottom edge and the box follows. The cursor can
leave the last row for the first in one press, so the shift is worked out from
where the cursor landed rather than from the step that carried it. A row
hidden above or below is an arrow on that edge of the frame, so a cut reads as
"there is more" rather than as the end of the menu, and a submenu hangs off
the row it is drawn on rather than off the index it has in its parent.

**The menu bar stands on the first row.** The bar is the window's own, drawn
from the first frame: the thirteen titles, each with its letter, the open one
lit, and the document starting on the row under it -- with the tab strip in
between when more than one is open. `F9` or `F10` therefore opens the `File`
dropdown on that press rather than the next, because there is nothing left for
it to reveal; `Escape` puts the dropdown away and leaves the titles. The
`Hide Menu Bar` preference turns the bar into Midnight Commander's, on screen
only while it is open, and that is the layout the shell had before the bar
became furniture. `Distraction Free Mode` takes the bar with the strip and the
status row, and a screen too short for the strip drops the strip and keeps the
bar.

**`+` `▼` `×` at the right end.** Three square buttons close the bar's row,
laid out from the right edge inwards so that the thirteen titles keep the left
side whose width the language decides. Each runs a command the menus already
carry: `+` is `File > New`, `▼` is `Window > Document List` -- the chooser of
open documents, opened at the caret rather than hung under the button, because
one list with one behaviour is worth more than a second list in a second place
-- and `×` is `File > Close`, so the tab under the pointer goes and unsaved
work is asked about as it is asked anywhere else. A click on any of them puts
an open dropdown away first, because it is a decision about the document and
not about the menu. Hovering one lights it; `Menu Bar Buttons` in Preferences
takes all three away and gives their width back to the titles, and the terminal
draws that row to refuse it -- its bar has no end to put a square on.

**The furniture.** The tab strip with its pin mark and its colours, the split
view both ways round and turned a quarter, the menu bar and its thirteen
dropdowns with the window's labels, shortcut column, dim disabled rows, check
marks and rules, the find bar with its options, Find in Files and its results
panel, the change history, the function list, the folder tree with the three
project panels beside it, word and path completion, the parameter hint,
bookmarks with the margin dot, folding with the gutter's triangles, macros, the
style configurator, the plugin list, the About box, the preferences dialog with
the same rows and the same choices, the file browser, and the tab's own menu:
the four closes, the pin, the colour, save, save as, reload, `Copy Path`, open
the containing folder, the two view commands and read-only. A document can be
cloned into the other view and the two stay equal: each tab carries a group
number and the text is copied from whichever member changed before a frame is
drawn, because a tab owns its document and two tabs of one group are how a
terminal shows one file twice.

**Open walks the disk.** `Ctrl+O` used to ask for a path to be typed blind; it
now opens the window's file browser in cells: the folder on the row under the
caption, the entries below -- `..` first, then the folders, then the files, in
the order the window lists them -- the row under the cursor lit, and the bottom
line saying what the keys do. The arrows walk, typing filters, `Space` marks a
row and steps on so six files are six presses, `Ctrl+A` marks every file,
`Enter` opens every marked file as its own tab -- in the order they were marked,
the last one in front -- and `Backspace` goes up a folder once there is no
filter to take back. `Escape` takes the filter back first and then closes the
box. The same box answers *Folder as Workspace*, with the caption and the hint
saying so: `Enter` there names the folder rather than walking into it. The
listing rules are `nn_shared::browse`, so the two front-ends list a folder the
same way.

**The strip's rows.** The View menu's twenty-three tab rows are the window's,
row for row: the nine numbered ones, First and Last, Next and Previous, the four
moves, the five paints and `Remove Color`. A numbered row lands where a pick
from the document list lands, and says which tab it is -- `p191a.txt (2/3)` --
because a row that moved the reader somewhere the bar did not name would be a
jump. A row built against a strip that has since closed a tab lands nowhere
rather than somewhere else. The four moves take the tab out of the strip and put
it back at the place the row names, keeping it in front, and the bar says where
it went; the end of the strip is a place two of them land on nothing, so they
say which end instead of staying quiet. A paint is the tab's own colour, drawn
on its name in the strip, and `Remove Color` takes it off again. The Window
menu's ten sort keys arrive with them, ordering the strip the way the window
orders it: by name, path, type, content length or modification time, each way
round, and stable, so two documents that compare alike keep the order they were
opened in. One rule of the terminal's strip outlives a sort: a pinned tab stays
in front, because `Pin Tab` puts the next pin after the pinned ones, and a
pinned tab sent to the middle would leave that insertion in the middle too.

**The bookmarked lines.** The Search menu's ten-row `Bookmark` submenu is the
window's: toggle, next, previous, clear, and the six rows that work on the lines
carrying a bookmark. A dot in the margin is the mark, and the six line rows cut,
copy, remove, keep only the marked ones, invert every line's mark, and paste
onto them. The arithmetic -- where a removed line ends, so that taking one out
leaves no blank row behind, and which pasted row lands on which bookmark -- is
shared with the window, so the two programs delete a line the same way and a
paste with more rows than there are bookmarks stops at the last one in both.
What each keeps is its own: the window its clipboard and its repaint, the
terminal `OSC 52` and the sentence on the bar, because a cell grid has no dialog
to put a count in. `Paste to (Replace) Bookmarked Lines` is the one row the
terminal cannot finish: it writes to the clipboard and cannot read it back, so
it says where the paste key is rather than doing nothing.

**Keys.** The window's default keymap is the terminal's: `Ctrl+B` on a brace,
`F3` and `Shift+F3` through the matches, `F2` through bookmarks, `Ctrl+G` to a
line. What the window does with a mouse or a function key the terminal does with
the same key where there is one: `F9` or `F10` opens the menu bar, `Shift+F10`
opens the menu of the tab under the caret, `F6` moves between panes. Inside a
menu the arrows traverse, `Enter` runs the row under the cursor and `Escape`
closes.

Every title and every row also carries one letter, drawn in the theme's link
colour, and the letter is read off the label rather than stored beside it: a
translation therefore gets letters of its own, and a row whose words changed
cannot keep a letter that is no longer in it. `Alt` and a title's letter opens
that menu on its first row, and `Alt` and a row's letter runs the row -- a
command two keystrokes away without walking the bar. The letters of the open
dropdown win over the titles, because both are on screen and the cursor is
standing in one of them; `Left` and `Right` still walk the titles. A row whose
every letter is already spoken for in its menu is drawn with none, and is
reached with the arrows.

`Alt` reaches a terminal as `ESC` before the letter, which is also the two bytes
a lone `Escape` and typing leave behind. The shell asks the keymap first, then
the menu letters, and reads what is left as those two keys: so a letter a menu
claims no longer cancels and types itself -- the price Midnight Commander pays
for the same one-keystroke route -- and a letter nothing claims still closes a
box and then types. The letter can be any script, not only ASCII: `Alt+é` opens
`Édition` in the French menus. `Ctrl+Shift` is the one modifier a terminal
cannot put on the wire -- it sends the same byte as `Ctrl` alone -- so a row
whose chord has it in is drawn without a chord beside it.

One byte is two keys: `0x08` is `Ctrl+H` on a terminal whose Backspace sends
`0x7f`, which is nearly all of them, and a Backspace on one set to
`stty erase ^H`, which has no `Ctrl+H` to give. The shell asks the tty which
it is, once, as the editor opens: there the byte deletes a character, and
Replace's row leaves the chord column empty rather than promising a key that
terminal cannot send.

**The clipboard.** A terminal has no clipboard of its own, so the rows that put
something there write `OSC 52`, which the terminal either honours or ignores:
`Copy Path` in the strip's menu, the four rows that hand over a file's name or
path -- the current file, or every open file one per line -- and `Cut`, `Copy`
and the Edit menu's `Delete` over the text. `Copy Binary Content` and `Cut Binary
Content` are the two rows this escape suits better than a window's clipboard: its
payload is base64 over bytes, so a selection out of a Latin-1 or Shift-JIS
document goes over as the bytes the file holds rather than as the UTF-8 they were
read into, and the sentence on the bar counts them and names the set. The four are composed in
`nn_shared::paths`, so the bytes on the clipboard are the bytes the window would
have put there, and a buffer with no file is skipped rather than named after its
tab. A copy takes the selection, or the caret's line when nothing is
selected, and the sentence on the bar names what was taken rather than promising
a paste that works everywhere. Text comes back the other way, through the
terminal's own paste key: the shell asks for bracketed paste, so the block
arrives between two markers and is inserted as text -- one undo step, and a
pasted newline stays a newline instead of becoming an auto-indented one.
Reading the clipboard back would need the terminal to answer a question about
its contents, which a terminal does not, so `Ctrl+V` says where the paste key
is instead, and `Paste Binary Content` and `Paste HTML Content` say it for the
same reason: the escape writes and never reads. Text is still selected and
copied by the terminal above the editor, which is what a reader of a terminal
expects.

**The clipboard history** is the last ten things this program copied, newest
first, with a copy identical to the newest not recorded twice: pressing copy on
the same line should not fill the list with it. `Clipboard History` opens it as a
box in the middle of the screen -- the window opens a popup at the caret -- and
the four keys that move it, take a row and put it away are taken, so a reader who
kept typing after opening it is typing into the document. A pick is pasted, which
is to say inserted as text and not as keystrokes: one undo step, and a stored
newline stays a newline. The rule is `nn_shared::clipboard`'s, so the two shells
remember the same entries in the same order, and an empty history says
`Nothing has been copied yet` rather than opening a box with no rows in it.

**Extra carets** are the window's multi-edit, drawn as the window draws them:
every caret is a caret-coloured cell and every selected occurrence is lit, so a
keystroke that lands in four places is visible in four. `Multi-select All` and
`Multi-select Next` in the Edit menu grow the set over the occurrences of the
word under the caret -- each row carrying its own match mode, so the three `All`
rows stay three different answers here too -- `Skip Current & Go to Next` steps
over one, and `Undo the Latest Added Multi-Select` takes the newest one back and
stops at the last, because a document with no caret has nowhere to type. The
window's two `Add Caret` rows live in its right-click menu, which this shell has
for the tab strip and not yet for the text: the commands are bindable, so a
chord set in the preferences reaches them.

**Column mode** is the window's: `Column Mode...` in the Edit menu turns `Shift`
and an arrow into a rectangle rather than a run, and the row says which way it
went because the mode itself is invisible until something is selected. The block
is one selection per line, so a keystroke lands on every line it covers -- a `Z`
over three lines replaces the first character of each of them -- and every line
shows its own caret, which is what the window draws. The corner the block grows
from survives a `Shift` press and is dropped by a plain move; with wrapping on
the mode moves by line rather than by screen row, because a row of a wrapped
line is not a line a rectangle can name. `Begin/End Select in Column Mode` puts
that corner down before the `Shift` presses, which is the window's row to the
letter. `Column Editor...` asks the window's one question -- `Insert at column:`
-- and writes the answer at the caret's column on every line the selection
covers, as one undo step; a line too short to reach the column takes the text at
its end rather than being padded out to it, because the padding would be an edit
nobody asked for. A `%d` in that text stands for a number, so `%d. ` numbers the
rows of a list: the first line of the block takes the first number, and every
`%d` in one line takes the same one.

`Column Editor: Insert Number...` is the manual's second tab of the same dialog,
which neither front-end has; it is the row beside it instead, and it is the same
edit with `%d` as the whole text. It asks for `first step format digits repeat`
-- `1 1 dec 0` is what the field comes prefilled with, so the grammar is on
screen -- and writes one number per selected line at the caret's column. Format
is `dec`, `hex`, `oct` or `bin` (or the format's first letter, or its name);
digits pads with leading zeros and leaves a negative number's sign in front of
the padding; repeat is how many lines share one number, so `1 1 dec 0 3` writes
`1 1 1 2 2 2` down six lines, and a repeat left off counts on every line. A line
that does not parse writes nothing and says why, because half a column of
numbers is worse than none.

**The playground** runs in cells, in two tiers chosen from the environment rather
than from a preference row: plain, the page, the furniture and the kitten in
ASCII and box drawing, and colour, the same shapes with per-cell RGB when the
terminal reports 24-bit colour and is not one of the consoles that reports more
than it can do. `NO_COLOR` turns the colour tier off and `NPP_PLAYGROUND` answers
either way. There are no image protocols, which is the only thing in a terminal
that would be genuinely accelerated. The kitten itself is drawn rather than
projected: a box turned in the page has no character to stand for it, so what
walks there is the cat a terminal has always drawn -- two ears, whiskers around
the nose, four thin legs -- in four poses, because a cat curled up asleep and a
cat flat out after a speck of dust are not the same shape. Standing is most of a
cat's day and covers walking, sitting and perching; sleeping curls her up with
two z's over her head; a run narrows her eyes and leaves marks in the air behind
her; and batting, swatting and pouncing are the pose with a paw out and a spark
off what she has just hit. The eyes are the one part of the drawing a mood still
repaints, and a blink shuts them.

**What a terminal cannot do.** The icon toolbar and its tooltips are not there.
Neither are the rows that need pixels to be themselves: the window scale, the
font, the minimap, zoom, full screen, always-on-top, the post-it window, the
kitten's three-dimensional shear, drag and drop from a file manager, print
preview, and the accessibility tree, which the terminal and the screen reader
above it already own.

**The Shortcut Mapper** is the window's dialog as a box of cells: the same
commands in the same order, the same two columns, and the same rule that one
chord means one command, so binding a chord another command holds takes it away
from that command. `Up` and `Down` walk the rows, `Enter` waits for a chord,
`Del` takes one away and `Esc` closes; the hint under the rows says so, and
changes to `Press a key to bind it` while a chord is being waited for. What it
offers is what a terminal can deliver -- a control letter, `Ctrl+Space`, the
paging pair and the function keys -- because every printable key belongs to the
document, so a command bound to a plain `j` would never run and the box refuses
to pretend otherwise. A binding is written as it is made rather than when the
box closes, so a terminal closed in between has not lost it, and the line under
the text says `shortcuts saved` once.

**The two shortcut rows** are the window's, down to the bytes: "Export
Shortcuts..." writes the file from the same writer, and "Validate shortcuts.xml"
in the Run menu reads one with the same reader the import uses, so a file that
checks clean here is a file the import will accept. Export asks `Export to:` with
the configuration directory's own `shortcuts.xml` already in the field, because a
path nobody can type is a field worth filling in; the check asks for the file and
counts two things, the entries this build has and the ones it does not, which is
the only warning worth having before an import quietly drops them.

**Import style theme(s)** takes a `stylers.xml` in the terminal as it does in the
window: the colours are read by the same parser, the file's path is written to
the settings, and `Theme imported from` names it. What is remembered is the path
rather than the colours, so editing the file and starting again picks the edit
up, and a file that has gone missing since leaves the theme choice alone. Both
refusals are shared too -- a file that cannot be read says why, and one with no
`GlobalStyles` element says what it was missing -- so the two shells cannot
disagree about what is wrong with a theme file.

**Import from** takes a whole Notepad++ configuration directory, or any of the
three files inside it, and keeps what a cell grid can use: the colours named by
`config.xml`'s dark-mode flag, the tab width, the shortcuts, and the Run menu --
a command's chord is bound to the row the command lands on, which is why the
commands are merged before the chords are set. The font size is left where it
was, because a terminal's font is the terminal's, and
`userDefineLang.xml` is read and kept, because the languages are a file both
front-ends read rather than a registry a terminal cannot have. The font size is
the one thing left out, and the sentence says so instead of claiming an import
nobody would see: `Imported theme, tab width, 1 language (font for the window)`.
Languages are merged rather than replaced, so a definition made here survives an
imported folder that does not hold it, and one of the same name is replaced.
Reader, refusals and sentence are `nn_shared::nppconfig`, so the window imports
the same three files with the same code.

**Import plugin(s)** copies a `.wasm` into the plugin folder, with the same
function the window calls, and says what arrived: `Imported one.wasm: 2
command(s)`. The folder is the list of what is installed, so the reload that
follows puts the plugin's commands on the Plugins menu, switched off until the
manager or the settings switch it on -- the same rule a first start follows. The
count is every command the folder offers, which is what the window counts.

**Two refusals, and they are not the same promise.** A row the terminal has not
converted answers `not in the terminal yet` with the command's own name, so a
reader can tell a refusal from a key that never arrived. No row of the menu needs
that answer today: every command is either a command here or says why a cell grid
cannot carry it. The arm stays where it is, because the window's menu grows. A row a cell grid can
never carry answers with the thing it wanted instead, so that nobody waits for
it: `Always
On Top` and `Toggle Full Screen Mode` say the terminal owns the window's frame,
`Post-It` says a terminal opens one window and not two, `Toggle Toolbar` says
there is no icon bar in a cell grid, `Document Map` says there is no column
beside the text for a map of it, and the four zoom rows say the terminal decides
how large a character is. The nine rows that live on the five highlight styles
answer with one sentence for all of them, and it names `Multi-select All` as the
nearest row worth having, which is the truth: a cell carries one tone for a
match, and selecting every occurrence is what the styles are for. Printing says
it is the window's: a page is a rectangle of paper with margins, and a terminal
has a screen of cells with none. In the dropdown those rows are drawn dim, so
the menu says which ones are not for a terminal before anyone presses Enter,
while a row whose conversion is still to come keeps the ordinary ink; the
highlight still moves onto a dim row and Enter still answers with its reason,
because a grey label is a hint and not the whole story.

**The shortcut audit.** A chord can fail in five places -- the keymap can bind a
key no terminal sends, the parser can read the byte as another key, the lookup
can land on another command, the menu can print a chord that does not fire, and
the command can turn out to be one this shell has not got -- and only the last
of them is visible. Each is a test in `crates/nn-tui/src/audit.rs`, and each
reads the real keymap, the real parser and the real menu tree: the twenty-nine
chords a terminal has no byte for are written down, so is every command a test
must not press, and the tests press all seventy-four bindings and hold the menu
to printing a chord exactly where that key exists. What the audit found is fixed
rather than recorded. `Ctrl+Alt+T` flips the theme by brightness, `Ctrl+Alt+D`
inserts the stamp, `Ctrl+Alt+I` opens the find bar, and `F12` is
distraction-free mode -- the strip and the status row go and the text takes
their row. Four rows the window reached by a chord no terminal sends now stand
where the window keeps their neighbours: `Document Peeker` in Window,
`Select Line` in Line Operations, and `Add Caret Above` and `Add Caret Below` in
Edit. The window has its own half of the audit, in `crates/nn-app/src/main.rs`:
every default chord is handed to `chord_of` as the key event a platform reports,
and has to come back as the chord it was written as, which is the test that
would have caught `Ctrl+H` being read as a Backspace. One command is still a
debt, and the list is pinned so it cannot grow quietly: `Ctrl+Alt+B` is the tab
layout, whose two other layouts are a strip of more than one row. The change
history left that list when its panel was ported; the undo stack it reads was
always in the core.


**The search floats where it is asked to.** "Floating Search" is one row in the
preferences dialog and it used to be a promise the terminal did not keep: the
setting was written to the file and the bar stayed docked above the status row,
which is a preference that does nothing. It is a framed box now, in the top
right corner of the text, and it takes no row at all -- that is the whole of
what floating means here, and the lines it used to cost go back to the document.
The rows inside the box are the bar's own, drawn by the same two functions, so
the pattern, the nine marks and the count are where they were and mean what they
meant. The box is 72 cells wide at most and always leaves eight cells of text
visible beside it, because a search box that covered the lines it is searching
would be a bar with extra steps; a terminal too narrow to hold the marks in that
width gets no box rather than one whose rows are written over each other.

**A close that would lose text asks first, in the window's own words.** The
question box is one widget in each front-end and one set of sentences in
`nn-shared`, so the terminal asks `Save changes to notes.txt?` with the same
three answers, translated by the same catalogue. A terminal has no pointer, so
the buttons are drawn `[ Save ]  [ Don't Save ]  [ Cancel ]` with the one
`Enter` takes lit, and `Left`, `Right` and `Tab` walk the row: the letters `S`,
`D` and `C` reach the three directly, and `Escape` is Cancel. A name too long
for the box is wrapped onto a second line rather than cut, because the box
exists to say which file is about to go.

**The unsaved buffers survive a quit.** The window's snapshot is the terminal's:
the same manifest, the same directory, the same seven-second timer and the same
write on the way out, because the format moved to `nn-shared` when the terminal
started honouring it. `Ctrl+Q` on a buffer with unsaved changes warns once, and
the second press ends the session -- and now leaves the text behind, so the next
start offers it back on the bar as `Restored 1 unsaved buffer(s) from the last
session`, in the window's own sentence. The timer is the same preference, so an
autosave interval set in either front-end is in force in both, and turning it
off clears the snapshot in both. A file named on the command line keeps the
front and the recovered buffers queue behind it, which is the window's rule: the
name is what the user asked to see.

**The Help menu opens pages.** Its five link rows -- `Neko++ Home`, `Neko++
Issues`, the online user manual, `Neko++ Community (LinkedIn)` and the licence --
open in the terminal's browser, at the address the window opens, because the two
read them from one table rather than from a copy each. The window's answer to
these rows is the browser itself, which is why it writes nothing; a terminal's
browser opens on another screen, so the line under the text names the address it
asked for. A browser that will not start is the one thing that has to be said, in
the window's own words, or the row would look like a keystroke that did nothing.

**The view marks** are the six "Show Symbol" rows a cell can carry: spaces and
tabs, the end of a line, the indent guide, non-printing characters, control
characters, and the soft break of a wrapped line. The window draws them as quads
in the blank cells of a line; a terminal has no quads, so each is a character --
`·` for a space, `→` in the first cell of a tab, `¶` one cell past the line's
last character, `│` on the last cell of each level of indentation, `□` for a
character with no glyph of its own, and `↩` in the margin of a row that
continues a wrapped line. All of them are drawn in the theme's own mark colour.

Two rules decide which cell a mark may take, and both follow from a cell holding
one character. A mark takes a blank cell and nothing else, so no character is
ever covered, and the caret wins the cell it stands on: a mode that hid the
cursor would be a mode that lost it. The wrap symbol is the one mark with
nowhere of its own to go, because a wrapped row is full by definition; the
fold's cell on a continuation row is free -- a row with no number on it has no
fold to mark either -- so that is where it goes, at the start of the row that
continues rather than at the end of the row that broke, which is the same break
seen from the other side. The window's chevron sits in a margin past the last
column, and a terminal has no such margin.

A character with no glyph is a blank cell whether the mark is on or not: writing
the byte to the terminal would not draw a box, it would move the cursor, change
a colour or ring the bell. "Show All Characters" is a command and not a seventh
row, as in the window: it turns the five rows above it on together or all of
them off, so the menu cannot reach a state where "all" is on and one of the rest
is not. As in the window too, the rows are held in memory and not written to the
settings file, so a shell started again starts with them off, and the bar below
the text says which way each row went because a terminal has no tick to leave in
a menu.

**The character panel** is the window's "Insert Character" palette: the 256 code
points of Latin-1 in a sixteen by sixteen table, "Insert Character" on the top
rule and the code point -- in hex, then in decimal, then the word `control` when
it is one -- on the bottom one. The four arrows walk it and wrap at its edges,
because the arrows are how a cell is reached when there is no pointer; `Enter`
inserts what the cursor stands on and leaves the table up, because picking one
character out of a table is rarely the whole errand, and the box-drawing set is
used a row at a time. A cell with no glyph of its own is the same square the
view marks use, drawn dim, and it cannot be inserted: the window refuses it for
the same reason, since a NUL or a BEL in a file is invisible here and a surprise
for every tool that reads it afterwards.

The panel is a palette and not a dialog, which is the window's rule too: the
arrows, `Enter` and `Escape` are the table's, and every other key still reaches
the document, so a reader can keep typing with it up. `Escape` puts it away. It
opens from "Character Panel" in the Edit menu; its `Ctrl+Alt+C` does not arrive,
for the reason the paragraph on keys gives.

## The Menus

The menu is Notepad++'s, row for row, because a user who knows where a command
lives should not have to learn a second arrangement. Each subsection below lists
every row, with its default shortcut in parentheses. Submenus are indented.

A row with no shortcut can still be bound: "Shortcut Mapper" lists every
bindable command, and the keymap file accepts any chord for any of them.

### File

The document's lifecycle. Recent files are labelled with the file name alone --
a dropdown is a fixed width, and a full path would either be truncated or make
the menu enormous -- and there are at most ten of them.

"Open Containing Folder" is a submenu because on Linux the three rows really are
three programs: the desktop's file manager, `cmd` (a terminal) and PowerShell.
All three open a terminal or a file manager in the document's directory, and the
row is disabled for an unsaved document. "Open in Default Viewer" hands the file
to the desktop's own handler rather than to the editor. "Reload from Disk"
re-reads the file and discards unsaved changes after asking.

The save family is ordinary except for one row: "Save a Copy As" writes the
buffer to a path and leaves the tab pointing at the original, which is what a
user wants when exporting a fragment without renaming the document.

"Close Multiple Documents" holds the five ways to close a set: everything but
the active document, everything but the pinned ones, everything to the left,
everything to the right, and everything with no unsaved changes. "Move to
Recycle Bin" uses the XDG trash, so the file is recoverable.

A single "Close" asks before it throws anything away. A document with unsaved
changes opens a question -- `Save changes to notes.txt?`, or
`Save this new file?` for a buffer with no name -- answered by Save, Don't Save
and Cancel: Enter takes Save, Escape and the last button take Cancel, `S`, `D`
and `C` reach the three directly, and the destructive answer is never the
chosen one, so a stray Enter cannot discard the work. An answer of Save over an
untitled buffer opens Save As and closes the tab once the path is known; a Save
As that is cancelled closes nothing. A clean document closes on the keystroke
without a question. The five bulk closes above still refuse a set that holds
unsaved work rather than asking once per document. Both front-ends ask the
question, and each draws its own box: a centred frame with buttons in the
window, the same frame with the buttons bracketed in the terminal.

"Load Session" and "Save Session" write the same file the editor uses for its
own resume, which makes a session a document rather than a hidden state.

"Rename" asks `Rename to:` with the current file name already in the field, and
a bare name is taken beside the old file rather than under the working
directory -- which is what a reader typing `notes.txt` means. An existing target
is refused before the rename rather than after it. The terminal asks the same
question with the same label and runs the same three steps: check, rename, and
move the tab to the new name.

The last three rows of the block are the manual's three. "Restore Recent Closed
File" opens the newest entry that no tab holds and "Open All Recent Files" opens
every entry that no tab holds, so neither row can put a second buffer on a file
already in front; the terminal says one line for the whole row -- `opened 2 recent
files` -- rather than one per file. "Clear Recent" empties the list.

- New (`Ctrl+N`)
- Open... (`Ctrl+O`), which starts in the directory the Default Directory row
  names: the document's own by default, or the directory the last answered
  dialog was in
- The recent files, one row each, by file name: ten of them by default, as many
  as the Recent Files Count row says (1 to 30). With Recent Files in Submenu on,
  they and the three rows below stand in a `Recent Files` submenu instead of
  directly in the File menu
- Restore Recent Closed File
- Open All Recent Files
- Clear Recent
- Open Containing Folder
  - Explorer
  - cmd
  - PowerShell
  - Folder as Workspace
- Open in Default Viewer
- Open Folder as Workspace...
- Reload from Disk (`Ctrl+Alt+R`)
- Save (`Ctrl+S`)
- Save As... (`Ctrl+Shift+S`), which appends the document's first extension to
  a name typed without one when the Append Extension row is on
- Save a Copy As...
- Save All (`Ctrl+Alt+S`)
- Rename...
- Close (`Ctrl+W`)
- Close All (`Ctrl+Shift+W`)
- Close Multiple Documents
  - Close All but Active Document
  - Close All but Pinned Documents
  - Close All to the Left
  - Close All to the Right
  - Close All Unchanged
- Move to Recycle Bin
- Load Session...
- Save Session...
- Print... (`Ctrl+P`)
- Print Now (`Ctrl+Alt+Shift+P`)
- Exit (`Ctrl+Shift+Q`)

### Edit

Notepad++'s largest menu, and almost all of it is submenus, because a flat list
would be sixty rows long. Undo and redo group by edit rather than by keystroke:
typing a word is one step, and so is one paste.

"Begin/End Select" and its column-mode twin mark an anchor and let the caret
move freely until the second press closes the selection; that is how a selection
larger than the screen is made without holding a button.

"Insert" writes the local time in one of three shapes: `HH:MM:SS`, the long
form, and a `strftime` pattern the user supplies once and reuses. The local time
comes from the C library's time zone data rather than a date crate.

All three are in the terminal, from the same `nn_core::datetime::format_local`,
and the customized row opens on the pattern the settings file holds -- so a
pattern written once in either front-end is the one the other starts from, and
the answer is saved before the stamp is written.

"Copy to Clipboard" copies the full path, the file name, the directory, or every
open file's name or path -- one per line, in tab order.

"Indent" and "Unindent" move the selected lines by one tab stop. "Convert Case
to" has eight rows because the eight are genuinely different: forced uppercase,
lowercase, Proper Case and its blend (which leaves words that already contain a
capital alone), Sentence case and its blend, inverted case, and random case for
testing a case-sensitive parser.

"Line Operations" sorts, dedupes, trims, joins, splits and reorders lines; it is
described in "Line Operations".

"Split Lines" and the two blank-line rows are in the terminal as well. The split
asks `Split on:` and starts on a comma, then runs `nn_core::lines::split` -- the
same function the window calls -- so a delimiter of a space is a delimiter there
too, and the pieces are trimmed the same way. The blank-line rows leave the caret
where it was, which is what makes the second press add a second line rather than
move.

"Comment/Uncomment" uses the active language's own comment syntax, so `--` in a
SQL file and `#` in a shell script, with block comments where the language
defines a pair.

"Auto-Completion" reaches word completion from the document, function
completion from the symbol scan, parameter hints, and path completion against
the filesystem.

"EOL Conversion" and "Blank Operations" are the two groups a user reaches for
when a file arrives with CRLF, LF or CR line endings: converting between them,
and trimming, converting end-of-line runs to spaces, and switching between
tabs and spaces.

"On Selection" opens the selected text as a file, opens its folder, redacts it
in place with a fixed-width mask, or searches the internet for it -- with an
editable engine template.

The terminal has the first three. A selection that names a folder opens the
workspace tree; one that names a file opens it as a tab beside the buffer it was
written in; one that names nothing says `Select a path first`. Redaction writes
the same block character the window writes, once per selected character, so the
field keeps its width and the value cannot be read back out of a log. A
selection that spans lines comes back as one run of blocks: the line endings
were characters too, and keeping them would keep the shape of what was hidden.

"Change Search Engine" is the row that edits that template: `Search URL:` opens
on the address in force, with `%s` where the query goes, and the answer is
written to the settings file as `search_engine` so the next search uses it. The
terminal asks the same question on the same key, so a template changed in one
front-end is the one the other searches with.

Multi-select is the multi-caret feature: add every occurrence of the selection,
or the next one, under one of four matching rules, then edit all of them at
once. "Column Mode" makes the next drag a rectangle; "Column Editor" inserts
text or a number series at one column of every selected line.

The last rows are the panels: the character panel, the clipboard history (ten
entries, newest first, consecutive duplicates collapsed), and read-only, which
can be set for the current document or for every document and cleared again.

- Undo (`Ctrl+Z`)
- Redo (`Ctrl+Y`)
- Cut (`Ctrl+X`)
- Copy (`Ctrl+C`)
- Paste (`Ctrl+V`)
- Delete
- Select All (`Ctrl+A`)
- Begin/End Select
- Begin/End Select in Column Mode
- Insert
  - Date Time (short)
  - Date Time (long)
  - Date Time (customized)
- Copy to Clipboard
  - Copy Current Full File path
  - Copy Current Filename
  - Copy Current Dir. Path
  - Copy All Filenames
  - Copy All File Paths
- Indent
  - Increase Line Indent (`Ctrl+]`)
  - Decrease Line Indent (`Ctrl+[`)
- Convert Case to
  - UPPERCASE (`Ctrl+Shift+U`)
  - lowercase (`Ctrl+U`)
  - Proper Case
  - Proper Case (blend)
  - Sentence case
  - Sentence case (blend)
  - iNVERT cASE
  - ranDOm CasE
- Line Operations
  - Duplicate Current Line (`Ctrl+D`)
  - Remove Duplicate Lines
  - Remove Consecutive Duplicate Lines
  - Split Lines
  - Join Lines
  - Move Up Current Line (`Ctrl+Shift+Up`)
  - Move Down Current Line (`Ctrl+Shift+Down`)
  - Remove Empty Lines
  - Remove Empty Lines (Containing Blank characters)
  - Insert Blank Line Above Current
  - Insert Blank Line Below Current
  - Reverse Line Order
  - Randomize Line Order
  - Sort Lines Lexicographically Ascending
  - Sort Lines Lex. Ascending Ignoring Case
  - Sort Lines In Locale Order Ascending
  - Sort Lines As Integers Ascending
  - Sort Lines As Decimals (Comma) Ascending
  - Sort Lines As Decimals (Dot) Ascending
  - Sort Lines By Length Ascending
  - Sort Lines Lexicographically Descending
  - Sort Lines Lex. Descending Ignoring Case
  - Sort Lines In Locale Order Descending
  - Sort Lines As Integers Descending
  - Sort Lines As Decimals (Comma) Descending
  - Sort Lines As Decimals (Dot) Descending
  - Sort Lines By Length Descending
- Comment/Uncomment
  - Toggle Single Line Comment (`Ctrl+Q`)
  - Single Line Comment
  - Single Line Uncomment
  - Block Comment
  - Block Uncomment
- Auto-Completion
  - Function Completion (`Ctrl+Shift+Space`)
  - Word Completion (`Ctrl+Space`)
  - Function Parameters Hint (`Ctrl+Shift+Alt+Space`)
  - Function Parameters Previous Hint
  - Function Parameters Next Hint
  - Path Completion (`Ctrl+Alt+Space`)
- EOL Conversion
  - Windows (CR LF)
  - Unix (LF)
  - Macintosh (CR)
- Blank Operations
  - Trim Trailing Space
  - Trim Leading Space
  - Trim Leading and Trailing Space
  - EOL to Space
  - Trim both and EOL to Space
  - TAB to Space
  - Space to TAB (All)
  - Space to TAB (Leading)
- On Selection
  - Open File
  - Open Containing Folder in Explorer
  - Redact Selection
  - Search on Internet
  - Change Search Engine...
- Multi-select All
  - Ignore Case & Whole Word
  - Match Case Only
  - Match Whole Word Only
  - Match Case & Whole Word
- Multi-select Next
  - Ignore Case & Whole Word
  - Match Case Only
  - Match Whole Word Only
  - Match Case & Whole Word
- Undo the Latest Added Multi-Select
- Skip Current & Go to Next Multi-select
- Column Mode...
- Column Editor...
- Column Editor: Insert Number...
- Character Panel (`Ctrl+Alt+C`)
- Clipboard History
- Read-Only in Neko++
  - Read-Only on Current Document
  - Read-Only for All Documents
  - Clear Read-Only for All Documents

### Search

The find bar is docked along the bottom by default: the pattern field, then a
row of eleven setting chips, then the action buttons, which wrap into as many
rows as the window's width needs. `Ctrl+H` adds the replacement field and its
three swap buttons above the chips. Notepad++'s dialog has a Transparency
pull-down; a bar docked to the window edge has nothing to fade over, which is why
turning on "Floating Search" in Preferences exists: it draws the same search as
the dialog, transparency included, and leaves the docked bar for those who would
rather not lose the lines to a panel.

The eleven chips are the dialog's checkboxes in the dialog's order: match case,
match whole word only (the slot becomes ". matches newline" once the pattern is
a regular expression, because a whole word is not a thing a regex has), normal,
extended and regular expression search mode, wrap around, in selection, and the
two direction chips. The last two are the mark tab's, which a dialog gets from a
second tab: "B" bookmarks every match as it marks it, and "P" is "Purge for each
search", which clears the marks left by earlier searches before laying down the
new ones. Without "P", marks of different styles accumulate, which is what makes
several searches visible at once.

Two of the eleven move on their own, from the rule in `nn_core::search` that
both front-ends read: an escape typed into the pattern switches Normal to
Extended, and a bar opened over more than 1024 characters of selected text
lights "in selection", because a search for a block that long is a search inside
it.

Both fields remember what was searched for. `Alt+Down` or the little arrow at the
right end of the field opens the list, and the twenty most recent entries are
kept, eight of them visible at a time. The list hangs over the document, so a
click in it counts as a click on the bar even though the list is outside the
bar's own rectangle. With the list open, the arrows stand on an entry and
`Delete` removes it from the history -- the manual's way of clearing a pattern
that is no longer worth keeping -- and the list is written to
`find_history.txt` at once, because a delete a restart undoes is not a delete.
The terminal reads and writes that same file, so the two front-ends share one
history; there the list is stepped in the field itself, with `Ctrl+P` and
`Ctrl+N`, and `Delete` removes the entry the field is showing.

Two of the chips move on their own, as the manual describes. Typing a `\n`, a
`\t` or another escape Extended mode reads switches the reading from Normal to
Extended in the keystroke that completes it, because a pattern that just grew an
escape is a pattern about a character nobody can type into a one-line field.
Only an escape that parses counts, so a path typed into a Normal-mode field
stays a path, and a reading chosen by hand afterwards is kept until another
escape is typed. And a bar opened over more than 1024 characters of selected
text lights "In selection" by itself: a search for a block that long is a search
inside it rather than for it, which is the manual's number and its reason.

The bar is incremental in the sense that matters -- the count updates as you
type -- and it never moves the caret until you ask for the next match.

Behind the bar sit the buttons Notepad++ 8.9 has: Find Next, Count, Find All in
Current Document, Find All in All Opened Documents, Replace, Replace All, Replace
All in All Opened Documents, Mark All, Clear Marks, and Close. The three
replacement buttons only appear with `Ctrl+H`, the way the dialog disables them
in find mode. "Find All" fills the results panel below the bar instead of
opening the dialog's own list, and clicking a row there opens the file at the
line. Each of the three swap buttons does one of the pull-down's three entries,
because three small buttons cost one click where a pull-down costs two.

The two "Find All" commands are in the Search menu as well, so the terminal
reaches them the same way: the bar there is one row of marks and has no room for
buttons. They list the matches of the buffers rather than of the disk, so a
document nobody has saved is searched, and a row from one switches to its tab
instead of opening a path that does not exist.

"Find (Volatile) Next" and its previous sibling search without changing what is
remembered as the search. "Select and Find Next" starts a selection at the
caret and extends it to the next match, which is how a list of occurrences is
built one keystroke at a time.

All four selection rows are in the terminal, with the same two behaviours and
the same wrapping. `nn_core::next_match` is what decides a step in both
front-ends, so the same key lands on the same hit whichever one is running, and
neither asks a bar to be open: they read the selection, or the word under the
caret when there is none.

"Find in Files" is one field with two optional suffixes:
`pattern in directory filters *.rs *.toml !vendor`. The directory half is only
taken when it names a real directory, so a pattern that happens to contain
" in " still searches for itself. The default directory is the active file's
folder, because find-in-files means find in the files around this one. The
filters clause comes last and its terms are separated by spaces, semicolons or
commas; a term that starts with `!` is an exclusion and wins over the terms that
name what to include, which is what `!vendor` or `!*.min.js` is for. An
exclusion that names a directory prunes it whole, so the walk never descends
into it. Two preferences decide how far the walk goes: a folder whose name
starts with a dot is skipped unless "Search Hidden Folders" is on, and the walk
stops below "Search Depth" levels, which is 24 by default. The directory in the
clause is counted as the top of the search, so a depth of one reads that folder
and the files in it. A file is read the way opening it reads it, so a UTF-16 or
Windows-1252 document is searched rather than skipped, and a file that is not
text at all -- a PNG, an object file -- is passed over. Hits
stream into the results panel as the walk proceeds, and clicking one opens the
file at the line. "Find in Projects" runs the same search over every project
root, with the same clauses.

"Replace in Files..." takes that same line with the replacement on the end of it:
`needle => pin in ~/src filters *.rs !vendor`. It counts first and asks -- "Replace
412 in 37 files?" -- and writes only when the question is answered, because a
tree-wide replace is the one command here that no undo can take back. Each file
goes back out in its own encoding and with its own line endings, a file that
cannot be written is named instead of ending the walk, and a tab left open on one
of the changed files is reloaded, unless it has unsaved changes of its own. A
regex replacement expands its groups, so `^(\w+): (\w+)$ => $2 ($1)` turns
`name: Ada` into `Ada (name)`. The replacement is read by the same code the
find bar's is, so the escapes and the case folding are there too: a `\n` in it
puts a line ending into every file rewritten.

In HTML and XML, typing the `>` of an opening tag writes its partner and leaves
the caret between the two: `<div>` becomes `<div></div>`. A closing tag, a
comment, a declaration, a tag that closes itself and the twelve void elements
(`<br>`, `<img>`, `<hr>` and their nine relatives) are left alone, because each of
them either has its end already or needs none. The switch is `Auto-Close Tags` in
the preferences, and it is off for every other language whatever it says: a
`Vec<T>` in Rust is not a tag. Brackets and quotes are paired in both front-ends
by the same rule -- a `(` writes `()`, a `)` in front of a `)` steps over it
instead of doubling it -- which the terminal learned in this release. Which
pairs close is the Auto-Insert Pairs row, read from the settings file by both
front-ends, so a pair turned off is off in the window and in the terminal.

"Go to Matching Brace" jumps between the bracket under the caret and its
partner, using the highlighter's styles so a brace inside a string does not
count. "Select All In-between {} [] or ()" selects the text between the
innermost pair around the caret.

"Mark..." highlights every match of the search text. The five mark styles are
separate colours so several searches can coexist: "Style All Occurrences of
Token" and "Style One Token" paint matches, "Clear Style" removes one style or
all of them, "Jump Up" and "Jump Down" walk the marks of one style, or of
every style in document order when "Find Mark Style" is chosen. "Copy Styled
Text" copies the text inside one style's marks, one match per line, and "All
Styles" copies every style in turn. The name says markup; what it copies is the
matches, because a clipboard is text rather than a colour.

The bookmark rows operate on lines rather than on text: toggle, next, previous,
clear, cut the bookmarked lines, copy them, paste over them, remove them, remove
the ones that are not bookmarked, and invert the set. Bookmarks survive edits to
other lines because they belong to lines, not to offsets.

"Find characters in range..." asks for one code point, in decimal or in `0x`
hex, and selects its next occurrence after the caret. It is the way to find a
stray character that has no name to type -- a non-breaking space, a soft hyphen,
a zero-width joiner -- without writing a regex for it. The terminal asks the same
question with the same label and says `Found '\u{a0}' at 12` on the bar, in the
window's wording, because the character has no printable form to show.

- Find... (`Ctrl+F`)
- Find in Files... (`Ctrl+Shift+F`)
- Find Next (`F3`)
- Find Previous (`Shift+F3`)
- Select and Find Next
- Select and Find Previous
- Find (Volatile) Next
- Find (Volatile) Previous
- Replace... (`Ctrl+H`)
- Incremental Search (`Ctrl+Alt+I`)
- Search Results Window
- Next Search Result
- Previous Search Result
- Go to... (`Ctrl+G`)
- Go to Matching Brace (`Ctrl+B`)
- Select All In-between {} [] or ()
- Mark...
- Change History
  - Go to Next Change
  - Go to Previous Change
  - Clear Change History
- Style All Occurrences of Token
  - 1st Style
  - 2nd Style
  - 3rd Style
  - 4th Style
  - 5th Style
- Style One Token
  - 1st Style
  - 2nd Style
  - 3rd Style
  - 4th Style
  - 5th Style
- Clear Style
  - Clear 1st Style
  - Clear 2nd Style
  - Clear 3rd Style
  - Clear 4th Style
  - Clear 5th Style
  - Clear all Styles
- Jump Up
  - 1st Style
  - 2nd Style
  - 3rd Style
  - 4th Style
  - 5th Style
  - Find Mark Style
- Jump Down
  - 1st Style
  - 2nd Style
  - 3rd Style
  - 4th Style
  - 5th Style
  - Find Mark Style
- Copy Styled Text
  - All Styles
  - 1st Style
  - 2nd Style
  - 3rd Style
  - 4th Style
  - 5th Style
  - Find Mark Style
- Bookmark
  - Toggle Bookmark (`Ctrl+F2`)
  - Next Bookmark (`F2`)
  - Previous Bookmark (`Shift+F2`)
  - Clear All Bookmarks
  - Cut Bookmarked Lines
  - Copy Bookmarked Lines
  - Paste to (Replace) Bookmarked Lines
  - Remove Bookmarked Lines
  - Remove Non-Bookmarked Lines
  - Inverse Bookmarks
- Find characters in range...

### View

Tab navigation, tab colour and the tab strip's own ordering live here, because
they are about how the documents are arranged rather than what is in them.

"Always on Top", "Toggle Full Screen Mode" and "Distraction Free Mode" are three
separate switches: one changes the window's stacking, one its size, one how much
furniture is drawn. Two preferences take one bar each, the menu bar and the
status bar, for a window that wants the room without the rest of
distraction-free mode going with it. A hidden menu bar comes back on F10 and
goes again on the next press; that reveal lasts for the session and the next
launch starts hidden, as the preference says. "Post-It" sets two of them at once
-- always on top and no chrome -- because a note kept beside your work has to
stay visible and has to be small.

"Playground" is the fourth, and the only one that hands the whole window to
something else. It is a page of code with a kitten on it; the document is
untouched and `Escape` comes back. It has a chapter of its own, below.

"View Current File in" offers Firefox, Chrome, Edge and IE. On Linux the four
labels are deliberate: none of them can be honoured as a *specific* browser, so
all four open the desktop's default handler, and the labels stay because a user
looking for the row should find it where Notepad++ put it. A missing browser is
not a dead row.

All four are in the terminal, over the same two functions: `file_url` builds the
`file:` address of the document and the row hands it to the handler its label
names. A buffer that has never been saved has no address to open, and says so in
the window's words. The bar names the address, because a terminal's browser opens
on another screen and a row that wrote nothing would look like a keystroke that
did nothing.

"Show Symbol" controls what is drawn in place of invisible characters: spaces
and tabs, end-of-line, non-printing characters, control characters and the
Unicode end-of-line glyph, all of them at once, the indent guide, and the wrap
symbol at a soft line break.

"Zoom" changes the font size in steps; the status bar shows the percentage when
it is not 100. "Synchronize Across Views" makes one pane's zoom apply to both.

"Move/Clone Current Document" moves the active tab to the other pane or copies
it there, and the last two rows open the document in a second *process* rather
than a second pane.

The "Tab" submenu holds the nine numbered tabs, the four navigation rows, the
four reordering rows and the five colours plus "Remove Color". The numbered
rows are a Notepad++ habit that survives because it is faster than counting.

"Word wrap" wraps long lines at the pane's width; the wrap is soft, so nothing
is written to the file. The choice belongs to the document rather than to the
program, as it does in Notepad++, so one tab can be wrapped prose and the tab
beside it unwrapped code, in a single window. A document that has never been
told follows the Preferences row, and the first press of the command records
the opposite of what that row gives it. The session remembers the answer per
tab. "Focus on Another View" moves the keyboard to the other pane. "Hide Lines" hides exactly the lines the selection covers, whether or not
anything there is foldable -- nothing is deleted, and "Unfold All" brings it
back.

The folding rows are described in "Folding". "Summary..." opens a sheet with
the file's full path, its size in bytes, its characters without the line
endings, its words and its lines, and the two dates the file carries. Both
programs show the same rows: the window in a centred box with a Close button,
the terminal in a box whose last row says which key puts it away.

"Project Panels" opens one of three project trees. "Folder as Workspace" opens
the directory tree. "Document Map" is the minimap. "Document List" is the list
of open documents. "Function List" is the symbol panel.

"Synchronize Vertical Scrolling" and its horizontal twin tie the two panes
together, which is what makes a split useful for comparing two versions of a
file. "Monitoring (tail -f)" reloads the active document whenever it changes on
disk without asking, for a log file that is still being written.

- Always on Top
- Toggle Full Screen Mode (`F11`)
- Post-It
- Distraction Free Mode (`F12`)
- Playground (`Ctrl+Alt+K`)
- View Current File in
  - Firefox
  - Chrome
  - Edge
  - IE
- Show Symbol
  - Show Space and Tab
  - Show End of Line
  - Show Non-Printing Characters
  - Show Control Characters & Unicode EOL
  - Show All Characters
  - Show Indent Guide
  - Show Wrap Symbol
- Zoom
  - Zoom In (Ctrl+Mouse Wheel Up) (`Ctrl++`)
  - Zoom Out (Ctrl+Mouse Wheel Down) (`Ctrl+-`)
  - Restore Default Zoom (`Ctrl+0`)
  - Synchronize Across Views
- Move/Clone Current Document
  - Move to Other View (`Ctrl+Alt+Shift+Right`)
  - Clone to Other View (`Ctrl+Alt+Shift+Left`)
  - Move to New Instance
  - Open in New Instance
- Tab
  - 1st Tab
  - 2nd Tab
  - 3rd Tab
  - 4th Tab
  - 5th Tab
  - 6th Tab
  - 7th Tab
  - 8th Tab
  - 9th Tab
  - First Tab
  - Last Tab
  - Next Tab (`Ctrl+PageDown`)
  - Previous Tab (`Ctrl+PageUp`)
  - Move to Start
  - Move to End
  - Move Tab Forward
  - Move Tab Backward
  - Apply Color 1
  - Apply Color 2
  - Apply Color 3
  - Apply Color 4
  - Apply Color 5
  - Remove Color
- Word wrap (`Ctrl+Alt+W`)
- Focus on Another View
- Hide Lines
- Fold All (`Ctrl+Alt+A`)
- Unfold All (`Ctrl+Alt+Shift+F`)
- Fold Current Level
- Unfold Current Level
- Fold Level
  - 1
  - 2
  - 3
  - 4
  - 5
  - 6
  - 7
  - 8
- Unfold Level
  - 1
  - 2
  - 3
  - 4
  - 5
  - 6
  - 7
  - 8
- Summary...
- Project Panels
  - Project Panel 1
  - Project Panel 2
  - Project Panel 3
- Folder as Workspace
- Document Map
- Document List
- Function List (`Ctrl+Alt+L`)
- Synchronize Vertical Scrolling
- Synchronize Horizontal Scrolling
- Monitoring (tail -f)

### Encoding

Two halves with different meanings, and confusing them corrupts files. The top
rows *reinterpret* the bytes already in the file: the file is unchanged, the
same bytes are read again under a different assumption, which is the only way to
recover a file whose encoding was guessed wrong. The "Convert to" rows *re-encode*
the text in memory, so the next save writes different bytes.

ANSI means Windows-1252, which is what Notepad++ means by it. UTF-8 is available
with and without a byte-order mark, and UTF-16 in both byte orders. Everything
else is under "Character sets", grouped by script the way Notepad++ groups them:
13 groups and 41 code pages, from ISO 8859-1 through the OEM and Windows code
pages to KOI8-R and TIS-620. A file that does not decode cleanly is reported,
not silently mangled.

The set is guessed when a file opens, in this order: a byte-order mark, then
whether the bytes are valid UTF-8, then what the file says about itself, then
Windows-1252 or ISO 8859-1 -- Windows-1252 when the file holds a byte that only
that set gives a character to, which is the curly quote, the em dash and the euro
sign a Windows editor writes, and ISO 8859-1 as the last resort that can read any
byte. What a file says about
itself is the XML declaration (`<?xml version="1.0" encoding="ISO-8859-15"?>`)
or an HTML `meta` element, in either spelling -- `<meta charset="windows-1252">`
and the older `content="text/html; charset=..."` -- read from the first kilobyte,
because a declaration is ASCII whatever the body is and has to be readable
before the body is decoded. A declaration never overrides bytes that are valid
UTF-8: a header can be wrong, and bytes cannot. A declared set this build has no
table for -- `shift_jis`, `gb2312` -- leaves the ISO 8859-1 fallback in place
rather than guessing at a set it cannot write. `ISO-8859-15`, `iso_8859_15`,
`latin9` and `cp1252` are all read, because a document writes whichever spelling
its editor wrote.

A comment can say the same thing, which is where an editor with no declaration
to write puts it. Three spellings are read: a vim modeline (`fenc=` or
`fileencoding=` after `vim:`, `vim<` or `ex:`, in the first or the last five
lines, as vim itself reads them), an Emacs `-*- ... -*-` block on the first
line, and Python's PEP 263 comment on either of the first two. Only a modeline
is honoured at the foot of the file: a `coding:` comment in the middle of a
source file is a comment about coding. `fileformat=dos` and the rest of a
modeline are deliberately left alone, because a comment should not be able to
rewrite a file's line endings on the next save. The reading is bounded at both
ends -- four kilobytes at the top and four at the bottom -- so a
hundred-megabyte log is not read whole to look for a comment it does not have.

- ANSI
- UTF-8
- UTF-8-BOM
- UTF-16 BE BOM
- UTF-16 LE BOM
- Character sets
  - Arabic
    - ISO 8859-6
    - OEM 720
    - Windows-1256
  - Baltic
    - ISO 8859-4
    - ISO 8859-13
    - OEM 775
    - Windows-1257
  - Celtic
    - ISO 8859-14
  - Cyrillic
    - ISO 8859-5
    - KOI8-R
    - KOI8-U
    - Macintosh
    - OEM 855
    - OEM 866
    - Windows-1251
  - Central European
    - OEM 852
    - Windows-1250
  - Eastern European
    - ISO 8859-2
  - Greek
    - ISO 8859-7
    - OEM 737
    - OEM 869
    - Windows-1253
  - Hebrew
    - ISO 8859-8
    - OEM 862
    - Windows-1255
  - North European
    - OEM 861
    - OEM 865
  - Thai
    - TIS-620
  - Turkish
    - ISO 8859-3
    - ISO 8859-9
    - OEM 857
    - Windows-1254
  - Western European
    - ISO 8859-1
    - ISO 8859-15
    - OEM 850
    - OEM 858
    - OEM 860
    - OEM 863
    - OEM 437
    - Windows-1252
  - Vietnamese
    - Windows-1258
- Convert to ANSI
- Convert to UTF-8
- Convert to UTF-8-BOM
- Convert to UTF-16 BE BOM
- Convert to UTF-16 LE BOM

### Language

"None (Normal Text)" is the first row, because plain text is a language choice.
The 147 built-in languages are grouped under their first letter, which turns a
menu taller than the screen into a dozen short ones. Three of them are not
grouped, because Notepad++ added them after the grouped block was written and
never moved them in: KIXtart sits after J, and XML and YAML after V.

The language of a document decides its comment syntax, its keywords, its
folding rules, its function-list scan and its completion source. It is chosen
automatically and can be overridden from this menu; the override is remembered
per document, not per extension.

The terminal's Language menu carries the same rows -- None (Normal Text) and
every built-in language, grouped under the same letters -- and swaps in the same
lexer, so a document read as Haskell in one front-end is read as Haskell in the
other. It says the choice in the bar (`Language: Haskell`), from the name in
`nn_core::LANGS` rather than a second table.

Three declarations are read, in this order. The file's name first:
`Makefile`, `makefile`, `GNUmakefile`, `Makefile.am`, `CMakeLists.txt`,
`Dockerfile`, `Containerfile`, `meson.build`, `build.ninja`, the Nix files
(`flake.nix`, `default.nix`, `shell.nix`), `Jenkinsfile`, the Ruby files
(`Gemfile`, `Rakefile`, `Vagrantfile`, `Brewfile`, `Podfile`, `Guardfile`,
`Capfile`), `PKGBUILD`, `APKBUILD`, the shell startup files (`.bashrc` and its
family, `.profile`, `.zshrc` and its family), the Vim files (`.vimrc`,
`.gvimrc`), `SConstruct` and friends, and `Cargo.lock`/`Pipfile` as TOML. Then
the extension. Then the first line, when it is a `#!` line: `sh`, `bash`, `zsh`,
`ksh`, `dash`, `ash`, `python`, `pypy`, `perl`, `ruby`, `node`, `deno`, `bun`,
`lua`, `php`, `awk`, `sed`, `fish`, `tclsh`, `wish`, `Rscript`, `raku`, `nu`,
`elixir`, `escript`, `groovy`, `crystal` and `pwsh` are read through
`/usr/bin/env` when it is there, and a version suffix is trimmed, so
`python3.12` is Python. A name or an extension that names a language wins over a
shebang that disagrees; a shebang decides only when neither named one, which is
the order Notepad++ uses.

"User Defined Language" manages Notepad++'s `userDefineLang.xml`: define a
language in the editor, open the folder the files live in, or visit the
collection. Installed languages appear under "User-Defined"; the submenu exists
even when it is empty, so the menu does not change shape when the first one is
installed.

All three rows are in the terminal. The folder is handed to the desktop's handler
and the bar names which folder was opened, since a terminal has no file manager of
its own; the collection opens at the address the window opens. "Define your
language..." opens the file itself as a tab, because a form of a dozen fields is
a dialog and a cell grid has none: what a reader writes there is what Notepad++
reads, and saving the tab re-reads the definitions at once, so a new language
reaches the Language menu without a restart.

- None (Normal Text)
- User Defined Language
  - Define your language...
  - Open User Defined Language folder...
  - Notepad++ User Defined Languages Collection
- (none installed)
- User-Defined
  - @local:udl

### Settings

"Preferences..." is the settings dialog described in "Preferences". "Style
Configurator..." edits the sixteen style slots described in "Themes and the
Style Configurator".

"Theme" lists all 50 choices: System, which follows the desktop's colour-scheme
preference and falls back to dark when the desktop has no opinion; the two
built-in palettes, Light and Dark; and 47 named palettes. They are described in
"Themes and the Style Configurator".

"Shortcut Mapper" is a submenu rather than a dialog with Import and Export
buttons along its bottom edge, because this editor has no such dialog. The three
rows are the same three operations in the same place, one level down:
"Open Shortcut Mapper..." edits the bindings, "Import Notepad++ Config..." reads
a Notepad++ installation's `config.xml` and `shortcuts.xml`, and "Export
Shortcuts..." writes a `shortcuts.xml` a Notepad++ installation can load.

"Import" takes plugins and style themes: a `.wasm` file copied into the plugins
directory, or a `stylers.xml` whose colours become the current theme.

"Edit Popup ContextMenu" edits the editor's right-click menu.

- Preferences... (`Ctrl+,`)
- Style Configurator...
- Theme
  - System
  - Light
  - Dark
  - Ayu Dark
  - Ayu Light
  - Ayu Mirage
  - Catppuccin Frappe
  - Catppuccin Latte
  - Catppuccin Macchiato
  - Catppuccin Mocha
  - Darcula
  - Dracula
  - Everforest
  - Everforest Light
  - GitHub Dark
  - GitHub Dark Dimmed
  - GitHub Light
  - Gruvbox Dark
  - Gruvbox Light
  - Horizon
  - Iceberg
  - Kanagawa
  - Kanagawa Dragon
  - Kanagawa Lotus
  - Material Ocean
  - Material Palenight
  - Molokai
  - Monokai
  - Monokai Pro
  - Moonlight
  - Night Owl
  - Nightfox
  - Nord
  - Oceanic Next
  - One Dark
  - One Light
  - Panda Syntax
  - Quiet Light
  - Rose Pine
  - Rose Pine Dawn
  - Rose Pine Moon
  - Shades of Purple
  - Solarized Dark
  - Solarized Light
  - Synthwave 84
  - Tokyo Night
  - Tokyo Night Day
  - Tokyo Night Storm
  - Vitesse Dark
  - Zenburn
- Shortcut Mapper
  - Open Shortcut Mapper...
  - Import Notepad++ Config...
  - Export Shortcuts...
- Import
  - Import plugin(s)...
  - Import style theme(s)...
- Edit Popup ContextMenu

### Tools

Four digests, each with the same three sources. MD5, SHA-1, SHA-256 and SHA-512
are implemented in `nn-core` rather than pulled from a crate: they are the only
hashes the editor needs, they are short, and a dependency that exists to compute
them would be larger than the code.

"Generate..." opens a small dialog: the algorithm's name at the top, a field to
type in, the digest under it, and a `Copy` button. The digest is worked out as
the field is typed rather than when a button is pressed, which is what the
manual's two fields are for. An empty field is the document in front, so the
press that used to digest the whole buffer still does; what is typed is hashed
as it stands, spaces included. `Enter` copies the digest as the button does and
the hint under it says `Copied` until the next keystroke, and a click outside
the box closes it. "Generate from files..." hashes a file chosen from the
dialog. "Generate from selection into clipboard" hashes the selection and puts
the digest on the clipboard without touching the document, which is the one a
user actually wants when verifying a download.

The terminal asks the same question in its prompt line -- `Text to hash (empty:
the document):` -- and answers in the message bar while the digest goes to the
clipboard, because a cell grid has one line to spare and the dialog has three.

The three rows are in the terminal as well, one per digest: the document, the
selection, and a file. `nn_core::hash` computes the digest in both front-ends,
so a check made in the terminal is a check against the same number, and the bar
says the same sentence -- `MD5: ...`, or `MD5 of path/to/file: ...` -- while the
digest goes to the clipboard either way.

- MD5
  - Generate...
  - Generate from files...
  - Generate from selection into clipboard
- SHA-1
  - Generate...
  - Generate from files...
  - Generate from selection into clipboard
- SHA-256
  - Generate...
  - Generate from files...
  - Generate from selection into clipboard
- SHA-512
  - Generate...
  - Generate from files...
  - Generate from selection into clipboard

### Macro

"Start Recording" records the *editor calls* a user's keystrokes produce, not the
keystrokes themselves: a recorded `Insert("a")` means "insert an a at every
caret", so a macro recorded on a US layout replays correctly on an AZERTY one.
Replay goes through the same methods the keyboard does, so a macro cannot do
anything a person could not, and it inherits undo grouping and caret clamping.

Recording replaces the previous macro rather than appending, because a recorder
that silently appended would be impossible to reason about. "Save Current
Recorded Macro..." keeps the macro's steps and puts it in the Macro menu as a
row of its own, and "Run a Macro Multiple Times..." asks two questions: which
macro, then how often. The first takes `0` for the recording just made and `1`
upwards for the saved ones, counted the way the Macro menu names them; the second
takes a count or the word `all`, which replays the macro until an iteration
changes neither the document's length nor the caret -- the way a person walks a
block to the end of a file without counting the lines first -- up to the
thousand-iteration cap, so a macro that never settles still ends.

- Start Recording (`Ctrl+Shift+R`)
- Stop Recording
- Playback (`Ctrl+Shift+P`)
- Save Current Recorded Macro...
- Run a Macro Multiple Times...
- Delete Macro...
- The saved macros, one row each, below a separator

"Delete Macro..." asks which one, in the numbering the rows above use: answer
`2` and `Macro 2` goes, and what was `Macro 3` becomes `Macro 2`. Notepad++'s
single "Modify Shortcut / Delete Macro" dialog does both halves; here the
shortcut half is the Shortcut Mapper's, which lists the saved macros and the
saved run commands after the fixed rows -- the rows whose number is part of the
command (`play_saved_macro_2`, `run_saved_1`) -- so a chord can be given to one
of them and written to the keymap like any other. A chord on a deleted macro
goes with it, and the chords above it move down, because a number that suddenly
named a different recording would be worse than a chord that stopped working.

### Run

"Run..." takes a command line, substitutes `$(NAME)` macros for facts about the
current document, and hands the result to the shell. The macro names are
Notepad++'s, so an existing command line pastes in and works:
`$(FULL_CURRENT_PATH)`, `$(CURRENT_DIRECTORY)`, `$(FILE_NAME)`, `$(NAME_PART)`,
`$(EXT_PART)`, `$(CURRENT_WORD)`, `$(CURRENT_LINE)`, `$(CURRENT_LINESTR)`,
`$(CURRENT_COLUMN)`, `$(SELECTION)`, `$(NPP_DIRECTORY)`,
`$(NPP_FULL_FILE_PATH)`, and `$(SYS.NAME)` for an environment variable. An
unknown macro is left as literal text rather than expanded to an empty string,
because a typo that silently becomes nothing runs a command against the wrong
file.

`Tab` in the field completes the macro name the line ends on: the first of the
twelve that starts with what has been typed, in the order the list above puts
them, with nothing typed meaning the first. That is how the list is reachable
from the one place a command is typed, in a terminal that has no pull-down menu
to hang it from. A name this build does not know is still left as written, and
the bar says which one it was once the shell has complained: `no macro
$(CURRNET_LINE)` in the terminal, `Run: no macro $(CURRNET_LINE)` in the window,
with `Tab completes the names` after it. `$(EXT_PART)` keeps its dot, which is
what the manual's own variables menu promises, so `$(NAME_PART)$(EXT_PART)` is
the file name back again.

Commands can be saved, and a saved command appears as its own row in this menu,
labelled with the command itself: a name would be a second thing to invent.

"Delete Run Command..." asks for the number of one of them and removes it, in
both front-ends. Deleting a command is not editing a document, so it does not
ask twice: the prompt names the number, and the bar says which command went. The
chords on the commands above it move down with them, exactly as they do for
macros, because a chord that suddenly ran a different command would be worse
than one that stopped working.

Both front-ends run the same command line through the same expansion, and both
now collect what it prints: the command runs on a thread of its own, and its
output opens in a read-only tab with the exit status in the status bar. Until
this release the window spawned it detached, so a build's output went to
whatever terminal started the editor -- which, started from a desktop menu, is
no terminal at all. The tab is read-only so a console cannot be edited into a
lie about what the command said.

An answer on a thread is not a keyboard event, so while one command is out the
loop wakes five times a second instead of once: the output lands on its own,
without a keypress behind it. The command runs in the document's own folder, so
a relative path in it means what the tab shows rather than where the editor was
started.

A command line that is nothing but a web address is not handed to the shell: the
desktop opens it through `xdg-open`, which is the program that knows which
browser is installed, and the bar says so -- `Open: <address>` in the window,
`opening <address>` in the terminal. Only the four schemes a desktop answers --
`https`, `http`, `ftp` and `file` -- are read, and only when the whole line is
the address, because `curl https://...` is a command and the shell is right
about it. The document is still saved first when the row asks to be, so a
`$(FULL_CURRENT_PATH)` inside an address means the saved path.

"Validate shortcuts.xml" reads a shortcuts file and reports which rows this
build does not know, which is what makes an import trustworthy.

The commands themselves are in "Export Shortcuts...", under the section Notepad++
keeps them in, and an import brings them back: a user moving a Notepad++ folder
over gets their Run menu, chords and all, rather than the rows they have to retype.

- Run... (`F5`)
- Delete Run Command... (shown once something is saved)
- The saved commands, one row each (shown once something is saved)
- Validate shortcuts.xml

### Plugins

"Manage Plugins..." comes first, because it is the only row here that switches a
plugin on: it lists every plugin in the folder with `Enabled` or `Disabled`
beside it, and Space toggles the row under the cursor. A newly installed plugin
starts disabled, so the manager is where a user goes first. "Open Plugins
Folder..." follows, because it is how a user gets from "no plugins" to having
one, and "Reload Plugins" sits beside it: it re-reads the folder, so a `.wasm`
file copied in by hand is discovered without a restart.

Those three rows are always there. Under them, past a separator, sits one
submenu per *running* plugin, named exactly as the plugin names itself and
holding the commands it offers: `JSON` opens onto `Pretty Print`, `Minify` and
`Validate`. That is the shape a Notepad++ user already knows, and it is the one
that scales -- a plugin may have one command or a dozen, and a dozen more rows
in this dropdown would bury the three that manage it. Moving onto a submenu
opens it and the arrows then walk the commands inside, so reaching one is a step
to the right and a few down rather than a dialog, and Enter runs the row under
the pointer.

A plugin that is switched off gets no submenu. The folder holds what is
installed, the manager says which of those are running, and a submenu that opens
onto nothing would be a third place to look for the same state. Switching a
plugin on adds its submenu at once, inside the same session and without a
reload; switching it off takes the submenu away. The same commands are reachable
over the protocol as well, as described in "Plugins over MCP".

The rows inside a submenu are literal. A plugin's name and its commands are
written by the plugin, in its own words, so no catalog renames them and nothing
is looked up in the translation tables. A command called "Undo" is that plugin's
Undo and not the editor's, and translating a stranger's vocabulary would be a
guess at what it does. The three management rows above the separator belong to
the editor and are translated like any other.

With nothing in the folder the menu still has a row saying so: an empty dropdown
reads as a bug rather than as an empty list. A folder that holds plugins gets no
such row -- saying "none installed" about five installed plugins would be worse
than saying nothing.

Plugins are described in "Plugins".

- Manage Plugins...
- Open Plugins Folder...
- Reload Plugins
- A submenu per running plugin, holding its commands (once one is switched on)
- No Plugins Installed (when the folder is empty)

### Window

The Window menu is about which document is where, not about the text. "Sort By"
orders the tab strip by name, path, type, content length or modification time,
each in both directions -- ten rows, and they sort tabs rather than lines.

"Windows..." lists every open document with its title and marks the active one,
which is the way to find a file when the strip has more tabs than fit. "Recent
Window" switches to the document that was active before this one.

- Sort By
  - Name A to Z
  - Name Z to A
  - Path A to Z
  - Path Z to A
  - Type A to Z
  - Type Z to A
  - Content Length Ascending
  - Content Length Descending
  - Modified Time Ascending
  - Modified Time Descending
- Windows...
- Recent Window

### Help

"Command Line Arguments..." opens this build's own usage text, so the switches
are discoverable from inside the program.

The four link rows open this project's own pages on GitHub, so a label and a
destination no longer disagree. "Neko++ Home" opens the repository, whose README
says what the editor is and how to build it. "Neko++ Issues" opens its issue
tracker, which is where a bug report or a question goes. "Neko++ Online User
Manual" opens the reference document itself, rendered from the same markdown the
PDF is built from. "Neko++ Community (LinkedIn)" opens the author's LinkedIn
profile, the same address the About box carries.

Until this release those rows went to Notepad++'s home page, its repository, its
user manual and its forum, which were the closest thing to documentation for
these features while this project had no pages of its own.

"Neko++ License (GPLv3)" opens the GNU project's page for the licence the source
is under. It sits below a separator of its own because it is not a page about this
project: it is the terms, and a user checking them is asking a different question
from a user looking for the issue tracker. The complete text also travels with the
program -- in `LICENSE` in the source tree, in `/usr/share/doc/npp/` in the
package, and in the AppImage -- because a link needs a network and a licence
should not.

"Check for Updates..." asks the release page for a newer Neko++ and offers to
install it; "Updating" says what that check trusts and what it refuses. It is
the one row in this menu that reaches the network, and it is there so that the
check can also be asked for by hand -- a version that came out this morning is
not one the once-a-day check has seen.

"Debug Info..." reports the renderer, the adapter, the font system, the
configuration paths and the file list, which is what a bug report needs.
"About Neko++" is the box described in "About and Credits".

Both report rows are in the terminal, and both answer with the clipboard rather
than with a print: the window writes them to the terminal it was started from,
and this shell *is* that terminal, so printing would write over its own frame.
The lines are the same shape -- version, target, operating system, configuration
directory, documents, plugins, languages, theme -- with the terminal's own two
facts, the cell grid and whether the terminal takes per-cell colour. The bar says
which of the two was taken, and why.

- Command Line Arguments...
- Neko++ Home
- Neko++ Issues
- Neko++ Online User Manual
- Neko++ Community (LinkedIn)
- Neko++ License (GPLv3)
- Check for Updates...
- Debug Info...
- About Neko++

## Editing and the Caret Model

The editor is not a text box with extra keys. It has a selection model, several
carets, a rectangular mode, bracket pairing and an undo history that groups the
way a person thinks about edits.

### Carets and selections

A selection is an anchor and a caret. The anchor is where the selection started;
the caret is where it ends, so `anchor > caret` means the user selected
backwards. Keeping the direction means "extend the selection" behaves correctly
without a separate flag, and it is what lets Select and Find grow a selection one
match at a time.

More than one caret is allowed. A caret is added above or below with
`Ctrl+Alt+Up` and `Ctrl+Alt+Down`, or with Alt and a click; every caret has its
own selection, and typing, deleting, pasting and indenting apply at all of them.
`Ctrl+click` on a place that already has a caret takes it away again, which is
how a caret placed by mistake is undone without dropping the rest; the last one
is never removed, because a document with no caret has nowhere to type.
Multi-select (`Edit > Multi-select All` / `Next`) adds a caret at every match of
the selection under one of four rules: ignore case and whole word, match case
only, whole word only, or both. "Undo the Latest Added Multi-Select" removes the
last caret without touching the text, and "Skip Current & Go to Next
Multi-select" drops the current match and takes the next.

Every caret is clamped to a character boundary and to the line, and the
selections are normalised and merged when they overlap. That work is in
`selection.rs` and it is tested, because overlapping carets are how a
multi-caret editor corrupts a document.

### Motions

Left, right, up, down, word left, word right, line start, line end, document
start, document end, page up and page down. Each can extend the selection
instead of moving the caret. A vertical motion keeps the column where it can,
so walking down through short lines and back into long ones returns to the
column the user was on rather than to the end of the short line.

`Home` goes to the start of the line and `End` to just past its last character;
`Ctrl+Home` and `Ctrl+End` go to the ends of the document. There is no smart-home
row: a key that goes somewhere different depending on the text under the caret is
a key whose second press has to be remembered.

### The pointer

A press in the text area puts the caret on the character under the pointer, and a
drag from that press selects from where it landed to wherever the pointer is
now. Both come from one conversion: a window position has the pane's chrome --
the menu bar, the toolbar, the tab strip, the scroll offset -- taken off it
before it becomes a line and a column, so the caret appears under the pointer and
not a few lines below it. Ctrl with a press adds a caret instead of moving the
one there is, Shift with a press extends the selection, and Alt with a press or a
drag starts a rectangle.

A click has three sizes. One press takes a character, two take the run of text
under the pointer, three take the whole line the pointer is on. A *run* is a
word, a run of spaces, or a run of punctuation: a double click on the `.` of
`foo.bar` takes the dot, and one on the spaces in `a = b` takes the spaces. A
press past the end of a line counts as a press on the last character of that
line, and on an empty line it selects nothing rather than clearing what was
already selected.

Two presses count as one click when they land within four pixels and half a
second of each other, and a third has to pass the same test against the second.
A drag that begins with a double or triple click pulls the selection out by that
same unit, so dragging from a word takes whole words and dragging from a line
takes whole lines. A line selected with three presses carries its line ending, so
copying it and pasting gives a line rather than a line glued to its neighbour.

### Typing

Typing a printable character inserts it at every caret and coalesces with the
previous keystroke into one undo step. Anything that is not typing --
a paste, a line operation, a menu command -- breaks the group, so a word is one
step and the operation before it is its own.

Brackets and quotes pair. Typing `(` inserts `()` and leaves the caret between
them; typing the closer when it is already there steps over it instead of
doubling it; typing a quote next to a word character does not pair, because
`don't` is more common than `don''t`. Auto-indent copies the current line's
indent, and adds one level after a line that ends in `{`.

Which pairs close is a preference, `Auto-Insert Pairs`: the field holds the
pairs themselves, spaced, so `() [] {}` closes three and `()` closes one. The
five the manual names -- parenthesis, bracket, brace, double quote, single
quote -- are the built-in ones, and up to three pairs of your own may follow,
`<>`, `«»` or any other two characters: only single characters are allowed, as
in Notepad++'s two fields per custom pair. A pair that is left out stops
closing, and so does stepping over its closer. The backtick ships as a custom
pair, because this build has always closed it; delete it and backticks are
plain again.

`Insert` toggles overwrite mode: the next character typed replaces the one under
the caret instead of pushing it right. The mode is per document and it is
recorded by macro recording, because a macro that replayed an overwrite as an
insert would be a lie about what happened.

### Rectangular selections

`Alt` and a drag makes a rectangle rather than a linear selection. `Column Mode`
in the Edit menu turns every drag into a rectangle until it is turned off again,
which is for a user who is about to edit a table and does not want to hold Alt.
The rectangle is stored as an anchor line/column and a caret line/column, and
typing into one inserts at the same column on every line, padding with spaces
when a line is too short.

"Column Editor..." asks for text and inserts it at the caret's column on every
selected line, which is the padding-free version of the same operation. A `%d`
in that text stands for a number, so `%d. ` numbers the rows of a list, and a
text without one writes what was typed on every line.

"Column Editor: Insert Number..." counts instead of repeating: it asks for five
values on one line -- the first number, the step, the format, the least number
of digits and the repeat -- and writes one number per selected line at the
caret's column. The field is prefilled with `1 1 dec 0`, and the values are read
in that order with the ones after the first optional, so `1`, `1 1 hex`,
`1 1 hex 4` and the empty field (all defaults) all parse. The repeat is how many
lines share one number, which is the manual's box of the same name:
`1 1 dec 0 3` writes `1 1 1 2 2 2` down six lines. Hexadecimal digits are upper
case, padding is with zeros, and a negative number keeps its sign outside the
padding. The block is numbered from its first line, not from the first line of
the file.

### Deleting

Backspace and Delete remove the selection when there is one and one character
otherwise, at every caret. `Ctrl+L` deletes the current line, `Ctrl+Shift+L`
selects it. Deleting a selection that spans several carets is done as one edit,
so one undo restores it.

### Clipboard

Cut, copy and paste use the system clipboard. A copy with three carets puts the
three runs on the clipboard, one per line, in caret order. A paste puts the whole
clipboard text at *every* caret, which is what a multi-caret paste means: the
same text in several places. It does not distribute the clipboard's lines across
the carets, because that behaviour claims to know which line the user meant.

The clipboard history keeps the last ten entries. A copy identical to the newest
entry does not add a second one, because copying the same line twice is a mistake
rather than a history entry. The list is a popup, and choosing a row pastes it.

### Read-only

Read-only can be set for the current document or for every open document, and
cleared for all of them. A read-only document refuses edits at the editor level
rather than at the window level, so a plugin cannot write to it either: the
plugin bridge is told the document is read-only and returns a refusal to the
plugin.

## Line Operations

Thirty operations that all take a block of whole lines and return replacement
text. They apply to the lines the selection touches, or to the caret's line when
there is no selection, and each is one undo step.

| Group | Rows |
|---|---|
| Structure | Duplicate Current Line, Remove Duplicate Lines, Remove Consecutive Duplicate Lines, Split Lines, Join Lines, Move Up Current Line, Move Down Current Line |
| Emptiness | Remove Empty Lines, Remove Empty Lines (Containing Blank characters), Insert Blank Line Above Current, Insert Blank Line Below Current |
| Order | Reverse Line Order, Randomize Line Order |
| Sort, ascending | Lexicographic, Lexicographic ignoring case, Locale order, Integers, Decimals (comma), Decimals (dot), Length |
| Sort, descending | The same seven, reversed |

Splitting asks for a delimiter and splits every selected line at it; joining
concatenates the selected lines, dropping each line's terminator so a wrapped
paragraph becomes one line. "Remove Empty Lines (Containing Blank characters)"
removes lines that hold only spaces and tabs, which the plain row keeps.

The fourteen sorts are an enumeration rather than an options dialog because the
menu offers exactly these fourteen: there is no way for a user to ask for
"integers, descending, case-insensitively", so the type does not allow it.
Locale order uses the C library's collation, which is what makes `ä` sort next
to `a` in a German locale and at the end of the alphabet in a Swedish one.
Integer sort compares numeric values, so `10` follows `9` rather than `1`.
Decimal sort understands a comma or a dot as the separator, chosen by the row.
Length sorts by character count. Every sort is stable, so equal keys keep their
original order and a second sort by a different key behaves like a multi-key
sort.

A column block sorts in place. With a rectangle round one column of a table, any
of the fourteen rows reorders the fragments the rectangle covers and leaves the
rest of every row where it stood, which is the manual's column-mode sort and the
reason the command runs over the fragments as if they were a block of lines: the
row's own comparison and direction are the ones used, and there is no second
table of them to keep in step. Every other text command stays about whole lines,
because a join makes fewer of them and a rectangle is no answer to give it, and
a selection that is not a rectangle -- one selection over several lines, or a
row of carets -- sorts whole lines as it always did.

## Find and Replace

Search is a compiled matcher over a rope. Compiling once and reusing the object
is what makes the match counter cheap enough to update on every keystroke.

### The matcher

Four combinations of two independent flags -- case sensitivity and whole word --
plus a regular expression mode. The literal path searches bytes and maps them
back to character indices, so it is fast on a large document without converting
the whole file to a string first. Whole-word matching requires a non-word
character on both sides, computed from Unicode word properties rather than from
ASCII. The regex mode compiles with the `regex` crate, is case-insensitive when
the case toggle is off, and reports an invalid pattern in the find bar instead
of failing silently: "bad regex" in the status area is the whole error UI.

What a replacement means is `nn_core::replace`'s notion, not the regex crate's:
`$1` and `\1` both name a group, `${name}` names one that runs into a digit of
the text after it, `\U` and `\L` start a stretch in capitals or in lower case
until `\E`, `\u` and `\l` fold one character, and `\n`, `\t`, `\r` and `\\`
are the characters they name. Escapes are read in Extended and Regex mode and
not in Normal, where a backslash is the backslash the reader typed -- so `\n`
is a line ending in the one and two characters in the other. A group that took
no part in the match comes out empty rather than as itself, a group that does
not exist stays as written, and a `$` that names nothing is the dollar it was.
"Replace All" performs one edit, so a user who replaces two hundred occurrences
can undo it in one step.

Three more things are true of the matcher and were documented nowhere. The
newline chip (`\n`, beside `Aa` and `W`) turns on `dot_matches_new_line`, which
is the one thing `.` does not do by default: with the chip lit, `a.b` matches
`a` and `b` with a line ending between them, and without it the pattern is
confined to one line. `^` and `$` are the ends of a *line*, which is what a
line-oriented editor wants; the ends of the whole document are `\A` and `\z`.
And a literal pattern -- Normal or Extended mode, not regex -- may cross a line
break, because the search reads the document's text rather than a line at a
time: a pattern pasted with a newline in it finds the text that newline came
from.

A replacement expands `$1` through `$9` for the groups of a regex match, which
is how `(\w+) = (\d+)` replaced with `$2 = $1` turns `let x = 1;` into
`1 = x`. The named form, `${name}`, and the three escape families above are read
the same way; the whole list is in the paragraph before this one.

### The find bar

Docked along the bottom of the pane, above the status bar. The pattern comes
first, then a row of settings chips, then the action buttons, which flow left to
right and wrap onto another row when the window is too narrow to hold them in
one. A match counter at the right end of the pattern row reads `n/m`. `Escape`
closes the bar and returns the keyboard to the text.

The buttons are the dialog's own, in the dialog's order: Find Next, Count, Find
All in Current Document, Find All in All Opened Documents, Replace, Replace All,
Replace All in All Opened Documents, Mark All, Clear Marks and Close. The three
replacement buttons only exist once `Ctrl+H` has opened the replacement row,
which is the bar's way of greying out what the dialog disables. The two "Find
All" buttons fill the results panel rather than a list of their own. Long labels
wrap rather than truncate, and a greedy fill that would leave one button alone
under a row packed to the edge moves a button down instead, which is the
difference between a bar that looks laid out and one that looks wrapped.

The settings row is eleven chips. `Aa` is match case. `W` is whole word; in
regex mode the same chip turns into `\n` and means "a dot matches a newline"
instead, because a whole word is not a thing a regular expression has and the
row has no room for a twelfth chip. `N`, `E` and `.*` are the three search
modes, and exactly one of them is lit: Normal takes the pattern literally,
Extended reads `\n`, `\r`, `\t`, `\0`, `\\`, `\xHH` and `\uHHHH` as escapes and
leaves an escape it does not know as the two characters it is, and `.*` hands the
pattern to the regex crate. `∞` is wrap: with it on, a search that runs off the
end continues at the first match; with it off the search stops at the end and
leaves the caret where it is. `▭` confines the search to the selection, read live
from the editor on every refresh and falling back to the whole document once the
selection is empty -- a match has to lie entirely inside the range, because
replacing one that starts before it would write outside the text the user meant
to touch. `↑` and `↓` pick the direction, and exactly one is lit. The last two
come from the dialog's mark tab: `B` bookmarks every line a mark lands on, and
`P` is "Purge for each search", which wipes the marks of every style before the
new ones go down. Purge off is what lets two searches of different styles stay
visible at once; purge on is what stops the document filling with the last
search's colours.

Both fields keep a history, twenty entries deep and eight rows visible, opened by
the arrow at the right end of the field or by `Alt+Down` when that field has the
caret. The list grows upwards over the document, so a press inside it belongs to
the bar even though it lies outside the bar's rectangle.

The manual's third gesture on that list is here too: with the list open, the
arrows stand on an entry and `Delete` takes it out of the history for good, and
the status bar says which one went. The list is one file, `find_history.txt`,
that both front-ends read and write, so a pattern deleted in the window is gone
from the terminal as well.

`Enter` does what the bar is set up to do: Find Next in the direction that is
lit, Replace when the caret is in the replacement field, and Replace All with
`Ctrl` held. `Shift+Enter` takes the opposite direction.

`Ctrl+H` opens the same bar with a replacement row between the pattern and the
settings, plus the dialog's swap pull-down as three small buttons -- exchange the
two fields, copy the pattern into the replacement, copy the replacement into the
pattern -- because three buttons are one click each where a pull-down is two.
`Ctrl+F` puts the bar back to find mode without losing the pattern. It does take
the selection, though: a word highlighted under the caret is the word the reader
meant, and both chords fill the pattern field from it. A selection that spans
lines, holds more than a thousand characters, or is empty is not a pattern, and
the field keeps what it had -- so `Ctrl+F` on a paragraph is still the incremental
way back to the last search. The label column is as wide as the widest label as
drawn, not as wide as a constant: "Replace:" in a proportional face is wider
than "Find:", and a translated label can be half again as long, so a fixed
column ends up under the field's text.

`Ctrl+V` pastes into whichever of the two fields has the caret, so a pattern
copied from a file or a terminal does not have to be retyped. The line breaks
and tabs a copied line brings along are dropped: the field is one line and a
pattern carrying a newline would never match. The count of what was dropped is
said in the status bar, because the pattern that runs is then not the one that
was copied, and a search for the wrong text is worse than one that was refused.
The terminal pastes the same way: its bar owns the keyboard while it is up, so a
block that arrives goes into the focused field rather than into the document
behind it, and the message line carries the same count. The rule and the
sentence are one pair in `nn_shared::findpaste`, so the two front-ends cannot
word the same warning differently.

`Ctrl+A` selects the field and draws the selection, so the next keystroke
replaces the whole pattern instead of landing in the middle of it, and an arrow
key drops the selection again. Re-pointing a search at a new word is then one
chord and one word, not a row of Backspaces.

The four options that say *how* the pattern is read survive a restart: match
case, whole word, the reading itself and wrap. They are written to the settings
file when they change, which is once per press of a chip and never per keystroke,
and the bar comes back the way it was left. `. matches newline` is not among
them, because it is a detail of one pattern rather than a habit. The pattern and
the replacement text are not kept either: a search is about the document in
front of you, and the bar's own history holds the last twenty of each -- in the
same file the terminal writes, `find_history.txt`.

Case-insensitivity is the default, which is what a user typing a word into a
file expects. The counter turns red when there is no match, which is the only
feedback a modal-less bar can give.

Closing the bar drops its highlights when "Volatile Find" is on, which is the
default: a search you have finished with should not leave the document speckled.
Turning it off keeps the highlights, which is what you want when the point of the
search was to see every occurrence at once.

### The floating Find window

Preferences has one row, "Floating Search", that changes how `Ctrl+F` and
`Ctrl+H` look and nothing else. Off, which is the default, the search is the bar
docked along the bottom. On, it is a sheet over the document with three tabs --
Find, Replace and Mark -- and the caption bar of Notepad++'s dialog: the pattern
and the replacement as `Find what:` and `Replace with:`, a row of checkboxes, two
groups of radio buttons for direction and search mode, a transparency slider, and
the tab's buttons along the bottom.

The tabs are not three searches. Replace is the Find tab plus the replacement
row, and Mark is Find with the marking options in place of the wrap and
selection ones, so switching keeps the pattern, the matches and the history. It
also moves the caret to the field the tab is about: typing a replacement is why
anybody opened the Replace tab.

The checkboxes are the bar's chips under their own names: Match whole word only,
Match case, Wrap around, In selection, Bookmark line, Purge for each search and
". matches newline". The two whole-word-ish boxes share the bar's one chip, and
the sheet dims whichever of them the current mode cannot honour -- Match whole
word only in regex mode, ". matches newline" outside it -- so the row does not
reflow under the pointer when the mode changes.

The frame is dragged by its caption bar. The slider fades the panel and its text
down to a tenth of their opacity and no further, because a dialog you cannot find
is a dialog you have to close to get back. `Escape` closes it and returns the
keyboard to the text, and a click outside it lands in the document: the window is
not modal, and Find Next would be a poor button if it were the only thing you
could press. The old docked bar is still one preference row away, and switching
between the two keeps the search that was typed in either.

### Incremental search

`Ctrl+Alt+I` opens the find bar in incremental mode: as the pattern grows, the
first match from the anchor is selected and scrolled into view, and the caret
returns to where it started if the search is cancelled. The anchor is the caret
and scroll position at the moment the search began, so `Escape` is a true undo of
the navigation.

### Search results

Find-in-files writes one row per matching line into a docked panel: the file, the
line number, and the line's text with the match marked. Clicking a row opens the
file and puts the caret on the match. The panel has its own height, grows with
the results, and is capped so it cannot take the whole window. "Search Results
Window" toggles it, and "Next Search Result" / "Previous Search Result" walk it
from the keyboard.

### Searching a directory tree

The walk is depth-first and sorts each directory before descending, so the same
tree gives the same result order twice and the results panel does not jump around
between runs. Five bounds keep it from hanging the program or drowning the user:
a maximum depth, a maximum number of hits, a maximum file size, dot-directories
and a small list of always-skipped ones (`.git`, `node_modules`, `target`), and
one visit per file by canonical path, so overlapping project roots do not report
the same file twice. A directory that cannot be read is skipped rather than
aborting the walk, and a file that is not valid UTF-8 is skipped rather than
searched: it is not text this editor can show, so it is not text it should report
matches in.

The optional extension filter is a glob with `*` and `?` and nothing else,
hand-written because a glob crate would be a third-party parser in the path of
every file in the tree.

## Bookmarks

A bookmark belongs to a line, not to an offset. That is the whole design: an edit
above a bookmarked line moves the line's number and the bookmark moves with it,
and an edit that deletes the line deletes the bookmark with it. Storing offsets
would have been simpler and would have left bookmarks pointing into the middle of
words after the first insert.

| Row | Effect |
|---|---|
| Toggle Bookmark | Sets or clears the mark on every selected line |
| Next Bookmark / Previous Bookmark | Moves the caret to the next or previous marked line, wrapping at the ends |
| Clear All Bookmarks | Removes every mark in the document |
| Cut Bookmarked Lines | Removes the marked lines and puts them on the clipboard |
| Copy Bookmarked Lines | Copies the marked lines, leaving the document alone |
| Paste to (Replace) Bookmarked Lines | Replaces each marked line with the clipboard's lines |
| Remove Bookmarked Lines | Deletes the marked lines |
| Remove Non-Bookmarked Lines | Deletes everything else |
| Inverse Bookmarks | Marks the unmarked lines and unmarks the marked ones |

The marks are drawn in the gutter as a filled square, in their own margin
between the line numbers and the fold markers. They are not written to the file:
a bookmark is a view of the session, not a change to the document, so bookmarks
do not make a document dirty and do not survive a close.

## Folding

Fold levels are derived, not stored. A folder walks the document once and writes
a level per line, using Scintilla's bit layout, so the renderer can ask the same
questions it would ask of Scintilla: is this line a block header, is it blank,
how deep is it.

The brace folder reads the style array the highlighter already produced, so a
`{` inside a string or a comment does not open a block. That is the whole reason
folding runs after highlighting rather than during lexing: a fold computed from
raw text would open a block at a brace in a string literal, and the user would
see a file folded in the wrong places.

Folding is incremental in the same way highlighting is. An edit re-folds from
the edited line and stops as soon as a line comes out with the level and depth it
already had, because a line's level depends only on the depth it starts at and
its own text. Typing inside a function therefore costs a handful of lines, not
the whole file.

| Row | Effect |
|---|---|
| Fold Current Block (`Ctrl+Alt+F`) | Toggles the fold on the caret's own block |
| Fold All (`Ctrl+Alt+A`) | Folds every block in the document |
| Unfold All (`Ctrl+Alt+Shift+F`) | Unfolds everything, at every level |
| Fold Current Level | Folds every sibling at the depth the caret sits at |
| Unfold Current Level | The same, unfolding |
| Fold Level 1-8 | Folds everything deeper than the chosen level |
| Unfold Level 1-8 | Unfolds everything up to the chosen level |
| Hide Lines | Hides exactly the lines the selection covers |

A foldable line draws a box with a minus in the fold margin, and a folded one
gains a vertical stroke; the block's other lines are not drawn. The caret cannot
stay inside a folded block: a motion into one expands it, which is what stops a
keystroke from editing text nobody can see.

"Hide Lines" hides exactly the selected lines, as Notepad++ does, and unlike a
fold it needs nothing foldable to do it: a block of `#include`s or a table's rows
has no fold header and still goes away. The runs are kept beside the fold state
rather than inside it, because they answer a different question -- a fold is
where the code's structure closes, a hidden run is where the reader stopped
looking. A run that touches one already hidden merges with it, so a second press
on the same lines reports there was nothing left to hide, and the caret moves to
the first line hidden rather than staying inside a run nobody can see. Nothing is
deleted: the file is unchanged, and "Unfold All" brings every run back along with
every folded block.

## Macros

A macro is a recorded sequence of *editor calls*, not of keystrokes. A recorded
`Insert("a")` means "insert an a at every caret"; a recorded key would mean
"press the key labelled A", which replays wrongly on a different keyboard
layout.

The recorded steps are: insert text, overwrite one character, backspace, delete
forward, delete the selection, move the caret (with or without extending),
select the next or previous match of a pattern, select all, undo and redo. Those
are the operations a keystroke produces, and they are enough to record ordinary
editing without recording the mouse, the menus, or anything that depends on
where a window is.

A find step keeps the pattern and its options -- case, whole word, how the
pattern is read, `.` across lines, and whether the walk wraps -- and not the
match it landed on. A macro plays against a document its own earlier steps have
edited, so an offset recorded at the time would point at whatever came to stand
there; the search is therefore run again at replay, from the selection, and lands
on the next hit the way Find Next does. A pattern that no longer compiles, and
one that matches nothing, leave the selection alone and the rest of the macro
plays on: a step that finds nothing is a step that does nothing, not a reason to
stop halfway. What a find step does not carry is the scope a search can be
confined to, because the selection it was confined to need not exist by the time
the macro plays.

Replay goes through the same editor methods the keyboard does, so a macro cannot
do anything a person could not, and it inherits every guarantee those methods
make: undo grouping, caret clamping, selection normalisation, read-only refusal.

| Row | Effect |
|---|---|
| Start Recording (`Ctrl+Shift+R`) | Begins a new recording, discarding the old one |
| Stop Recording | Ends it, keeping the steps |
| Playback (`Ctrl+Shift+P`) | Replays the steps once |
| Save Current Recorded Macro... | Keeps the macro and adds a row for it to the Macro menu |
| Run a Macro Multiple Times... | Asks which macro, then a count or `all` for as many as it takes |

Recording replaces the previous macro rather than appending. A recorder that
silently appended would be impossible to reason about: the third recording of a
session would contain edits from the first. The status bar shows the step count
while recording, so it is visible that something is being captured.

Saving a macro keeps its recorded steps, and the steps go to the settings file
one token each, so a saved macro is still a macro when the editor is started
again. It was a Run-menu command line before this pass, which lost the steps: the
command it wrote named the macro and the number of steps it had, and running the
row asked the shell for a program called `Macro 1 (3 steps)`. The rows it adds
sit below a separator, so the five commands above them never move, and saving the
same recording twice replaces the row instead of adding a second one. The label
says how long the macro is -- `Macro 1 (3 steps)` -- because a row is the only
place a reader can see what a saved macro contains. A saved macro is deleted
from its own row in the Macro menu, and it can be given a chord like any other
command.

## Languages and Syntax Highlighting

One table describes 147 languages, rather than 147 lexers. An entry says how a
line comment starts, whether there is a block comment pair, which characters
quote strings, which words are keywords, and whether keywords match without
regard to case. That is enough for every language in the list but two, and it
means adding a language is a table entry rather than a new module.

`ErrorList` is the one the table cannot describe, and its row is there because
Notepad++ has the language: what it opens is not code but a run of messages. A
compiler's diagnostic, a Python traceback's `File "...", line 7` frame,
Microsoft's `error C2065` or `error LNK2019`, a ctags row and the `!`, `+` and
`-` sides of a diff are told apart by a pattern over the whole line rather than
by walking its tokens, so the language has a scanner of its own,
`nn_core::errorlist`, and none of the table's fields applies to it. `.err` and
`.log` open as it, and a log that holds no diagnostics is prose to the scanner,
which draws it in the default colour: such a file still reads as it did before
the language existed. The seven classes that own a colour take it from the
theme, one hue per tool, so telling a GCC diagnostic from a Python traceback
needs nothing configured; a `stylers.xml` row that names one of the seven
overrides it for that language, and the Style Configurator shows the seven under
the nine.

`Markdown` is the other, and for the opposite reason: a page of it is prose. Its
entry declares no keyword, no line comment and no quote, so the table's walk
recognised nothing and painted what it paints in code instead -- every `|`, `(`,
`,` and `:` as an operator, every number as a number, every word before a
bracket as a call. On a page with tables in it that is one colour per few
characters, which reads as a scramble rather than as highlighting; the words
themselves were never the problem. `nn_core::markdown` reads a line as Markdown
reads it: a heading line, a fenced block and an inline code span, emphasis, a
link, an `<!-- -->` comment and a list marker, in the nine slots the theme
already colours, and nothing else, so the prose between the markers is the
page's own ink. A fence and a comment carry across lines in the two state bytes
a backtick run and a block comment already use, which is why no document
coloured by an older build has to be re-read. A table's pipes and a line of `=`
under a title are deliberately left plain: both are far more often text than
structure, and a colour in the wrong place is worse than none.

A language that declares no keyword, no line comment and no quote has nothing
for the table's walk to recognise at all, and painting its punctuation as
operators is how a page becomes confetti. `Diff`, `Intel HEX`, `S-Record` and
`Tektronix extended HEX` are read as prose for that reason: a block marker if
the entry has one, and nothing else. The four are named in
`nn_core::lexer`'s tests and the table is held against that list, so a new
language added with nothing to recognise is a red test rather than a release
of one colour per few characters.

The lexer is stateful because constructs span lines: a block comment opened on
line 3 is still a comment on line 40, and a raw string can carry its own quoting
across a hundred lines. The lexer emits one style byte per character, using the
same nine built-in style classes the theme colours: default, keyword, type,
string, comment, number, function, operator and preprocessor.

Highlighting is incremental. Editing a line re-lexes from that line and stops as
soon as the lexer's state at the end of a line matches the state stored for it;
everything below is still correct. A large file therefore costs a handful of
lines per keystroke rather than a full re-scan.

Opening is a page at a time rather than a file at a time. A tab colours the
lines it is about to show, plus a margin below them, and a scroll writes the
page it reaches: the whole-document pass that a document under the large-file
threshold used to pay for on open is 900 ms on a 20 MB file and 3.5 s on a 75 MB
one, and a screenful of it is 2 ms. Folding follows the same rule, and the
commands that genuinely ask about the whole file -- Fold All, a language change,
a reload -- still do the whole pass.

### The languages

Every built-in language, as the Language menu groups them. Three are outside the
letter groups, exactly where Notepad++ puts them: KIXtart after J, and XML and
YAML after V.

| Group | Languages |
|---|---|
| A | ActionScript, Ada, APL, AsciiDoc, ASN.1, ASP, Assembly, Astro, AutoIt, AviSynth, AWK |
| B | BaanC, Batch, BibTeX, Blade, Blitzbasic |
| C | C, C#, C++, Caml, Clojure, CMake, COBOL, Crystal, CSound, CoffeeScript, CSS, CUDA |
| D | D, Dart, Diff, Dockerfile |
| E | Elixir, Elm, Erlang, ErrorList, Escape Sequence (ANSI), ESCRIPT |
| F | F#, Fish, Forth, Fortran (free form), Fortran (fixed form), Freebasic |
| G | GDScript, Gleam, GLSL, Go, GraphQL, Groovy, Gui4Cli |
| H | Haskell, HCL, HLSL, Hollywood, HTML |
| I | INI file, Inno Setup, Intel HEX |
| J | Java, JavaScript, Jinja, JSON, JSON5, JSP, Julia |
| KIXtart | *(not grouped)* |
| K | Kotlin |
| L | LaTeX, Less, LISP, Lua |
| M | Makefile, Markdown, Matlab, Meson, Microsoft Transact-SQL, MMIXAL, MS-DOS Style, Mustache, MySQL |
| N | Nim, Ninja, Nix, Nncrontab, NSIS, Nushell |
| O | Objective-C, Org, OScript |
| P | Pascal, Perl, PHP, PostgreSQL, PostScript, PowerShell, Prolog, Properties, Protocol Buffers, Puppet, Purebasic, PureScript, Python |
| R | R, Racket, Raku, REBOL, Registry, Resource file, reStructuredText, Ruby, Rust |
| S | SAS, Sass, SCSS, Sed, Shell, Scheme, Smalltalk, Solidity, Spice, SQL, Structured Text, Svelte, Swift, S-Record, SystemVerilog |
| T | TCL, Tektronix extended HEX, TeX, Thrift, TOML, txt2tags, TypeScript, Typst |
| V | Vala, Vim script, Visual Basic, Visual Prolog, VHDL, Verilog, Vue |
| XML | *(not grouped)* |
| YAML | *(not grouped)* |
| W | WGSL, Wolfram |
| Z | Zig |

### Comment syntax

"Comment/Uncomment" uses the active language's own markers: `//` and `/* */` in
C, `--` and `{- -}` in Haskell, `#` in a shell script, `<!-- -->` in HTML, `;`
in an INI file. Toggling adds the marker to every selected line whose language
has a line comment and removes it from a line that already carries one, so the
same keystroke goes both ways. Block comment and uncomment use the language's
pair, and a language with no block pair greys the rows out rather than pretending.

### Extensions and words of your own

The tables are compiled in, so a suffix or a word that is only yours has nowhere
to go. `langs-user.txt`, beside `settings.txt` in the configuration directory, is
that place. It is one section per language, named as the Language menu names it:

```text
[Python]
ext = mylang my2
word = async await
```

Both lines add to the table rather than replace it: Python still opens `.py`, and
the words above are keywords beside `def` and `return`. A suffix may be written
with or without its dot and is matched without regard to case, and a line
starting with `#` is a comment. A section naming a language this build does not
have is dropped and its line is printed on stderr, rather than stopping the
launch, because the file may have come from a machine with more languages on it.

The user's extensions are asked before the compiled table. A file the user
claimed therefore opens as the language they named -- including a file whose
whole name is the suffix, `mylang` as well as `a.mylang` -- and including a name
the table already claims, once the user has named a language for it. A section
that only adds words claims no suffix, so nothing the table already answers
moves without being asked for.

`Settings > Preferences > Language Extensions and Words` is the same file with a
field. It names the language of the document in front, shows what that language
has been given as `ext mylang word async`, and adds whatever is typed in that
same spelling: a bare word is a suffix, and `word` switches the ones after it to
keywords. The terminal's preference list has the same row, and both front-ends
write the one file.

### User-defined languages

Notepad++'s `userDefineLang.xml` describes a lexer as data: keyword groups,
delimiter pairs, prefix and suffix modes, colours per style. Neko++ reads that
file. A user-defined language can declare eight keyword groups and eight
delimiter pairs, and Notepad++ colours each separately, so the palette is the
theme plus one colour per style index, built once per document rather than once
per frame.

Operators are one list here. A current file splits them into `Operators1` and
`Operators2`, and the oldest files carry a single `Operators`; all three names
are read, and the two lists are merged because this lexer paints every operator
as the same punctuation style. A written-back language declares `Operators1`,
the name its own `udlVersion="2.1"` implies.

A number is what the file says it is, through the seven lists Notepad++ gives it:
a prefix the number may start with, the extra characters a hex prefix may carry,
a suffix it may end with, and the marker that joins the two halves of a range.
`Numbers, prefix1`, `prefix2`, `extras1`, `extras2`, `suffix1`, `suffix2` and
`range` are read as the reference reads them, so `B1011` is a number where `B`
is defined as a prefix that carries digits, `0xABC` where `0x` carries the hex
letters, `100-200` where `-` is a range marker, and `100€` where `€` is a suffix.
The decimal separator is the file's own `decimalSeparator`, so a definition can
ask for a comma, a dot, or either. A number is read the way the reference reads
one -- one fraction separator, an exponent only where it carries digits, and an
end at the first character the definition calls punctuation -- which is why a
number stops at the language's own operator list rather than at anything that
merely looks like it could continue. The reader is a transcription rather than a
tidying up, because the states it carries decide which list may match next and a
simpler-looking loop answers differently on the chapter's own examples.

A delimiter pair is three slots, not two: opening marker, escape marker and
closing marker. A slot may hold more than one of each -- the first pair of the
Markdown language Notepad++ ships is `00![ 00[ 01\ 02] 02]`, two openers, a
backslash and two closers -- and a marker may be written as a `(( ))` group
whose words are alternatives, in which the word `EOL` stands for the three ways
a line can end. The Markdown language closes its backtick pair that way, so the
span ends at the end of the line as well as at a closing backtick, which is what
keeps a stray backtick or `*` from colouring the rest of the document. Both are
read: a span closes at any of its close markers, and its escape marker skips the
character it escapes, so `\*` inside emphasis stays inside it. A pair that lists
no escape marker has none, and its backslash is an ordinary character. The
colour is the pair's own slot, so a language that defines only its third pair is
drawn in the third delimiter colour rather than the first.

A line comment is three markers rather than one: what opens it, what carries it
onto the next line and what closes it before the line does. `00# 01\ 02 03/*
04*/` is a comment that a trailing backslash continues, with no early close,
followed by a block comment. A close marker that is a line ending, which is what
`02((EOL))` in the Markdown language is, says the comment ends where the line
does -- the ordinary case. Where a marker counts is the language's own
`forcePureLC`: anywhere, only in the first column, or only after whitespace. The
Markdown language asks for the last of the three, because there a `#` starts a
heading and the hash inside a word is just a hash.

A keyword can be a phrase of several words, which the file writes in quotes:
`"else if"` is one keyword and not two. Any run of spaces or tabs may separate
the parts, so `else  if` and `else\tif` are the same keyword, and every part has
to be there -- with `else` and `if` not listed on their own, neither word is
coloured by itself, which is what the feature is for. Single quotes do the same
and additionally say the parts may not be split by a line break, a distinction
this lexer keeps in the definition and cannot act on: it is handed one line at a
time, so a phrase broken across two lines is not recognised in either spelling.
The gap is named rather than approximated, and a definition read and written back
keeps the quoting it came with.

A keyword group can also match the start of a word instead of the whole of one,
which the file asks for with `<Prefix Keywords1="yes" />`. A language whose `if`
is a stem wants it: `iffy` is then `if` in the keyword colour with `fy` after
it, where a language without the flag leaves `iffy` plain. The longest keyword wins,
so `iff` beats `if` at the same place, and the flag respects the language's own
case rule. For a phrase, the same flag means the word that follows is part of the
keyword too, which is how the reference words it. A file written before version
2.0 spells the attributes `words1` to `words4`; both spellings are read, and a
written-back language uses the eight modern ones.

The one judgement call is the page. A language file is written against *some*
theme, usually Notepad++'s light default, and applying its colours unchanged on
a dark theme produces text that cannot be read. The same holds a style set's
rows, `Normal Text` included: a `stylers.xml` written for a light page carries
near-black plain text, and on a dark page that row is the paper's own
brightness.

Notepad++ never meets the problem, because its style file carries the page as
well as the ink and choosing one swaps both. Neko++ keeps the page with the
theme -- a file dropped into the configuration directory should not repaint the
whole window -- and fits the file's colours to it instead. A row keeps the
contrast it was drawn with, measured against the page it is really on: a
comment that was dim on white paper stays dim, an accent stays an accent, and a
grey plain-text row is answered in the theme's own ink at the strength the file
gave it. Nothing is refused, the file itself is never rewritten, and a set
written for the page it is drawn on comes through byte for byte. Two limits
bound the fit: a colour never comes nearer the page than the minimum contrast,
and never louder than the strongest ink the page has. A file that names no page
at all -- a hand-written table with colours and no `bgColor` -- keeps the
cruder rule, the theme's colour standing for a row within that minimum of the
page, because without a page there is nothing to preserve.

Taking a file's page too, the way Notepad++ does, stays available as an act of
its own: "Import style theme(s)" reads the `GlobalStyles` of a `stylers.xml`
and adopts the whole scheme, chrome included. Installing a set of *tables* on
the other hand leaves the window's page and chrome alone, which is the same
thing Notepad++'s Style Configurator does when it edits an existing file.

A language can also live in its own document, in a `userDefineLangs` folder
beside `userDefineLang.xml`: this is the shape to use when a definition is to be
shared, because it is a file to hand over rather than a line in somebody else's
list. The folder is read after the file, in file-name order, and only `.xml`
documents in it are languages. A language defined in both places is the folder's
copy, since it was read last. "Open User Defined Language folder..." opens the
directory the two live in, and an import from a Notepad++ installation reads
both, because a Notepad++ that keeps one file per language keeps them there.

Two rows of that submenu do the same exchange without leaving the editor.
"Import a Language File..." reads a `userDefineLang.xml` from anywhere -- one
language in it or twenty -- and writes each one into the folder as a document
of its own, named after the language; the file it read stays where it was,
because importing reads. "Export the Language in Front..." writes the language
the document in front is using to a path you name, as the same one-`UserLang`
document, which is the file to send to another installation. Both merge rather
than replace: a language of the same name is updated and every other one stays.

"Define your language..." opens a form rather than a file, in both front-ends. It
lists the languages the installation has and the lines of XML that could not be
read, the latter unpickable; it holds `Name:` and `Ext.:` fields; and its four
operations are Notepad++'s: Create makes a language from the two fields, Save as
copies the one in front under the typed name -- keywords, colours and folding
words included -- Rename applies both fields, and Remove takes the one in front
away. The window draws the four as buttons and also answers `Ctrl+N`, `Ctrl+S`,
`Ctrl+R` and `Ctrl+X`; the terminal has the chords alone, because a cell grid has
no pointer to press a box with. `Tab` moves between the fields in both, `Enter`
applies and `Esc` writes and closes. A name is required and two languages may not
share one in any case; an extensions line is lowercased, split on spaces and
commas, and deduplicated. Nothing is written for a box that was opened and closed,
because a definition's body -- its keyword groups, its comment markers, its
number formats -- is still the file's, and a form that rewrote a file it only
looked at would drop the parts it cannot edit. When something did change, each
language goes back where it came from: one that lives in `userDefineLangs` is
written into its own document rather than into the file that folder shadows, the
rest into `userDefineLang.xml`, and the document of a language that was removed
goes with it.

A user-defined language claims file extensions, so opening `foo.ini` selects the
user's INI language rather than the built-in one when both claim it. The
installed languages appear under Language > User-Defined, and the submenu exists
even when it is empty.

An entry the file holds and no language can be made of -- a `<UserLang>` with no
`name`, or a file that is there and cannot be read -- keeps a row of its own in
that submenu, greyed and worded with what is wrong, instead of vanishing. The
same sentence is said once in the status bar (the window's) or on the message
line (the terminal's) when the file is loaded, because a language that did not
load is not something to find out about weeks later. A greyed row is a sentence
rather than a command: neither front-end will run it, and Down steps over it, so
what the reader wrote stays where they look for it without becoming a command
that does nothing.

The terminal reads the same file at launch and after the file is saved, so a
language defined in either front-end is one the other draws. Eight keyword groups
and eight delimiter pairs are sixteen colours in the window; a cell carries one
tone, so the first four keyword groups borrow four tones of their own -- keyword,
type, function, preprocessor -- the last four fold back on the first, and the
delimiter pairs are drawn as strings, which is what a pair is. A definition that
colours two of the last four groups differently is one the window can draw and the
terminal cannot tell apart, and the words still stand out from the text around
them. `-udl` names a language at launch, the Language menu lists what is
installed, and "Define your language..." opens the same list the window draws,
with the four operations on chords where the window has buttons.

### The function list

A docked column on the right edge listing the symbols `nn-core`'s scanner found
in the active document, indented by nesting depth. Clicking a row puts the caret
on the definition line.

The scan is not a parser. It reads one line at a time and matches the shapes that
declare a named thing in the languages people open in Notepad++: Rust `fn`, C and
C++ function definitions, Python `def` and `class`, JavaScript `function` and
arrow assignments, shell functions, SQL `CREATE`, and the tag-like shapes of
Markup. It is deliberately cheap: a parser would need a grammar per language, and
the list is a navigation aid rather than a compiler.

### Word completion and parameter hints

`Ctrl+Space` completes from the words already in the document. There is no
dictionary, no language server and no model: the candidate list is the distinct
words of three characters or more that start with the prefix before the caret,
sorted, capped at 200, with ten rows visible. The index is built on demand rather
than maintained, because a completion request is a keystroke rather than a frame
and there is no cache to invalidate. Document completion offers the same list
pooled across every open file, stopping at four megabytes of pooled text: it is a
convenience, and copying a hundred megabytes per keystroke would make it a
liability. Completion is disabled for documents the editor considers large, and
the status bar says so rather than showing an empty popup.

The list can also open on its own, the way the manual's Auto-Completion page
describes: four boxes and a number, the `Auto-Complete` rows of the Preferences list
front-ends. The number is how many characters have to be typed first -- three by
default -- and the boxes are whether it happens at all, whether it happens with
the caret in the middle of a word rather than at its end, whether a word starting
with a digit is left alone, and whether a list holding one candidate is written
without being shown. Off is the default for the first box, which is not what
Notepad++ does and is deliberate: a list on the third letter of every word is the
first thing people turn off in the other editor, and this build has only ever
opened it on a chord. The rule is `nn_shared::completion::AutoOptions::opens`, so
both front-ends open their lists on the same letter. A large file says no, as it
does for the chord, and says it without a message per keystroke.

Word completion knows a second source: the words this machine has been taught.
`words.txt` sits in the configuration directory beside `history.txt` and holds one
line per word -- the word, how often it was seen and when it was last seen --
written each time a document is saved. A word has to be three characters or more,
because `if` and `to` are noise in a list of suggestions, and a word counts once
however it is capitalised: `The` and `the` are one entry, spelled the way it was
first written. The file stops at 50,000 words, past which the entry that matters
least -- the smallest count, then the oldest -- is dropped to make room, and the
order offered is count first and last-seen second, so the word typed every day
comes up before the one typed once last month. The document's own words are
always offered ahead of the learned ones, because those are the ones in front of
the reader. `Auto-Complete: Learned Words` turns the store off in both front-ends
and `Forget Learned Words`, under Settings, empties it; the file is plain text and
can be read or pruned in the editor itself. A line this build cannot understand
costs one suggestion and never a refusal, because a cache that can break is worse
than no cache.

Function completion (`Ctrl+Shift+Space`) lists the function declarations the
symbol scan found, filtered by the same prefix. A language with an API file
completes further: `autoCompletion` beside the settings holds the files
Notepad++ ships -- one XML document per language, read by file name -- and the
names in the one that answers for the document in front come after the
document's own declarations, because a declaration on screen is the one the
reader is looking at. `Function Completion from File`, in the Auto-Completion
submenu, asks that file alone. The files are not in this tree: they are
Notepad++'s data, and reading the reader's own copy is what keeps that licence
question off this program. `Auto-Complete: From API File` turns the merge off,
and a folder that is not there is a language with nothing extra to offer. In the
terminal the same row offers the document's declarations, because a cell grid
reads no XML folder.

Parameter hints (`Ctrl+Shift+Alt+Space`) show a one-line signature of the call
the caret sits inside, with the argument being typed in the accent colour; the
previous and next hints walk the arguments without moving the caret. It is a
label rather than a list, because giving it a selection would invite the arrow
keys to move a highlight that means nothing.

A name the document declares more than once shows the first declaration and a
count after it -- `insert(a: u8)  (1/2)` -- and the rest are one chord away:
`Alt+Up` and `Alt+Down` walk the declarations, wrapping at the ends, and
`Alt+1` through `Alt+9` name one outright. `Alt` rather than a bare arrow because
an arrow is the caret's, and a hint must not take a key away from the text: with
`Alt` held it was not doing anything the editor wanted anyway. A number past the
last declaration changes nothing rather than wrapping, since a reader who types
`Alt+4` has named a signature and should not silently get the first. Choosing an
overload keeps the highlight on the argument the caret is in, when the new
signature has one there; when it does not, nothing is lit rather than the wrong
argument, which is the same rule a call with more arguments than the declaration
already followed.

Path completion (`Ctrl+Alt+Space`) completes a filesystem path from the text
before the caret: directories first with a trailing separator, then files, each
group sorted, hidden entries skipped unless the prefix starts with a dot.

## Encodings and Line Endings

A document's encoding decides how its bytes become characters; its line ending
decides what a line break is on disk. The two are independent, and both are shown
in the status bar because guessing wrong about either is the most common way a
text file looks corrupted.

### Encodings

Two families. The Unicode ones -- UTF-8 with and without a byte-order mark, and
UTF-16 in both byte orders -- are variable-width and carry their own BOM where
they have one. The single-byte ones are ASCII in the low half and a 128-entry
table in the high half, so decoding is a table lookup per byte and encoding is
the reverse.

| Encoding | Notes |
|---|---|
| ANSI | Windows-1252, which is what Notepad++ means by ANSI |
| UTF-8 | No byte-order mark |
| UTF-8-BOM | With a byte-order mark, for tools that demand one |
| UTF-16 BE BOM / LE BOM | Both byte orders; a save writes the mark, and a file written without one is still read as what it is |
| Character sets | 41 single-byte code pages in 13 script groups |

The 13 character-set groups are Arabic, Baltic, Celtic, Cyrillic, Central
European, Eastern European, Greek, Hebrew, North European, Thai, Turkish,
Western European and Vietnamese; they hold ISO 8859-1 through 8859-15, the OEM
code pages from CP437 to CP869, Windows-1250 through Windows-1258, KOI8-R,
KOI8-U, Macintosh Cyrillic and TIS-620.

Reinterpreting and converting are separate commands on purpose. "ANSI",
"UTF-8" and the character sets *reinterpret*: the file is untouched and the same
bytes are read again under a different assumption, which is how a file whose
encoding was guessed wrong is recovered. "Convert to ..." re-encodes the text in
memory, so the next save writes different bytes. A character that the target
encoding cannot represent is written as a substitution rather than silently
dropped, and the status bar reports how many were replaced.

Autodetection runs once, when a file opens, and it is an order rather than a
list: each rule is ranked by how much its evidence is worth.

1. **A byte-order mark.** `EF BB BF`, `FF FE`, `FE FF`: the writer put it there
   to be found.
2. **The shape of UTF-16 with no mark.** A zero byte in every other position,
   text between, is the bytes proving what they are -- four of them at least,
   because a file that merely holds a NUL or two is ordinary and is not this. It
   is asked *before* UTF-8 because such a file is valid UTF-8 -- a NUL is a
   character -- which is how it used to open as text with a hole between every
   letter. The two byte orders put the zeros on opposite sides, so the side they
   land on names the order. A file whose characters have no zero byte at all,
   mostly CJK, reads plausibly either way and is left to the menu.
3. **Valid UTF-8**, which is a proof that the bytes are UTF-8.
4. **A declaration the file makes about itself** -- an XML `encoding=`, an HTML
   `meta charset`, a vim or Emacs modeline, Python's `# coding:` -- and then the
   language's own default. Statements rather than proofs: a file can be wrong
   about what it is.
5. **The four multi-byte layouts**: Shift-JIS from its kana, EUC-KR from
   syllables that cannot be anything else, GB2312 against Big5 on the one byte
   pattern that differs. Guesses about a file that says nothing.
6. **Windows-1252 against ISO 8859-1** on the eleven bytes that differ, and then
   ISO 8859-1, which can represent any byte sequence without loss.

The second rule reads four kilobytes, once, over the bytes already in memory,
and decodes nothing: it counts where the zeros and the characters fall. Saving
writes the byte-order mark of the encoding in force, so a UTF-16 file that
arrived without one is written back with one -- the mark is what makes the next
open certain, rather than a shape to be recognised again.

### Line endings

Documents are normalised to `\n` internally so the rope never has to deal with
multi-byte terminators. The original mode is remembered and restored on save, and
"EOL Conversion" changes it: Windows (CR LF), Unix (LF) and Macintosh (CR).

The status bar shows the mode, and it becomes an indicator rather than a
preference the first time a file is saved: a document opened as CRLF stays CRLF
until the user says otherwise, because silently rewriting every line of somebody
else's file is not a helpful default.

A file with mixed endings takes the majority mode, which is what a file that was
mostly written on one platform and then edited on another looks like. "EOL to
Space" in Blank Operations replaces a line's terminator with a space, which is the
operation wanted when joining wrapped text by hand.

## Themes and the Style Configurator

A theme carries about sixty colours because every widget needs one. Nobody picks
sixty colours; a theme is designed as ten and derived. The catalogue holds 47
palettes, and with System, Light and Dark there are 50 choices in the Theme menu
and the preferences dialog.

| Choice | What it is |
|---|---|
| System | Follows the desktop's colour-scheme preference; dark when the desktop has no opinion |
| Light | The built-in light palette, hand-tuned to Notepad++'s colours |
| Dark | The built-in dark palette, from the Visual Studio Code family |
| 47 named palettes | Ayu (3), Catppuccin (4), Everforest (2), GitHub (3), Gruvbox (2), Kanagawa (3), Material (2), Monokai (2), Night (2), One (2), Rosé Pine (3), Solarized (2), Tokyo Night (3), and 15 more |

The full list: Ayu Dark, Ayu Light, Ayu Mirage, Catppuccin Frappé, Catppuccin
Latte, Catppuccin Macchiato, Catppuccin Mocha, Darcula, Dracula, Everforest,
Everforest Light, GitHub Dark, GitHub Dark Dimmed, GitHub Light, Gruvbox Dark,
Gruvbox Light, Horizon, Iceberg, Kanagawa, Kanagawa Dragon, Kanagawa Lotus,
Material Ocean, Material Palenight, Molokai, Monokai, Monokai Pro, Moonlight,
Night Owl, Nightfox, Nord, Oceanic Next, One Dark, One Light, Panda Syntax,
Quiet Light, Rosé Pine, Rosé Pine Dawn, Rosé Pine Moon, Shades of Purple,
Solarized Dark, Solarized Light, Synthwave '84, Tokyo Night, Tokyo Night Day,
Tokyo Night Storm, Vitesse Dark and Zenburn.

Colours are authored as sRGB bytes, because that is how designers and colour
pickers think. The GPU wants linear values, so the conversion happens once, in
`theme.rs`, rather than in every widget.

"Toggle Theme" (`Ctrl+Alt+T`) switches between the light and the dark palette,
which is the one theme operation that deserves a chord: reading a file in
daylight and at night is the same file.

### The Style Configurator

Two kinds of pane behind one list, and `Tab` walks them.

The first is the theme: sixteen slots, the nine syntax classes (default, keyword,
type, string, comment, number, function, operator, preprocessor) and seven pieces
of furniture (background, gutter, foreground, selection, caret, current line, line
number). Choosing one opens a red-green-blue picker, and the change is applied
live so the dialog can be judged against the text behind it.

The rest are one pane per table the set in force names -- `Normal Text` first
for the set's named default, then a pane for each language (`Python`, `C++`) --
each holding that language's nine categories with a colour and the three
attribute letters beside it: `B`, `I` and `U`, and pressing one toggles the lit
letter. A pane for `ErrorList` holds sixteen: those nine, then the seven classes
its scanner paints, named the way Notepad++'s style file names them (`PYTHON
Error`, `GCC Error`, `MS Error`, `CTAG Error`, `DIFF Changed`, `DIFF Addition`,
`DIFF Deletion`). What the pane writes is a `<WordsStyle>` row of a
`stylers.xml`, which is where the colour and the `fontStyle` bits come from; a
category the set does not name is drawn in the theme's slot, which is what makes
an empty file look like the built-in palette.

A theme slot is written to the settings file on the spot, and a table is held
until the box closes and written then, and only when something changed: the save
renders the whole model, and a Notepad++ file carries rows this build has no slot
for. So closing a box nobody typed in writes nothing, and closing one that was
edited rewrites the file with the rows this build does not know about still in it.

The window draws all three attributes. `B` and `I` are asked of the shaper in the
document's own family, so an italic keyword is the italic member of the same
monospace face rather than another font; `U` cannot be shaped at all -- the text
renderer draws glyphs and nothing under them -- so it is a bar, placed from the
first character's glyph boundary to the one past the last, which is the same pair
of positions the caret is drawn at. A set that names no attributes therefore
draws exactly the plain face this build always drew, and a fresh install looks the
same before and after a `stylers.xml` arrives.

The terminal's box offers the same list, the same nine rows and the same three
letters, and writes the same file. It draws the colours and not the attributes: a
cell is one ink and one paper, its tones are built once per theme, and a bold run
in a cell grid would want a second table of escapes for every combination. That is
said here rather than left to be discovered -- a reader who ticks `I` in the
terminal sees the colour it comes with, and the same file draws the italics in the
window.

A category carries a face as well as a colour. A `stylers.xml` writes it as
`fontName` and `fontSize` on the `<WordsStyle>` row, and the model reads both: the
family as the file spells it, and the size in *points*, which is the number
Notepad++'s own dialog shows and not the pixels this editor draws in. A point is
1/72 inch and a pixel is 1/96 of one, so twelve points is sixteen pixels; reading
the number as pixels would draw every style a quarter of its size small. A whole
size is written back as the integer it is, a fraction as itself, and a row that
names neither attribute gains neither.

In the box, `F` opens the list of families the machine actually has: the
document's own face first, which is how a row puts a face down, then every
installed family in order. It is a list, not a walk -- the arrows move its
highlight, typing narrows it to the names that match, `Return` writes the face
into the row it was opened on, and `Escape` puts the rows back untouched. The line
under the title says what the row in front names, and the list's own title says
how many names are left of how many, so a filter can be seen working. `S` steps
the size a point at a time, from the ten points Notepad++ gives a style it has no
size for, down through one point to no size at all. Both are chosen from what
exists rather than typed, which is the same rule the colours follow: a name
nothing has installed would be written into the file and drawn as the document's
face anyway. A file that names one is still read rather than refused, and the row
keeps the name.

The terminal's box has neither key, for the reason it has no attributes: a cell is
one ink and one paper at one size, its tones are built once per theme, and a second
family or size per category is a table of escapes the cell grid cannot hold. The
file it writes is the same file, so a face set in the window survives a save from
either front-end.

The window draws the family, and a size smaller than the document's is drawn too.
cosmic-text takes a family per run, so a comment set in `DejaVu Sans Mono` is drawn
in that face beside a keyword in the document's own, on the same line and in the
same buffer, and a family nothing here has installed is drawn in the document's
face -- the same fallback the box makes when it shows the row. The shaper also
takes a *size* per run, which is what makes a nine-point comment nine points of
glyphs on the document's own baseline, in a row as tall as every other row. A row
is never drawn taller than the document's line: the row height is what the scroll
positions, the selection rectangles, the gutter, the minimap and the wrap width are
counted in, so a run that asked for more than the row holds is drawn at the
document's size instead, and the line under the dialog's title says which number is
being honoured. Rows that grow to their tallest run are a later pass, written down
in `planning/fonts-plan.md` with what they would cost.

One consequence is worth saying rather than leaving to be found: the columns this
build computes are the document's monospace cells, so a run drawn in a proportional
family is as wide as its face makes it. The caret follows the shaped row rather
than the count, which keeps it on the glyph; the wrap point and the horizontal
scroll are counted in cells, so such a run can run past the column a break was
computed at.

Overrides are stored sparsely: only slots that differ from the theme's palette are
written to the settings file. That is what makes switching between light and dark
keep the user's edits on top of whichever base they picked. A theme import from
a Notepad++ `stylers.xml` is stored as a path rather than as copied colours, so
an edit to the file takes effect without a second import; a path that no longer
exists falls back to the built-in pair rather than failing to start.

### The themes folder

A `stylers.xml` copied into `<config>/npp/themes/` -- `~/.config/npp/themes/` on
Linux -- is offered beside the built-in palettes, under the file's own name, as a
row of `Settings > Theme` and an entry of the Preferences dialog's Theme list. The
folder is scanned when the list is built, once at start-up, so a theme goes in by
copying the file and is dropped by deleting it: no import step, and no second copy
of its colours. Both front-ends read the same list, so the row and the window name
the same theme.

Picking a built-in palette puts a file theme down again. It has to: a file wins
over the palette when the settings are applied, so a row that only wrote the
palette would report a change the screen never made. A file that will not parse is
refused where it is picked, in the words the import command uses, rather than
being recorded and failing to appear on the next start.

A row picked in `Settings > Theme`, or a theme chosen in the Preferences dialog,
repaints the window on the press: the chrome, the toolbar, the gutter and the
text, in both panes of a split. Nothing waits for a restart, which is what makes
the list worth browsing -- a palette is a thing you judge by looking at it.

Looking is the point, so the menu previews: the row under the pointer is drawn
as soon as it is reached, without being recorded. Leaving the row, pressing
Escape or clicking elsewhere puts back the theme the settings name, and only the
pick writes one down -- a hover that recorded itself would leave the editor in
whatever palette the pointer crossed last. The terminal has no pointer, so its
menu waits for Enter like every other row there.

## Playground

"View > Playground" (`Ctrl+Alt+K`) hands the window to a page: a line-number
gutter, rows of code at the editor's own line height, a wall of household
furniture up the right of it -- a sofa, shelves, a table and plants of three kinds
-- a rug of punctuation along the bottom, and a kitten two lines tall who walks
across the text, follows the pointer, jumps from line to line, bats loose words off
them and -- left alone -- finds things on the page to do: swats the furniture,
climbs the wall a piece at a time, crosses the page in super jumps between the
furniture and the code, chases dust, runs a lap, and eventually falls asleep; every
three minutes the page she is standing on goes out in fireworks and is replaced by
another one. `Escape` gives the
window back. The document is never read and never written, so a screenshot of the
mode cannot show anyone's work and three minutes in the page cost no undo step.

The page is flat, and that is the whole idea. It is drawn with an orthographic
camera, one cell to one cell, so a glyph lands on whole pixels and the second line
of code is the same size as the twentieth: what the reader sees is a document,
not a diorama of one. The kitten is the exception -- its boxes go through the same
camera pre-multiplied by a shear, so a cube has a visible side and top while the
letters it stands on stay square. Everything is measured in lines rather than in
pixels, so the mode fills a 1280 by 800 window with about 40 rows of 116 columns and
a smaller window with fewer of both. The height of a line is the editor's, so the
page follows the window scale: on a display that reports 200% the same rows are
drawn twice as large, and the atlas the glyphs are rasterised into is rebuilt at
that size, so they are drawn bigger rather than stretched. Where the scale is fixed
by the preference instead of by the display, the window has not grown with it and
the page holds the rows that fit at the size asked for.

| Piece | Behaviour |
|---|---|
| The page | A gutter of line numbers, rows of code, the bottom five rows a rug of scattered punctuation, and a corner label on a line kept clear for it |
| The ledges | Every intact row of code is a shelf a paw can stand on, and the floor runs under the rug at the bottom of the page, so falling always ends somewhere |
| The furniture | One or two pieces drawn in characters -- a table, a plant, a lamp, a framed picture -- each standing in its own cleared box in the lower half of the page and in the room to the left of the wall, swaying when a paw hits it |
| The wall | Seven or eight pieces against the right edge, one above another: a sofa standing on the rug, then a shelf, a fern, a table, a topiary and two more shelves, each top four or five lines over the last, which is one bound; right-aligned with a column or two of play, and every piece of it somewhere to land |
| The kitten | Walks, sits, crouches, gathers herself and springs onto a line of code, bats a token, swats the furniture, bounds up the wall and onto a plant, goes up the page a foothold at a time, crosses it in super jumps between the furniture and the code, chases dust, runs laps, washes a paw, blinks, flicks its tail; turns to follow the pointer, and lands the paw it aimed |
| Wanting up | Going up is worth half again as much on the rug as at the top of the page: climbing, perching and the super jumps are weighted by how far up she already is, so the low half of the page is a place she leaves rather than a place she lives |
| The tokens | Whole words knocked off a line by a paw, carrying the syntax colour they had where they stood; they fall, bounce once, and come to rest on the next ledge under them or on the floor, with a shadow under each |
| The dust | Specks that wander on their own; one within reach of a paw is thrown in a short arc and fades where it lands |
| The light | A jump leaves a band of colour along the arc she flew, a small halo travels with her, a landing puts a ring on the paper with a burst of confetti, and every fourth piece of trail is a star; a swoop lays the same light twice as wide and a whole turn of the wheel long |
| The run | Now and then she picks the far end of the ledge she is standing on and crosses it at twice her running speed, taking the characters in her way and dragging a streak of light along the line as it comes apart; a run with time left on its clock takes another leg, and one leg in three is the line over her head |
| The lap | Her other fast mood: the whole page is the target and the speed is between a run and a dash, raking and streaking exactly as a dash does, turning onto a new line whenever it reaches the end of the one it is on |
| The blast | A run has two ends and both of them hit: pushing off and stopping from that speed take everything within a radius of her paws at once, each run of characters thrown away from her |
| The climb | She takes the highest foothold one bound can reach -- a line of code or the top of a table, whichever is higher, up to six lines and three across -- and takes another from there, for as long as there is anything over her head, so the ascent zigzags up the page and stops only where the page does |
| The claws | A climb digs in where it leaves: every nine tenths of a line she rises takes a swathe two words wide out of the row her back paws are in, thrown down and outwards, and the furniture in reach sheds what it is made of |
| The top | Reaching the highest place a cat may stand -- two lines short of the top of the page, which is where its ears go -- puts a double ring, a puff of dust and two dozen pieces of confetti on the paper, and the top of a climb is where a swoop begins |
| The swoop | A super jump across the page: up to thirty-four characters in one bound, from the wall of furniture to the code and back again. Out of the wall it is a leg at a time to the left, each a few lines lower than the last, aimed at the end of a line of code, because that is where the writing stops; out of the code it is one leg to the right and up to five lines, landing on the flat top of a piece of furniture. A run keeps one direction and its clock is refreshed at every landing, so a leg is followed by another while there is page left to cross |
| The rainbow | A swoop's trail is twice a jump's: two bands of light, the wider one carrying a whole turn of the colour wheel from the tail of the leg to its landing, and a star in every third piece, so what crosses the page is a ribbon rather than a stroke |
| The landing | The one landing on the page that takes the line it lands on: four characters bitten out of the row, everything within sixteen thrown, two rings, a puff, confetti and the furniture in reach shaking; then a run along what is left |
| The mending | Everything a paw, a run, a claw or a landing takes is remembered and printed back, three characters a second while the page is barely damaged and up to seven times that when much of it is in the air, each one fading in over four tenths of a second, so the page is taken apart and put back rather than emptied |
| Sleep | Three minutes with no input and it curls up where it stands, and `z` floats up off her head |
| Sparkles | Washing and stretching raise a `*` or two off the muzzle, for a second or so |
| Dimming | Four minutes and the page starts to dim, the way a screensaver does |
| Rebuild | Three minutes and the page is rebuilt from the next seed, the old one fading out over two and a half seconds while the new one goes up in fireworks |
| The fireworks | Twenty-four shells across the width of the page on one fuse after another over three and eight tenths of a second: each goes up as a streak from the rug, comes apart eight to eighteen cells a second outwards in sixty sparks across half the colour wheel, and puts a wave of light through everything near it |
| The volley | The shells are coloured from one end of the wheel to the other, so what crosses the page is a rainbow that goes up rather than one that is painted on; the opening burst is a single shell out of the middle of the paper, and a burst also throws twelve stars on its own edge, chips the furniture and raises a puff |

A line of code is a place, not a stripe of colour. Every row the page still holds
is a shelf: a paw can stand on it, a word knocked off it falls onto the shelf
below, and a cat can spring from one to the next. That is what lets the mode read
as a room instead of a scrolling background -- she climbs the page the way it is
laid out, and the page answers by emptying. Gravity is one number, a bounce, and a
surface lookup that asks what is under a point and where it starts, so a word in
the air and the cat in the air are subject to the same rule and no falling thing
can pass through a line that is still there.

A landing and a swing are not the same thing, and the page treats them
differently. A swing takes what is under the paw: the longest run of whole words
on that one line is lifted out, keeping their colours, so a row reads
`let count = 0;` on the left and then a gap and the rest of the line. A landing
only shakes the page and raises dust -- taking a line out from under the paws
would leave her standing on nothing, and a cat that deletes its own ledge is a
bug, not a joke. A bound reaches six lines, and because the arc is fixed while the
height is not, a short hop and a long leap look the same going up and very
different coming down. She crouches first, the way a cat does, and holds it for a
third of a second before she springs.

A run is a third verb, and not a faster walk. A dash picks the far end of the line
she is standing on rather than the most interesting thing on the page, because a
run is horizontal and a target nine lines up is a climb: a cat that aimed at the
farthest thing would walk to the point under it and stand there. Twice her running
speed is fast enough to cross the page in under two seconds, which is what makes it
an event rather than a hurried walk, and she does not stop when she arrives -- the
mood's own clock ends the run, and getting there early only means the paw comes
down on what she found. What she passes comes apart. A swing takes the longest word
under the paw; a shoulder takes whatever is in a swathe nearly three characters wide
at her own row, so a line comes out with a run of holes in it rather than a hole in
it, and the words come away thrown the way she was going. The rake is reported a
character and a half behind her and never under her, because a cat that took the
line out from under its own paws would drop into the page mid-run -- what she leaves
is a furrow, and a furrow is behind. The gap a rake leaves is narrower than the
bridge a shelf is built over, so the line she is running along stays a ledge even as
it empties.

A run has two ends and both of them hit. Leaving the ground at that speed is a
push-off and stopping from it is a fall, so the frames where a run begins and ends
each take everything within a radius of her paws at once, each run of characters
thrown along the line from her to where it stood, which is why the middle of the
hole is empty and the edges look like a burr. That is the page's loudest answer and
it happens twice a run; the furrow between the two is what carries the reader along.

The zoomies are the same animal with the whole page for a target. At one and seven
tenths of a run they rake and streak exactly as a dash does, and because they turn,
one lap crosses four or five lines instead of one. Both of the fast moods start on a
line and not on the rug, because the floor of the room is a rug of punctuation at a
third of the opacity -- scenery and not text -- so a run that started there would
take nothing at all; standing on it, they go up first.

A climb is the one thing on the page that is only up. It is a run of bounds rather
than one, and each is aimed at the highest foothold a single bound can reach -- six
lines, and as much as three across, because the line above her may end before her
column and a climb that only took what was exactly overhead would stop a third of
the way up. Landing on it costs nothing but a ring and a puff: what a climb does to
the page it does with its claws. The foothold is not gone over twice, so an ascent
reaches the top of the page in six or seven bounds and takes about eight seconds
over it, and the place she lands is offset a couple of characters along from where
she stood, which is the difference between a cat going up the page and a cat on a
lift. Where the page above her column runs out, the ascent has run out with it; the
next one starts from wherever she comes down. Two rows at the top are above the
highest place a cat may stand, because that is where its ears go, so the top of a
climb is a cat with its head against the edge of the page and nothing left to take
except the light. It is worth as much as a run in the table that picks her moods,
which is what makes it something a reader sees every minute rather than once.

The claws are the other half of a climb, and they are not a rake and not a swing. A
claw goes where her back paws are -- in the row she has just left -- because the row
she is going to has to still be there, and a cat that clawed the line it was landing
on would have nothing to land on. So the swathe is half a line of height and the
damage is behind her as well as below: every nine tenths of a line she rises pulls
once more, which is what turns four or five bounds into a furrow of missing
characters twenty rows long, with the words falling rather than flying, because the
page is above her and nothing falls up. Furniture in reach of the same claws is
shaken and sheds a card or two. What is left of the page after a climb is a vertical
scar with a cat sitting at the top of it, which the mending then takes half a minute
over.

The wall is what that ascent is for, and it is why the right of the page is margin no
longer. A page of code is a cliff only over the columns the code reaches; past the
longest line there is nothing to climb and nothing to land on, which is why the
right edge used to be kept empty. What stands there now is the furniture of a room
pushed against a wall: a sofa on the rug, then a shelf, a fern, a table, a topiary
and two more shelves, each top four or five lines over the last, which is one bound
and not a lift. They are right-aligned with a column or two of play in them, because
a wall is stacked by someone rather than laid out by a grid, and the plants are in it
because a room has plants and because a cat that has climbed a fern ends up sitting
in it. The wall is placed first and the loose furniture afterwards, so the scatter
stands in the room to the left of it instead of in the way up.

A cat wants up. It is the one thing the mood table says about the animal rather than
about the page: the moods that go up -- climbing, perching on the furniture, and the
super jumps -- are worth more the lower she is, half again as much on the rug as at
the top of the page, so the low half of the page is somewhere she leaves. What that
buys is a mode that is vertical: over a page's three minutes she spends between two
fifths and half of the frames climbing or in the air between two footholds, and the
top of the page is reached on every seed rather than once in a while. The pointer
still wins over all of it -- a mouse that has just moved takes her off the wall --
but a mouse that is already still does not, and the clock does not run out on one.

The wall and the code are the two halves of the page, and a swoop is the leap between
them: up to thirty-four characters in one bound, aimed at whichever half she is not
standing in, because a leap that stayed on its own side would be a jump along a shelf
and that is what a dash is for. Out of the top of the wall it is a leg at a time to the
left, each aimed at the end of a line of code, where the writing stops; out of the code
it is one leg back to the right and up to five lines, because the furniture over her
head is what there is to come down on. Each run keeps one direction -- a cat that
turned round at every landing would be a cat bouncing -- and the clock is refreshed at
every landing, so there is another leg while there is page left to cross. The arc is a
fixed shape and its height grows with its width, so a long leg is a flat, fast crossing
rather than a fall. What follows her is the rainbow of a jump at twice the width and in
two bands, with the colour turning once over the whole length of the leg -- one rainbow
per leg rather than a scatter of them -- and a star in every third piece. The landing
at the end of it is the only one on the page that takes the line it lands on: four
characters gone, everything within sixteen thrown, two rings and confetti on the paper,
the furniture in reach shaking. Every other landing only shakes, because a cat that
took the line out from under its own paws would have nowhere to stand; a swoop is the
end of a flight the wall was climbed for, so it is allowed to bring the line down with
it. A run that comes back to the wall ends in a climb rather than a dash, because the
furniture is what there is to go up.

The furrow is not permanent, and that is what makes the rest of it possible. The
page remembers every character it loses, with the cell it stood in, and prints them
back three a second, each fading in over four tenths of a second; the memory is
capped at two and a half thousand characters, near enough a whole page, so an
afternoon of this costs a fixed amount of memory rather than a growing one. Without
the mending the mode could not afford a cat that wrecked anything, which is what it
used to be: the damage had to be kept rare to keep the page a page, and the result
was a cat sauntering over a document that never changed. The rate is deliberately
near the rate she destroys at. Much faster and the damage is never seen; much slower
and the page slowly turns into gaps -- and one rate cannot serve both a run's furrow
and an ascent's, so the page prints faster the emptier it is, seven times its base
rate at a page with nothing left.

The furniture sheds, too. A prop is drawn in characters like everything else, and a
body that arrives at one takes a card or two out of it and throws them, so a table
loses its middle instead of sitting there being hit.

What follows a run is a wash. The weights that pick her next mood are read off the
mood she is in, and a cat that has just crossed the page at a gallop is a cat with
no play left in it: sitting, grooming and cleaning go from one or two to eight and
ten, and another run is worth nothing at all. That is the whole of the
characterisation -- there is no state machine and no script, only a table of what
each thing is worth right now -- and it is why the mode reads as an animal rather
than as a generator after a few minutes.

The light belongs to the page and not to the drawing, which is what makes it
checkable. The simulation owns every spark: where a piece of trail goes, how long
it lives, how far around the colour wheel it sits. It knows nothing about colour
-- a hue is a number, and one additive pass in the renderer turns that number into
a rainbow -- and because nothing in it reads the clock, a frame at a given time is
reproducible, so a test can count the pieces along a jump without a window. The
trail is laid every part of a cell she flies rather than every few hundredths of a
second: a rule about time piles the light into a white column when she pounces in
place and thins it into a dotted line when she falls off a ledge, while a rule
about distance puts the same band along the same flight at any frame rate. Slow
steps around the wheel are the other half of it: light adds, three pieces of three
hues in one place are white, so a jump turns the wheel once and no more.

The kitten is a few dozen boxes and no skeleton: a body, a head, two ears, four
legs with cream socks, a muzzle, a chin, a nose, two eyes and a tail on a bow
outside the rump. Two lines tall is enough to read as a kitten, and it means the
renderer has one mesh and one draw call whatever the pose is.

She is built in two spaces, not one. The body faces along the page and is turned
a quarter turn, so it is in profile and the length of the cat runs left to right
along the lines. The head is built in its own space with its own small turn, so
the face looks out at the reader. That is the difference between a kitten and a
small dog: a head in profile shows one eye, half a muzzle and no face, so the head
is instead as wide as the body is long and carries the whole of it -- two dark
eyes a fifth of the face with a white glint in each, cream cheeks and chin, a pink
nose, and ears wide at the base and narrow at the tip with the pink of the inside
showing where they stand above the crown.

There are three bodies. Walking, standing, crouching and pouncing share one.
Sitting front-on lowers the hips, folds the hind legs under and brings the tail
down around them. Sleeping replaces the lot with a loaf, the head laid along the
front of it and the tail curled up by the nose. Boxes that stack overlap, and no
box is wider than the one in front of it, because the renderer lights every face:
a top face left showing inside a silhouette is a bright band across the animal,
and a band across a face is a muzzle nobody drew.

What she does is picked from what the page holds. A mood lasts a few seconds and
is drawn by weight from a table that knows the page: swat a piece of furniture,
chase the nearest speck of dust, climb a table or a shelf and perch on its edge,
bat a loose word, run a lap of the rug, pounce, sit, groom, sleep. A line of code
is a better perch than any of the furniture, so she looks up from where she stands
rather than across the page, and a shelf she can already reach is not worth a walk.
follow one drive, rest, which fills while she sits and empties while she plays, so
a cat that has been idle reaches for a table and a cat that has been chasing dust
sits down. A page with nothing to perch on offers no perch, and a cat already
sitting on a table does not pick another one.

A mood that is going somewhere keeps going until it gets there: the timer waits
while she travels and only starts when she arrives, because a cat that gives up
halfway across the page has not done the thing it set out to do. Arriving is not
stopping either -- a walk or a lap that reaches its mark picks the next mark -- so
a patrolling cat keeps moving instead of standing in the middle of the text. When
the mood does start, the paw lands on the thing she walked to, and the page
answers. One method is the whole vocabulary of a paw: words within reach are
knocked away carrying the colour of the line they came from, furniture within a
line of its box sways and settles back exactly where the layout put it, and dust
is thrown in a short arc and dies where it lands. One mood lands one paw.

The material is a corpus compiled into the binary, in eight flavours: Rust, C,
Java, Python, JSON, XML, UN/EDIFACT and CSV. The first six are coloured by the
editor's own lexers, because a page should be printed in the highlighting the rest
of the program uses; EDI and CSV have no lexer here and are split on their
delimiters instead. The open document is never the material. Starting the mode on
the file the user was reading would make it look like a view of that document
rather than a page beside it, and the page's vocabulary is meant to be a different
language every three minutes.

The page changing is the one event in the mode that has nothing to do with the cat,
so it is the one event allowed to be loud. A rebuild fires twenty-four shells across
the width of the page, one every sixth of a second for three and eight tenths of a
second: a streak up from the rug, then a burst sixty sparks wide across half the
colour wheel, a wave of light through everything within a line and a half of it, a
ring of twelve stars on its edge, a puff of dust and a chip out of whatever piece of
furniture it went off beside. The colours run from one end of the wheel to the other
across the volley, so what goes over the paper is a rainbow that goes up rather than
one that is painted on, and the whole of it is bracketed by one shell out of the
middle of the page at the first frame of the new one. The old page fades over two
and a half seconds and the new one rises into its place; the display runs six or
seven, four hundred sparks at its peak against the hundred and thirty the cat holds
on her own, and then it is over and the page is something else.

Two clocks matter and they are different. The page's clock is part of the rules:
it decides when the page is rebuilt and when the kitten sleeps, and it advances
only while the mode is open, so a minute in the page is a minute of the page. The
window's idle clock counts input of any kind -- a key, a click, a wheel -- and it
decides whether the mode may open on its own.

That is the second way in. With "Playground After" set to a number of minutes, a
window that has seen no input for that long opens the page by itself and the mode
behaves as a screensaver; the default is never, because a screen that turns into a
page of code while somebody is reading it is a screen that has taken their
document away. "Playground" is the switch that owns both ways in. Off,
`Ctrl+Alt+K` is inert and the mode never opens by itself, which is also the answer
for a machine that is shared or recorded.

Inside the page only `Escape` is a command. Every other key is a sign that
somebody is still at the desk: it wakes the kitten, keeps the page bright and
cancels the screensaver, and it goes no further, so typing cannot reach a document
that is not being drawn. The line in the corner names the flavour and the page
number, says when the kitten is asleep, and always ends with "Esc leaves"; a
screen reader is given the same sentence as one label, which is the whole
accessibility story of a mode with no widgets in it.

The drawing is three instanced pipelines into one depth buffer -- glyph cards for
the page, boxes for the kitten, camera-facing dots for dust and shadows -- with
the cards sorted back to front. Text is not lit: a document whose syntax colours
depended on where a kitten's lamp happened to be would be a document that changes
colour as a cat walks past it. Only the boxes are lit, and the whole picture dims
together when the screensaver dims it. The glyphs come from an atlas rasterised
once at startup at twice the height they are drawn at, and are tinted per instance
from the syntax style the lexer gave them.

The mode is not in Notepad++, and it is the one place where this editor adds a
whole subsystem rather than matching one: Notepad++ is a program somebody uses all
day, and the alternative to three minutes of kitten is three minutes of something
else.

## Preferences

A centred list of rows, each edited in place: left and right on a row step a
choice, Enter on a switch toggles it, and the dialog edits a *copy* of the
settings which is committed or discarded as a whole. That contract is the same
one the shortcut editor uses, and it is what makes Escape mean "forget it".

A row whose list is long opens it as a panel rather than stepping through it:
Enter on `Theme`, `Language` or `Font Family` shows the names, the arrows move the
highlight, typing narrows the list to what it spells, and Enter keeps the entry
the highlight is on. `Font Family` lists every face on the machine, the monospaced
ones first, because a document is drawn in a grid of cells: a proportional face
can be chosen and will be drawn, and the columns this build computes stay the
document's, which is the same caveat the Style Configurator's per-category faces
carry. Nothing else is filtered out: a machine's Thai or Hebrew face has no
Latin of its own and the shaper draws its Latin from the fallback, so a list
built by asking whether a face has the page's letters would leave out exactly
the readers who need the row. A face of pictures, such as URW's dingbats, is in
the list for the same reason: the row is a name, and what a name draws is what
the font says.

The list is taller than a 1080p window, so the box stops at the edge of the
window and pages its rows: the highlighted row is always drawn, and the rows
above it follow it up the box. That is what the terminal has always done, and
the window now does the same, because a row past the bottom edge is a setting
no key reaches -- the list is one line per setting and it grows with every
Notepad++ page this build implements.

| Row | Values | Default |
|---|---|---|
| Theme | The 50 choices | System |
| Font Size | Pixels, clamped to a sane range | 15 |
| Font Family | Every face on the machine, the monospaced ones first, narrowed by typing | Monospace |
| Window Scale | Follow the display, ×1.5, ×1.75, ×2 | Follow the display |
| Tab Width | Columns, clamped | 4 |
| Indent Using | Space characters or Tab character | Space characters |
| Backspace Unindents | On or off | Off |
| Auto-Indent | None, Basic, Advanced | Advanced |
| Language Tab Width | Same as default, or a width for the document's language | Same as default |
| Language Indent Using | Same as default, Space characters or Tab character, for the document's language | Same as default |
| Language Extensions and Words | A field holding the line the document's language was given, `ext mylang word async`; empty is `None` | None |
| Current Line Indicator | Highlight Background, Frame or None: how the line the caret is on is marked | Highlight Background |
| Frame Width | Pixels of the current line's frame, 1 to 5 | 1 |
| Caret Width | 1, 2 or 3 pixels, None, Block or Block After: the caret's shape | 2 px |
| Blink Rate | The caret's blink period, 0 to 2000 milliseconds, or `Steady` at zero | 500 ms |
| Scroll Beyond Last Line | On or off: whether the view scrolls a page past the end of the text | Off |
| Vertical Edges | Character columns to rule a line down, spaced (`80 120`); empty is `Off` | Off |
| Edge Background | On or off: whether each edge shades the text to its right instead of ruling it | Off |
| Word Wrap: New Documents | On or off: the wrapping a document starts with, before it is switched itself | Off |
| File Status Check | Disable, This document, All documents | All documents |
| Update Silently | On or off: whether a change on disk is adopted without asking | On |
| Scroll After Reload | On or off: whether a reload follows the end of the file | Off |
| Auto-Close Tags | On or off: whether a `>` typed in HTML or XML writes the closing tag | On |
| Search Hidden Folders | On or off: whether find-in-files walks into folders whose name starts with a dot | Off |
| Search Depth | How many folders deep find-in-files walks, 1 to 64 | 24 |
| Minimap | On or off | On |
| Animations | On or off: the master switch for everything that moves. The rows under it are only on the list while it is on | Off |
| Smooth Scrolling | On or off: whether the wheel glides to its destination instead of jumping there | On |
| Motion | Gentle, Snappy, Spring or Linear: the curve and duration a glide uses | Gentle |
| Inertia | On or off: whether a flick of the wheel coasts on after the last notch | Off |
| Smooth Menus | On or off: whether a dropdown slides and fades into place instead of appearing | On |
| Theme Fade | On or off: whether a palette swap fades from the old colours to the new ones | On |
| Buffer Cross-Fade | On or off: whether a change of buffer blends the frame on screen into the one replacing it | On |
| Panel Slide | On or off: whether a panel that appears grows into place instead of being there | On |
| Pane Focus Fade | On or off: whether the pane without the caret is washed towards the page colour, handed over in 120 ms | On |
| Panel Transition | None, Fade, Slide or Zoom: how a panel that appears arrives | Slide |
| Visual Effects | On or off: the master switch for the effects the windowing system draws for us. The row under it is only on the list while it is on | Off |
| Window Opacity | 50 % to 100 % in steps of five, wrapping at the bottom: how much of the desktop shows through the window | 100 % |
| Panel Shadows | On or off: whether the dropdowns and the preferences dialog cast a soft shadow | On |
| Backdrop | On or off: whether the page behind the text is a gradient with a vignette instead of one flat colour | On |
| Grain | On or off: whether the page carries a grain of noise, one speckle per two pixels | On |
| Caret Glow | On or off: whether the caret has a light around it | On |
| CRT Scanlines | On or off: whether the page is drawn as a tube, a lit row every other row and the corners rounded off | Off |
| Chrome Opacity | 85 % to 100 % in steps of five, wrapping at either end: how opaque the menu bar, the dropdowns, the tooltips, the docks and the status bar are | 100 % |
| Page Turn | On or off: whether Page Up and Page Down turn the page, the old one folding away over the new. Not a row of this list any more: it is in `Effects...` | On |
| Tilted Panels | On or off: whether a panel leans back a few degrees as it arrives and settles flat. Also in `Effects...` | On |
| Backdrop Blur | On or off: whether the page behind a dialog, a dropdown or a floating panel is blurred, and drawn under it as glass. The chrome -- the bar, the toolbar, the tabs, the status bar and the docks -- keeps its own frame | On |
| Scroll Motion Blur | On or off: whether a document that is gliding leaves a fifth of the previous frame behind it | On |
| Keystroke FX | On or off: the master switch for the effects that answer a keystroke. The row under it is only on the list while it is on | Off |
| Effects... | The window that gathers every effect of the three masters in one list; the row is on the list while at least one master is on | Edit... |
| Toolbar | On or off | On |
| Toolbar Buttons | The dialog that hides individual buttons; the value counts them | Edit... |
| Hide Menu Bar | On or off; F10 brings the bar back for the session | Off |
| Menu Bar Buttons | On or off: the `+` and `×` at the right end of the menu bar | On |
| Hide Status Bar | On or off | Off |
| Function List | On or off | Off |
| Volatile Find | On or off | On |
| Floating Search | On or off | Off |
| Smart Highlighting | On or off: whether the word under the caret lights up its other occurrences | On |
| Smart Match Case | On or off: whether `Foo` and `foo` are the same word to that highlight | On |
| Smart Whole Word | On or off: whole words only, or every occurrence including the ones inside a longer word | On |
| Smart Follows Find Bar | On or off: whether the find bar's own Match Case and Whole Word boxes replace the two rows above | Off |
| Playground | On or off: whether the page can be opened at all | On |
| Playground After | Minutes of no input before the page opens by itself, up to 60; zero shows "Never" | Never |
| Backup on Save | None, Simple, Verbose | None |
| Custom Backup Directory | A path, absolute or starting with `~`, or `Off` | Off |
| Word Characters | Characters added to the default word list, or `Default` | Default |
| Auto-Insert Pairs | The pairs that close themselves, written as the pairs: `() [] {} "" ''`, plus up to three of your own; empty closes nothing | `() [] {} "" '' ``` |
| Autosave | Seconds between snapshots; zero is off | 7 |
| Remember Inaccessible Files | On or off: whether a session entry whose file is gone comes back as an empty read-only tab | Off |
| File Dialog | System dialog (XDG portal) or built-in browser | System dialog |
| Append Extension | On or off: whether Save As adds the document's first extension to a name typed without one | Off |
| Default Directory | Follow the document, or the last used: where the browser and the Save As field start | Follow the document |
| Recent Files Count | How many recent files the File menu lists, 1 to 30 | 10 |
| Recent Files in Submenu | On or off: whether the list stands in a `Recent Files` submenu of the File menu | Off |
| Ask Before Save All | On or off: whether Save All asks `Save all open files?` before it writes | Off |
| Allow Loading Symlinks | On or off: whether the workspace panels walk into a link to a directory | Off |
| Blank Page At Startup | On or off: whether every launch adds an untitled buffer to the tabs it restores | Off |
| Session File Extension | An extension without the dot: a file named with it opens as a session, not as text. Empty is off | Off |
| Workspace File Extension | An extension without the dot: a file named with it fills the three project slots, not as text. Empty is off | Off |
| Large File Restriction | On or off: whether a document past the size below stops being highlighted and folded | On |
| Large File Size | The size that triggers it, in megabytes, 1 to 4096 | 16 MB |
| Allow Auto-completion | On or off: whether a document past that size still completes words | Off |
| Allow Smart Highlighting | On or off: whether it still lights every occurrence of the word under the caret | Off |
| Allow Brace Match | On or off: whether it still points at the brace that matches the caret's | On |
| Auto-Complete: List Offers | What a list that opens by itself holds: words, functions, or both | Words |
| Auto-Complete: From API File | On or off: whether function completion also reads the language's `.api` file | On |
| Auto-Complete: Learned Words | On or off: whether the words in `words.txt` are offered | On |
| IME Input | On or off: whether the caret tells the input method where the composition is being typed | On |
| Tab Bar | Single Row, Multi-line or Vertical | Single Row |
| Tab Double Click Closes | On or off; the window only, as the terminal has no mouse | Off |
| Tab Exit On Last | On or off: closing the last document closes the editor | Off |
| Tab Label Length | 0 (no limit) to 64 characters, the three dots counted inside the number | 0 |
| New Document: EOL | Windows (CR LF), Unix (LF) or Macintosh (CR) | Unix (LF) |
| New Document: Encoding | The four Unicode forms, then the 41 code pages | UTF-8 |
| New Document: Language | None, or one of the built-in languages | None |
| Language | English or one of the 23 bundled localisations | English |
| Shortcuts | Opens the shortcut mapper | -- |

The four indentation rows are the manual's Indentation page. Tab Width is the
width of a tab stop; Indent Using decides what the Tab key types there, either
spaces up to the next stop or a tab character of its own. Backspace Unindents
makes Backspace over a line's leading whitespace go back a whole stop instead of
one character, and stop at the margin rather than eating the first character.
Auto-Indent decides what Enter puts at the start of the next line: nothing,
the indentation of the line being left, or -- Advanced, the default and what
Notepad++ does -- that indentation plus one level when the line ends just after
`{`, `(` or `[`. The level it adds is typed the way Indent Using says, so a file
indented with spaces does not gain a tab because a bracket opened.

The two Language rows are the manual's per-language half of the same page, and
they are Notepad++'s `langs.xml` entries: a language may ask for a tab width and
for a Tab key of its own, and every other language keeps the four rows above.
What they act on is the *language*, not the file: stepping `Language Tab Width`
while a Rust file is in front writes one entry for Rust, and every Rust file
opened afterwards indents that way. Two things follow from that, and both are
deliberate. The rows show `Same as default` in a dialog opened on an untitled
buffer, because there is no language to change; and a language put back on the
default leaves no line in the file at all, so `settings.txt` holds only the
languages somebody meant to change. Auto-indent and Backspace-unindents are
global, since they describe a keystroke rather than a house style.

The three New Document rows are what every blank page is created with: the
document New makes, the one the window opens at startup, and the one that takes
the place of the last tab closed. Both front-ends build those pages through one
shared function, so a file started in the terminal and a file started in the
window are the same file. A page created this way is not marked as modified --
the preferences are how it was made, not an edit to it -- and picking one of the
three does not change the document in front, only the next one.

Two defaults are worth a sentence. Backup on save is off, because writing `.bak`
files into somebody's source tree without being asked is a surprise and version
control already exists. Autosave is on, because it writes only into the editor's
own directory, and it is the difference between a crash costing an hour of work
and costing nothing.

Backup modes: `Simple` writes `foo.txt.bak` beside the file before overwriting
it; `Verbose` writes a timestamped copy into the application's backup directory
and keeps the last ten per file, deleting the oldest. `Custom Backup Directory`
moves both: a simple copy becomes `<dir>/foo.txt.bak`, and a verbose one goes
into that directory instead of the editor's own, pruned there. It is the
manual's rule with the manual's refusal: a relative path is not accepted, since
`backup` would mean a directory that moves with whatever ran the editor, while
a leading `~` is expanded because that is the short form a person types on
purpose. The row opens a field rather than stepping a value, and an empty answer
puts the built-in location back. The document's read-only
state, the zoom, the split and the tab layout are not in this dialog: they
belong to a view rather than to the program, and they are reachable from the
View menu.

The three file status rows are the manual's File Status Auto-Detection. Both
front-ends poll: once a second, one `stat` per checked document, which is
microseconds and holds no descriptor open the way a watch would. The first row
decides how many documents that is: none, the one in front, or every open one.
The default is every open one, which is what the build did before the row
existed. A document whose file changed is read again unless it has unsaved
edits, in which case the buffer wins and the tab is flagged instead; a tab
monitored with tail -f resolves the other way, because there the file is the
point. That is what Update Silently decides, and it is on by default: off, every
change is a question -- `<name> changed on disk. Reload it?` with Keep and
Reload, Keep first so a stray Enter cannot throw a buffer away -- asked one
document at a time, in the order the poll met them. The last row decides where
the view lands after a reload: off, the scroll stays where it was, which is what
someone editing wants; on, the view goes to the last line, which is what a log
being appended to wants. The two front-ends get there differently, because a
window has a view position of its own and a cell grid does not: the window
scrolls and leaves the caret where it was, and the terminal moves the caret to
the end, since every frame there scrolls just enough to keep the caret on
screen. It is off by default, so a reload never moves anything unless it was
asked to.

The Current Line Indicator row is the manual's Editing 1 control of that name.
`Highlight Background` paints the theme's current-line colour behind the line,
which is what the window has always done and what the terminal now draws too;
`Frame` draws a one-pixel rectangle round the line in the same colour instead,
so the text keeps the page's own background; `None` marks nothing, which is the
answer for a split view where two bands are one too many. A wrapped line is
several rows of one line, so the frame goes round the whole of them -- its two
horizontal edges sit on the line's first and last row, and a rule between two
segments would say the line stops there. The manual's Width slider, which sets
the frame's thickness, is the Frame Width row: one to five pixels, and it
follows the display scale. The terminal has no pixel between two rows to draw a
rectangle in, so it draws
`Frame` as the lit line number in the margin and keeps the band for `Highlight
Background`; `None` takes even the number away, and the caret block is left
saying where the caret is.

The Caret Width and Blink Rate rows are the manual's Caret Settings. The
pulldown's six answers are all there: a bar of one, two or three pixels, `None`
for a caret the reader cannot see, `Block` for a filled cell over the character
before the caret and `Block After` for the one after it. Two pixels is the
default, which is what this build drew before the row existed. The blink is the
window's clock rather than the terminal's: half the period drawn, half missing,
and `Steady` holds the caret still. A keystroke, a click or a return to the
window shows the caret again, so a character typed while it was hidden is still
seen, and a window without focus does not blink at all -- there is nobody
looking. A terminal cannot be told any of it: the cursor there belongs to the
terminal emulator, so both rows name that as their reason rather than pretending
to obey.

Scroll Beyond Last Line is the manual's `Enable scrolling beyond last line`.
Off, the last line of a document stops at the bottom edge of the window, which
is where this editor has always stopped. On, the view may be scrolled a whole
page further, until the last line is at the top with blank space under it --
which is what a reader typing at the end of a document wants of the window, and
what the scroll bar and the wheel can then do. The caret never goes there:
following a caret is pulled back onto the text, so `Ctrl+End` still ends at the
last line, and a document shorter than the window gains no more than its own
last line at the top. The terminal has no such space below its text, so it names
that as the reason it does not offer the row.

The two edge rows are the manual's Margins/Border/Edge page, whose one box takes
zero or more character columns -- one number is one edge, several are an edge
at each, and an empty box is none -- plus its Background mode box. The field is
kept exactly as typed: a word that is not a number is dropped when the lines are
drawn rather than when the field is saved, so a reader sees their own word again
and one rule decides what the page looks like. The line is drawn in the gutter's
tone, because the manual's `Edge Color` is a Global Style this build has not
split out as a slot; the shade is that tone a fifth of the way off the page's
colour. A vertical edge wants a pixel between two characters, which a cell grid
has not got: the terminal offers both rows and names that as the reason it does
not draw them, while still writing and reading the same two settings.

The two large-file rows are the manual's Performance page, which Notepad++ added
in v8.4.7 after quietly turning highlighting off above 200 MB for years. This
editor never had the quiet part: past sixteen million characters a document is
not highlighted and not folded, and the status bar says `LARGE` so that a reader
knows why. A single line has a ceiling of its own, sixty-four thousand
characters, and a line past it is left plain even in a document well under the
large-file size: a minified bundle or a JSON dump is one line, and colouring it
would mean colouring the whole file while the pane shows eighty characters of
it. The state the lexer carries is not moved by such a line either, so the lines
below it keep the colours their own text earns. That constant is a preference now. The switch is the page's `Enable
Large File Restriction`, and the size is its `Define Large File Size`, in
megabytes, one to four thousand and ninety-six -- a ceiling nobody can reach is
the switch turned off with extra steps. The default stays sixteen rather than the
manual's two hundred, because sixteen million characters is where highlighting
already costs several seconds on the machines this editor runs on. The page's
other rows say what *stays* available in a large file, and three of them are
here as choices: `Allow Auto-completion`, `Allow Smart Highlighting` and
`Allow Brace Match`. The first two start cleared, which is what this build did
before the boxes existed -- one pass over the document for a completion and one
per frame for the occurrences tint are exactly the passes the ceiling is there
to avoid -- and brace match starts ticked, because a scan from the caret to
its partner is short. The fourth, `Allow URL Clickable Link`, has nothing to
gate: no part of this editor turns text that looks like an address into a link,
in either front-end. All four answers are one question with three names,
`Settings::allows_in_large`, so a box ticked in the dialog means the same thing
in both shells; the smart box is read where the highlight's key is built, so
ticking it takes effect on the next frame rather than on the next keystroke.
Turning the restriction off is one number rather than a second flag, so a
front-end asks `Settings::large_file_limit` once and hands the answer to the
editor.
`Document::is_large` is gone with it: the ceiling belongs to the editor, which is
where the preference arrives, and every call site that used to ask a document
asks the editor that holds it.

The Ask Before Save All row is the manual's `Enable Save All confirm dialog`,
from its MISC page, and it is the one row there that is a question rather than a
list. Off, `Ctrl+Alt+S` writes every open file as it always did. On, it asks
`Save all open files?` first, with three answers: `Yes` writes, `No` writes
nothing and says `Save All cancelled` in the bar, and `Always Yes` writes and
clears the row, which is the manual's own route back to the one-keystroke
command. Both front-ends ask through the same three shared functions, so the
window's box and the terminal's prompt line ask the same thing in the same
words, and the answer means the same three things in both.

Allow Loading Symlinks is the next box on that page, and the manual is honest
about why it starts cleared: following a link costs a stat per link, and in the
worst case a scan that never finishes. So the row is off, a link is a row with
nothing under it, and ticking it makes the workspace panels -- the folder and
the three projects, in both front-ends -- treat a link to a directory as that
directory. The guard that makes it safe is not a depth count: the scan keeps the
real path of every directory it enters, so a link pointing back into the tree is
listed once and never entered again. A link whose target is gone keeps its row,
because a name that is there should not vanish from the panel.

Blank Page At Startup is the third box on that page, `Always open a new document
in addition at startup`, and it does what it says: with the row on, a launch
adds one untitled buffer to the tabs the session restores, and that buffer is
the one in front -- unless the command line named a file, because a launch that
names a file asked to see that file. Off, a launch puts back what it left and
nothing else, which is what this build did before the row existed. Both
front-ends read the same settings file, so the row means the same thing to the
window and to the terminal.

Session File Extension is the field under that box on the same page, and the
one row here whose answer changes what a file *is* rather than what a command
does. Set, a file whose extension matches -- the dot not typed, the case not
mattered -- opens as a session rather than showing its bytes: the tabs it lists
come in, and the session file itself never becomes a document. Empty is off,
which is what this build did before the row existed and what Notepad++ ships
with, so nobody who has not asked for this can lose a file's text to it. Both
front-ends ask the same shared rule for the same reason the printers do, and
both drop a session entry that names another session file, because opening it
would open a session instead of the tabs the session is about.

Workspace File Extension is the second field under it, and the same idea against
the panel instead of the tabs: a file named with it holds projects, so opening
one fills the three slots and opens the first panel rather than showing a list
of paths as text. Both rules are one comparison in `nn_shared::filekind`, and
both default to empty for the same reason -- a build nobody has configured
opens every file as a document, so the feature cannot surprise anyone into
losing a file's contents. The one place this build is smaller than Notepad++ is
here, and it is worth saying: there, one slot is backed by the file's path and
reads and writes that file; here there is no per-slot file, so a workspace file
loads as the whole list of slots. A file that names no project is refused with
the reason in the bar rather than emptying the slots a reader had.

The Word Characters row is the manual's Delimiter page, and the second row here
that opens a field rather than stepping a value. Notepad++ puts two boxes on
that page -- use the default word character list as it is, or add your
characters to it -- and they are one choice, so this dialog has one row: empty
is the default, and what is typed is added. The default list is the one every
part of this editor had been spelling for itself: anything Unicode calls
alphanumeric, plus the underscore. What the addition changes is everything the
manual says it changes and no more -- what a double click takes, where a whole
word ends for a whole-word search, which occurrences Smart Highlighting lights
up, and where word completion starts -- because all four now ask one shared
list, `nn_core::WordChars`, instead of each keeping a copy of the rule. A space
is refused rather than quietly dropped: a run of spaces is already a unit a
double click takes whole, and the manual warns about the same field for the same
reason. `$(CURRENT_WORD)` reads the list too, since it asks the document for the
word under the caret.

The Auto-Insert Pairs row is the manual's Auto-Insert page, whose five boxes are
the five built-in pairs here: one field, seeded with the pairs in force, is what
a dialog with one list can offer for five switches and three pairs of
characters. Notepad++ gives each custom pair two fields and says only single
characters are allowed in them; a token in this field is one pair written the
way a reader reads it, `<>` or `«»`, and letters are refused because a pair
that opens on a letter would fire in the middle of a word. Empty is a real
answer -- nothing closes -- and a line that does not parse, in a settings file
edited by hand, falls back to the built-in five plus the backtick rather than
leaving the editor with no pair at all.

The four Smart rows are the manual's Highlighting page. Notepad++ shows the two
matching rules twice, once under `Style All Occurrences of Token` and once under
`Smart Highlighting`, and both copies mean the same thing, so this build stores
one pair and both highlighters read it: stepping `Smart Match Case` off makes the
tint on the word under the caret ignore case, and makes the five style commands
in the Style menu paint `Foo` where they were asked to paint `foo`. The third
box on that page, `Use Find dialog settings`, is the fourth row: on, the find
bar's own two boxes decide and the pair above is not read, which is what a reader
who is already running a match case search wants without ticking the box twice.
Three of the four rows are on and the fourth is off, which leaves the default
where this build was before the rows existed: whole words, case taken into
account. The scan is one pass over the document and it is skipped above the
large-file threshold, which is why a document of forty megabytes never pays for
it while you type.

The file dialog choice exists because neither answer is right everywhere. The
XDG portal is the native chooser and respects the desktop's bookmarks, but it
needs a session bus and a portal service; the built-in browser is a modal list of
the directory's contents, looks the same everywhere, and costs nothing at
startup. A machine with no portal gets the built-in browser and a status message
rather than a dead button.

Both open dialogs take more than one file. The portal is asked for a multiple
selection, so the desktop's own gestures apply; in the built-in browser a click
selects a file, Ctrl+click adds or removes one, Shift+click takes a range and
Ctrl+A takes every file in the listing. Enter opens the whole selection, each
file in its own tab, with the last one in front. Save As stays single, because
one buffer is one file.

Both dialogs offer the reference's file-type pulldown, and it is the same list
in both: `All files` first, then every language of the Language menu with the
suffixes it claims, then the user-defined ones. A row matches a file by
*language* rather than by the one suffix its label shows, so `C++ (*.cpp)` also
lists a `.hpp`; `Makefile` belongs to no type, because a name is not an
extension. The portal is given one glob per row, since it matches on patterns.
The built-in browser draws a `Type:` line above the filter: clicking it -- or
`Ctrl+T` -- turns the file list into the type list, where Up and Down walk,
Enter takes a row and Escape goes back. The chosen type is kept for the next
time the dialog opens, and directories are never filtered out of a listing,
because the file being looked for is usually further down.

Which file is "last" is the one the dialog answered last, because the answer is
opened in order and each file activates the tab it creates. The built-in browser
answers in the order the rows were marked, so the file clicked last is the one in
front. The portal answers in an order of its own choosing -- normally the
listing's, so the last name in the answer wins -- and there is no way to ask a
portal which file was clicked last.


### Motion

Everything that moves is behind one switch. `Animations` is off by default,
and while it is off the rows under it are not on the list at all -- not greyed,
not stepped over, absent -- and the window behaves exactly as it did before
motion existed. Turning it on puts `Smooth Scrolling` and `Motion` under it, and
their values are kept while it is off, so switching it back on restores the
setup instead of resetting it.

`Smooth Scrolling` makes the wheel glide: a notch sets a destination and the
view travels there in 90 to 200 milliseconds instead of jumping, and a second
notch before it lands extends the destination rather than starting again.
`Motion` is the curve, and the distance is not a setting -- a choice of four is
a choice a reader can make, a pair of numbers is not:

| Preset | Curve | Duration |
|---|---|---|
| Gentle | ease-out cubic | 260 ms |
| Snappy | ease-out quad | 90 ms |
| Spring | damped spring, one overshoot of about six per cent | 200 ms |
| Linear | none | 140 ms |

`Inertia` carries a flick on: four notches inside eighty milliseconds of each
other leave the text coasting for another 420 milliseconds, at a speed that is
already slowing down, and it stops on the last line rather than overshooting.
It is off by default, because a touchpad sends momentum of its own and two
momentum phases together make the page run away. A notch on its own never
coasts: a reader turning the wheel one click at a time is aiming at a line.

Each duration above is the time one *step* takes: three lines, which is one
notch of the wheel. A longer travel gets a longer clock -- the square root of
the distance, floored at the preset and capped at twice it -- so a page turn
takes about half a second and a jump to the end of a file the same, instead of
a blur that the eye reads as a jump. A move of one line or less gets 90 ms
whatever the preset, because that is typing, not travelling.

`Smooth Menus` brings a dropdown in over six pixels and fades it from nothing
to solid, on the preset's clock. The menu is hit-tested against the geometry it
settles on, so a click that arrives mid-slide lands on the row the reader aimed
at rather than on the row that happened to be under the pointer. Closing is
instant: a menu that lingered would keep eating clicks it no longer answers.

`Theme Fade` walks the whole window from one palette to the next: every colour
is mixed from the old value to the new one over the preset's clock, so a swap
reads as a change of light rather than as a flash. A hover in the theme picker
is not faded -- a preview that lagged behind the pointer would be a preview you
cannot use -- and neither is a saved `stylers.xml`, which replaces the palette
whole.

A glide always lands exactly on its destination, the spring included, and it
clamps at the first and last line instead of bouncing off them. Any key, any
click and any resize ends it where it was going: a caret that arrives where the
text is not would be worse than a jump. The coast is a glide like any other, so
a click during it stops it dead.


### Visual Effects

The second master switch, and the same rule: `Visual Effects` is off by default,
the rows under it are not on the list while it is off, and their values are kept
as they were. Unlike `Animations` it is not about time -- it is about work the
window can ask something else to do, and the first such row costs no frame at
all.

`Window Opacity` makes the window see-through. It is not a shader and not a
blend pass: the compositor already draws every window over the desktop, and X11
has one property, `_NET_WM_WINDOW_OPACITY`, that says how much of the window to
show. Setting it is one round trip to the X server when the row moves, and
nothing per frame afterwards, which is why it is the first visual effect in the
list. The value offered is 50 % to 100 %: below about half the text stops
reading whatever the palette, and a window nobody can read is not a setting.

The property is written at startup, again on the first frame -- creating the
surface replaces the window, and a property dies with the window it was set on
-- and whenever the row or its master switch changes. 100 % does not write the
opaque value: it takes the property away. A compositor has a cheap path for a
window that carries no opacity, and a window carrying the maximum can stay on
the blended one, which is a copy of the whole window every frame to draw
something fully opaque. 100 % therefore looks exactly like the window did
before the row was ever touched.

A press on the row is answered first and by that write alone: the two window
rows are the one pair that changes nothing about the text, so they take a
shortcut past the fonts, the palette and the layout rather than re-shaping a
document for a 32-bit value. The X connection is opened once and kept, because
a handshake, an atom lookup and a close around one request is three round trips
where the work is one -- on a server busy drawing a 1440p window at 120 Hz, the
length of that queue is what a keypress would wait for. Holding the arrow key
through ten steps costs ten requests, not ten re-shapes.

`Panel Shadows` puts a rim of darkness under the dropdowns and the
preferences dialog: six black rectangles, each larger and fainter than the one
inside it, pushed before the panel so only the margin outside it is seen. That
is a shadow without a blur target, a second pass or a texture to keep -- the
overlap of the rings is the falloff, and the panel covers the middle. A menu's
shadow rides its own fade, so the two arrive together; a shadow that appeared
after the panel would read as a second thing opening.

`Backdrop` gives the page a gradient instead of one flat colour: twenty-four
bands from five per cent of white at the top to seven per cent of black at the
bottom -- the palette's own background mixed, not a fixed pair of greys, so a
light theme stays light and a dark one stays dark -- with a vignette of twelve
steps on the four edges, reaching eighteen per cent of the page's height and
thirty-five per cent of black at its darkest. The bands are opaque and do not
overlap, so the gradient is exactly the mix of its two ends; the vignette is the
only thing laid over it, and it fades by the square of the distance rather than
linearly, which is what keeps its inner edge invisible. All of it is in the same
draw call the flat rectangle used, so the cost is fill and no new state.

`Grain` puts a speckle on the page, one every two pixels, under every glyph:
the cheapest way to give a flat page a surface. It is a hash of the pixel's own
coordinates in the fragment shader rather than a texture, and it takes its ink
from the page -- white at one and a half per cent on a dark page, black at six
per cent on a light one, because a black speckle on a black page is nothing at
all. It goes on last of the background layers, so the gradient and the vignette
are under it and the text is over it, and the whole page is one rectangle
whatever its size.

`Caret Glow` stacks five rings around the caret in the caret's own colour, each
larger and fainter than the one inside it, seven pixels of spread at the widest
and a third of the caret's ink: the caret is the brightest thing in the middle of
its own light, and the trick is the one the panel shadows use rather than a blur.

`CRT Scanlines` draws the page as a tube: a lit row every other row of pixels, in
white at three and a half per cent on a dark page and black at twenty-two per
cent on a light one, and the vignette above at a sixty-pixel reach. One
rectangle covers the page and the fragment shader decides which of the two rows
takes the ink, so the row costs a hash per pixel rather than a rectangle per
line. On a dark page the lit rows come out at 62 against the page's 30.

### Keystroke FX

The third master switch, and the only one that answers the reader rather than
the window: `Keystroke FX` is off by default, and while it is on every letter
typed into a document sets off the effects that are switched inside it.

They are gathered in the **Special Effects window**, opened by Enter on the
`Effects...` row, because three switches about one subject are not at home in a
list of a hundred settings -- and because the effects of the other two masters,
`Animations` and `Visual Effects`, were scattered through that list as well. The
window lists **every** effect of the three masters, in one place: the rows under
`Animations` first, then those under `Visual Effects`, then the keystroke three,
with a blank line between the groups. It appears while at least one of the three
masters is on.

It is a small centred panel with the same frame, shadow and highlighted row as
the list, and its own keys: Up and Down walk the rows, Left and Right step a
value down and up -- which turns a switch over, the way those keys do in the
dialog behind it -- Enter walks a value up, and Escape closes the window rather
than the dialog under it. Every row under `Animations` is here
and not in the list -- motion is six shapes and a clock, not a switch in a list
of a hundred settings -- and the master itself stays in the list, so motion can
still be turned on without opening anything. The keystroke effects read:

| Effect | What it is |
|---|---|
| Ripple | two circles spreading out from the caret, the crest leading and the trough a beat behind, both slowing as they go and fading as they spread |
| Sparks | ten streaks thrown out and up, each leaning along the axis it travels furthest on and slowing on a square root |
| Wick | a flame of three stacked rectangles over the caret, rising for the first third of its life and going out over the rest |

A ripple's circles are one rectangle each: the fragment shader draws the edge of
a circle from the fragment's own corner, which is what sixteen dots around the
caret could not do -- they read as a stop sign -- and what eighty of them were
not worth. The whole burst is over in under two fifths of a second, because at
forty words a minute a key lands every 250 ms and an effect that outlived that
would be three effects at once.

A keystroke does not know where the caret is drawn, so the key sets a flag and
the next frame puts the bursts at the caret it has just placed: the ring is
centred where the letter the key typed has just left the caret, and the frame
loop keeps asking for frames while a burst is in the air.

`Buffer Cross-Fade` is the one row of the batch that moves and reads as a change
of place: switching tabs, closing a tab or moving to the other pane blends the
frame that was on screen into the one replacing it over 140 ms. The frame is
kept in a texture of the editor's own -- the swap chain's copy is gone the
moment it is presented -- and blended back over the new frame by a full-screen
triangle with one texture lookup and one uniform, so the text underneath is
already the new buffer and legible while the old one fades off it. The copy
happens only between fades: a frame drawn during one of them blends the kept
frame and does not overwrite it, which is what keeps the whole 140 ms fading
from the page the reader left rather than from the page they arrived at.
Nothing is kept at all until the row is on, so the frames of a reader who
leaves it off cost exactly what they cost before it existed.

`Panel Slide` is the cheapest of them, because the dock is laid out every frame
whether anything moves or not: a panel that has just appeared is a fraction of
its thickness for 180 ms and grows into it, eased out so it arrives rather than
stops. There is no pass and no texture -- the division the layout already does
is the animation, and the text inside is clipped by the rectangle as it grows.
The clock starts on the frame the panel's own open state changes, so no command
that opens a panel has to remember to tell the animation, and a slide that is
over is forgotten before the next frame. Closing cuts rather than slides: the
panel's state is closed, which is also what makes its content go away, and an
empty strip shrinking for 180 ms would be a worse answer than the cut.

`Pane Focus Fade` is about a split: the pane a keystroke would not reach sits
under a wash of the page's own colour, 35 per cent of it, so the two are told
apart without a border. When the focus moves, both washes are in flight at once
-- the pane losing the caret washing over, the one gaining it clearing -- with a
smoothstep over 120 ms, so the two hand it over rather than one snapping on as
the other snaps off. It is one rectangle per pane in the overlay pass, which is
the pass drawn after the glyphs and before every menu, tooltip and floating
panel: the wash lies over the document and under anything the reader opened on
top of it. A theme's page colour rather than black, so a light theme washes
towards white.

`Chrome Opacity` is the one effect that makes the window look like glass rather
than like a photograph of glass: the menu bar, the dropdowns, the tooltips, the
docks and the status bar are drawn at 85 to 100 per cent, over the page. It is
one multiplier on the draw call rather than a parameter of the six widgets that
draw chrome -- `QuadRenderer::set_alpha` -- and one pass over the text areas
that turns `default_color` down with it, because the chrome's glyphs are drawn
from that colour rather than from per-span colours. The dialogs are left out:
a box of text with the document showing through it is harder to read for no
gain, and the veil is lifted the moment the overlay reaches them. The floor is
85 per cent, which is where a menu stops being readable as a menu.

`Page Turn` is Page Up and Page Down as a page and not a scroll: the view
jumps to the new page on the frame the key arrives, and the page that was there
folds up about the top of the text and fades out over 220 ms. The leaf is a copy
of the frame that was on screen when the turn began -- copied once, because the
frame kept for the cross-fade is rewritten every frame and a leaf that folded a
picture of itself would never run out of leaves. A page key that moves the caret
without moving the view is not a page turn and keeps the ordinary glide.

`Tilted Panels` is the first row drawn through a projection of our own. A panel
that is arriving leans back twelve degrees about its own middle and settles flat
by the end of the slide, and its name and rows lean with it: glyphon's shader has
no projection, so a leaning panel's words go through our own pass instead, in the
same order and with the same clipping glyphon applies. The lean is one matrix on
a batch of rectangles and one on the glyph camera, so it costs a second draw call
for as long as the slide lasts and nothing at all afterwards.

`Backdrop Blur` is glass: while a dialog, a dropdown or a floating panel is
open -- the search sheet excepted, because a reader finds and replaces while
looking at the text -- the frame already on screen is blurred to a quarter of its size and back
-- nine taps across, nine down -- and drawn under the surface. It covers the
page and only the page: a menu bar that went soft under its own dropdown would
be the bar the reader just clicked, so the veil is cut to the text area and the
chrome keeps the frame it had. The panel's own colours are mixed into it, so
what shows through the dialog is the shape of the document and none of its
letters. It is drawn from the frame kept for the cross-fade, which is the only
whole frame there is; a still window redraws nothing, so nothing is copied and
nothing is blurred until something opens.

`Scroll Motion Blur` is the cross-fade's texture doing a second job: while the
document glides, the frame before this one is laid over the new one at a fifth,
which is what a camera does and what makes a fast glide read as movement rather
than as a jump. It costs nothing when the text is still -- the row is asked for
on every frame, and the answer is zero the moment the glide ends, so the still
window pays for the copy and the pass not at all. It needs the second texture
the cross-fade does not: a frame that copies and blends in the same turn cannot
do both to the same texture, so the two swap places every frame.

`Panel Transition` is the shape `Panel Slide` uses: `None` is the panel being
there on the next frame, `Slide` grows it out of its edge at full opacity,
`Fade` gives it its whole thickness at once and washes it in from the page
colour, and `Zoom` does both, starting most of the way there. The wash is the
same rectangle the pane wash uses, over the panel's own rectangle, so it covers
the panel's text and nothing opened on top of it.

There is no equivalent on Wayland, where the decision belongs to the
compositor and a client cannot ask for it; the request is dropped there rather
than pretended, which means the row does nothing under a Wayland session.
Nothing else in the editor changes with it -- the text is drawn opaque, into a
window the compositor then blends -- so the font, the palette and the caret are
the ones the other rows gave.


## Sessions, Backups and Crash Recovery

Three mechanisms, for three different failures. A session is what you meant to
come back to; a backup protects the file you had; a snapshot protects the work you
have not saved yet.

### Session

`session.txt` holds the recent file list (ten entries, most recent first) and
the open tabs with their carets, their pinned state, their colour and their
language, plus which tab was active. The format is line-oriented and
deliberately dumb: a keyword, a space, and the rest of the line, with numbers
before paths so a path containing spaces needs no quoting.

The language is written by name -- `Rust`, `Plain Text`, the name a language file
gave itself -- and read back by name, because a name is what survives a restart:
the built-in table is compiled in, but a user-defined language can be added,
renamed or removed between two runs, and an index would then point at somebody
else's language. A name nothing answers to now leaves the extension's answer in
place, which is the language the file would have opened as on its own. A name
holding a space is percent-escaped, since the field after it is the path and the
path is the one thing allowed to hold spaces.

The view is written down too, which is what makes reopening a workspace feel
like coming back to it: the blocks that were collapsed, the lines that carried a
bookmark, the line at the top of the screen and the first column on it. The two
numbers are read back into whichever scroll model the front-end has, and the
folds and the bookmarks are applied to the document itself, so a second save
writes the same view it read. It is best-effort by design: a file edited since
the session was written has different lines, so a fold on a line that can no
longer hold one is dropped rather than left hiding the wrong text, and a
bookmark on a line that is gone goes with it.

A session entry whose file has gone is dropped, which is what a moved or
deleted file is worth: a tab on a file that is not there would be a tab whose
save writes an empty file. "Remember Inaccessible Files" is the other answer,
and it is the one for the network drive that is not mounted this morning and the
laptop that opens before the external disk spins up. On, the entry comes back as
an empty tab that carries the path, marked read-only: the row stays in the
session, `Reload from Disk` fills it once the file is there again, and a Save
cannot drop an empty buffer over a file that was only unreachable. The tab is
clean, so "Save All" and the autosave pass over it. A file that is present and
unreadable is dropped either way -- a placeholder for one of those would be a
save away from replacing it.

A file named on the command line is one more tab, not the whole window: the
session reopens beside it, with the named file in front, and a name the session
already holds is not opened twice. Both front-ends read the same rule from
`Session::launch_paths`, so a window closed with nine documents open comes back
with all nine whether it was reopened from the launcher or from a file manager.

The file is written when the editor exits and by "Save Session..." at any time.
Both write the same format, so a named session is a file a user can keep, copy
between machines, or check into a repository, and the resume file is just the
session the editor wrote for itself. A session is therefore a document rather
than a hidden state.

The terminal's File menu has the same two rows, under the same labels -- `Load
session:` and `Save session as:` -- and the field starts on the file the editor
restores, because that is the one a reader means by "the session". The words
that follow are the window's too: `Saved 2 tab(s) to ...` and `Loaded 2 of 2
tab(s) from ...`, counted the same way, so a session saved in one front-end
opens in the other.

### Backups

A save is the one operation in an editor that destroys data on purpose: the bytes
on disk are replaced by whatever is in the buffer. The backup modes are described
in "Preferences". A backup is taken before the write, and a backup that cannot be
written is reported and then ignored: refusing the save the user asked for
because a directory is full loses more than it protects.

### Snapshots

While the editor runs, a timer writes every modified buffer -- and only the
modified ones -- into the application's snapshot directory, seven seconds apart
by default and by the same interval in both front-ends. The snapshot is a list
plus one file per buffer, pruned as buffers become clean, and the same write
happens on the way out: when the window closes, when File > Exit leaves, and
when `Ctrl+Q` ends a terminal session. Leaving is not a decision to throw the
work away, and an exit that took no snapshot would cost whatever was typed since
the last tick. It is cleared by the next write that finds nothing unsaved, by
turning autosave off, and by a restore, so a run that ended with unsaved buffers
offers them back exactly once.

On startup a snapshot that is not empty is offered for recovery. Each buffer
comes back with the text it was snapshotted at, at the caret it had, and with
its path when the file is still there -- an entry the session has already
reopened is filled in rather than opened twice, and one whose file has since
been deleted comes back untitled, so the path is lost and the text is not. A
buffer whose text already matches its file comes back clean, or the unsaved mark
would outlive the work it marks. A buffer whose file has changed on disk since
the snapshot is offered anyway and the difference is reported, because the
alternative is deciding on the user's behalf which copy is more valuable. The
manifest is read once and then cleared.

The distinction from a backup matters. A backup writes into the user's own
directory, which is why it is opt-in; a snapshot writes only into ours, and it is
on by default.

## Split View

Split view is the one feature that changes the shape of everything else: two
documents on screen at once, each with its own scroll position, its own tab
strip, and its own idea of where the caret is.

| Row | Effect |
|---|---|
| Split Vertically (`Ctrl+Alt+Shift+V`) | Two panes side by side |
| Split Horizontally (`Ctrl+Alt+Shift+H`) | Two panes stacked |
| Rotate Split | Swaps the orientation, keeping both panes' contents |
| Remove the Split (`Ctrl+Alt+Shift+U`) | Back to one pane; the other pane's tabs move into this one |
| Move to Other View (`Ctrl+Alt+Shift+Right`) | Moves the active document to the other pane |
| Clone to Other View (`Ctrl+Alt+Shift+Left`) | Opens a second view of the same buffer |
| Focus on Another View | Moves the keyboard to the other pane |
| Synchronize Vertical Scrolling | The panes scroll together vertically |
| Synchronize Horizontal Scrolling | The panes scroll together horizontally |
| Synchronize Across Views (Zoom) | A zoom change applies to both panes |

A clone is a second view of the same document, not a copy: an edit in one appears
in the other, the undo history is shared, and closing one leaves the other open.
That is what makes a split useful for comparing two parts of one long file.

Each pane lights its own: the word its caret stands in takes the smart
highlight, and the brackets beside that caret are pointed at, in both halves at
once. The half the reader is not in keeps the marks of its own caret, which is
Notepad++'s answer, and the terminal does the same -- it asks each pane's tab for
its own list once per frame and caches it against the tab, the revision and the
word. Search matches are the exception, and deliberately: they belong to the view
the search was run in, which is also Notepad++'s rule.

Scroll synchronisation is a preference as well as a menu toggle, and it is off by
default: two panes usually hold two different files, and making one move should
not move the other. When it is on, the other pane takes the scrolling pane's
first line, which is what `sync_scroll` does in both front-ends: the terminal
copies the line and the wrapped segment once per frame, before the frame is
drawn, so the two panes cannot show different places.

The horizontal half of the pair is refused in the terminal rather than answered
with a toggle that would move nothing: a cell grid cuts a long line at the right
edge and marks it, so there is no sideways position for two panes to share.

The layout arithmetic is a pure function with tests, because a click that lands
in the wrong document is the kind of bug nobody notices until it edits the wrong
file.

## Panels and Docks

Every panel can be closed, and none of them is open by default except the
minimap: a text editor's job is the text.

### Folder as Workspace

A tree of one directory, docked on the left, with a filter field. Directories
expand on click, files open on double click, and the tree is rescanned when the
panel is opened or refreshed. The scan is depth-limited and skips hidden entries
and anything that is not readable.

A symbolic link is a row like any other, and whether the scan walks into it is
the Allow Loading Symlinks row's answer, off by default. Off, a link to a
directory is drawn as a leaf: the row is there and the directory behind it is
not, which is what the panel showed before the row existed. On, the row is the
directory it names and opening it shows what stands behind the link. Either way
no directory is walked twice -- the scan remembers the real path of everything
it has entered -- so a link that leads back up the tree is a row with nothing
under it rather than a scan that never ends. Both front-ends build their trees
through the same `nn_core::workspace::Tree`, so the row means the same thing in
the dock of the window and of the terminal.

A filter is a substring match on the name, applied to the flattened rows rather
than to the tree, so a match deep inside an unexpanded directory still appears.

### Project panels

Three project slots, each holding one named project, each project a tree with as
many roots as it has directories. The tree is the same widget the folder panel
uses. Projects are stored in `projects.conf` and written on every change rather than on
exit, because a project list is a deliberate arrangement and losing it to a
killed process would be a surprise. "Find in Projects" searches every root of
every project, and the search deduplicates by canonical path so a project that
lists both a directory and something inside it does not report twice. That is the
Notepad++ model exactly: a project is a named list of directories, not a build
system.

The terminal docks the same panel. The three rows are in its View menu, the tree
is the folder dock's widget under the project's own name, a slot nobody has used
starts from the folder the document in front is in -- an empty tree would look
like an empty folder -- and "Refresh Folder" scans it again. The file is read
and written by `nn_core::project`, so a project arranged in the window is one
the terminal opens, and the other way round.

### Document Map

The minimap: a compressed picture of the whole document in a narrow column on
the right edge, built from the same per-character styles the editor uses. Each
pixel row stands for a band of document rows, and the longest of three sampled
rows in the band is drawn as a handful of style runs, which is enough to read the
shape of a file at a glance. Clicking or dragging in the column scrolls the
editor, which makes it a scrollbar with content.

The strip spans at most two hundred characters of a line. A line longer than that
-- a minified bundle, a record of training data -- is cut at the right edge
instead of squeezed into the strip: the column is seventy-eight pixels of drawing
room and a character narrower than half a pixel is not drawn at all, so scaling
the picture to a thirty-thousand character line is how a column of dense records
used to come out empty.

The picture is cached and rebuilt only when the document changes. Reaching into
a rope is a tree descent per line, so doing it per frame would cost more than
drawing the text itself.

The column is as tall as the document needs and no taller. It grows at two
pixels a row and stops at the bottom of the pane, so a long file still fills the
edge while a short one leaves most of the edge empty. A five-line file used to be
spread over the whole column, which made it read as a five-hundred-line one.

### Document List

Every open document with its title, the active one marked. Choosing a row
switches to it. It is the answer to "which of these forty tabs is the one I
want", and it is the same list as Window > Windows.

The rows are in the order the documents were last worked in, not in the order
their tabs were opened: the first row is the document you are in, the second the
one you came from. A tab carries a number of its own for this, handed out when it
opens, so sorting the strip or closing a tab does not rewrite the order -- a
document is remembered by what it is, not by where its tab happens to stand. A
document that has never been in front comes after the ones that have, in strip
order.

`Ctrl+Tab`'s Document Peeker is the same list in the terminal, because a cell
grid has no pointer to hover a strip with: the row opens the list, the arrows
walk it, and Enter switches. The order is the same in both front-ends, from the
same code, which is why the row a reader lands on is the document they expect.

### Change History

A docked list of every change made to the current document, newest at the
bottom, built from the undo stack. Each row says when the change happened, where
it was, and what it did; clicking a row reverts the document to the state it was
in after that change, which is what makes the undo stack navigable rather than
linear. "Clear Change History" empties it.

The two step rows and the clearing row are in the terminal, over the same undo
stack: a step back is `undo`, a step forward is `redo`, and the ends say
`Already at the oldest change` and `Already at the newest change` in the window's
words. The docked list itself is still to come, which is why the panel row is one
of the four the terminal does not answer yet.

### Character panel

A grid of the 256 code points of Latin-1, one cell each, with a click inserting
the character at the caret. It exists for the characters a keyboard cannot
produce: the box-drawing set, the accented letters of a language the layout is
not set to, the currency signs. The panel stays open after a click, because
picking one character from a grid is rarely the whole errand -- the box-drawing
set is used a row at a time.

### Clipboard history

Ten entries, newest first, one line per row so a multi-line copy cannot push the
popup off the screen. Choosing a row pastes it. Consecutive duplicates are
collapsed.

### The clipboard's other formats

`Paste Special` holds the formats the platform clipboard can carry beyond plain
text. `Paste HTML Content` reads `text/html` and inserts the markup's source as
text, because there is no rich text here to paste into -- Notepad++'s row makes
the same choice for the same reason -- so a table copied out of a browser
arrives with its structure rather than as one run-together line. A clipboard
holding no HTML falls back to the plain paste.

`Copy Binary Content` and `Cut Binary Content` take the selection in the
document's own encoding: a row out of a Shift-JIS page goes over as the bytes
that page held, not as the UTF-8 it was read into, and the byte-order mark stays
behind because a mark belongs to a file rather than to a selection out of one.
The window's clipboard carries text, so those bytes travel only when they are
text -- the UTF-8 family, and anything ASCII -- and a set whose bytes are not
UTF-8 says so on the status bar instead of mangling them into it. The terminal
has no such limit, and its chapter says why: `OSC 52`'s payload is base64 over
bytes. `Paste Binary Content` reads the clipboard back through the document's
encoding, the same rule from the other side.

## Printing

Printing is two halves. The layout and the PDF are pure functions in `nn-core`;
the window half is a preview sheet, a page count and a handoff to the system
printer.

The editor is monospace, so a page is a grid: a fixed number of columns across
and a fixed number of rows down, both derived from the paper size and the font
size rather than hard-coded. Long lines either wrap at the page width or are
clipped, and the preview says which. Tabs are expanded to the document's tab
width before measuring, because a tab is not a character on paper.

Five paper sizes: A4, A5, Letter, Legal and Tabloid, in portrait or landscape.
The preview shows one sheet with the header and footer in their real places.

Three margin presets: Narrow (half an inch), Normal (two centimetres) and Wide
(three), stepped from the preview's `Margins` button, and remembered with the
rest of the setup. Four numbers per edge, the manual's millimetre field, would
need a text field the preview does not have.

Headers and footers are templates with three zones each, separated by tabs, and
these fields: `$(PAGE)` (also spelled `$(CURRENT_PRINTING_PAGE)`),
`$(NB_PAGES)`, `$(FILE_NAME)`, `$(FULL_CURRENT_PATH)`, `$(CURRENT_DIRECTORY)`,
`$(CURRENT_DATE)` (also `$(SHORT_DATE)`), `$(LONG_DATE)` and `$(CURRENT_TIME)`
(also `$(TIME)`).
The bracketed spellings are the manual's names for the same values, so a
template copied out of its page prints rather than showing the token it came
with. An unknown token is left as it stands rather than blanked, because a
header reading `$(PAGE_OF)` is a visible mistake while one reading nothing at
all looks like a broken feature. `$(PAGE)` in the footer is the default, so a
printed document is numbered without asking.

The `Pages` button decides what a `Print` press covers: the whole document, the
page the sheet is showing, or the selection. The selection answer is only in the
cycle when something is selected, and it lays the selected text out on pages of
its own. A run of pages keeps the numbers it was laid out with, so pages 3 to 5
of a document say 3, 4 and 5 rather than starting again at one.

There is no print backend in the process. The way to get ink on paper on Linux
is to hand a file to CUPS, and the format CUPS handles best without a driver
dependency is PDF, so `nn-core` writes one. "Print..." opens the preview, where
the paper, the orientation, the margins, the page range, the line-number gutter
and the header and footer are chosen; "Print Now" sends the current setup
straight to the printer. The header and footer templates themselves are read
from the settings file (`print_header`, `print_footer`), because they are
templates and the preview has no field to type one into.

## Plugins

Notepad++ plugins are DLLs loaded into the process. That is a Windows answer to a
Windows problem: it needs a compiler per platform, it gives the plugin the run of
the address space, and a bad plugin takes the editor down with it. Neko++ takes
the other road.

What that road looks like from the menu bar is one submenu per running plugin,
named by the plugin and holding its commands. The rest of this chapter is what
sits behind that submenu: the file a plugin is, the interface it is written
against, the five that ship, and the switch that decides whether any of it runs.

### What a plugin is

A plugin is a `.wasm` file in the `plugins` directory under the configuration
directory. It is interpreted with a bounded stack, bounded memory and a step
budget, and the only way it can touch the editor is through fifteen host
functions. A plugin that traps, loops or reads out of bounds loses its own command
and nothing else.

The interpreter is written in `nn-core` rather than pulled from a crate: the
build is offline, no WebAssembly runtime is vendored, and the subset a
text-editing plugin needs is small. It implements the MVP instruction set minus
the parts that need a table -- `block`, `loop`, `if`/`else`, `br`, `br_if`,
`br_table`, `return`, `call`, `drop`, `select`, locals, one memory, the integer
and floating-point arithmetic and comparisons, and the conversions between them.
`call_indirect`, globals, tables and the reference types are rejected at load
with an error naming what was found.

There is no validator and no JIT. Values carry their type at run time and an
instruction that finds the wrong one traps, so a malformed module fails on the
instruction that is wrong rather than at load. A command that walks a large
document is interpreted, which is slow enough to notice and fast enough for the
commands plugins actually implement.

### The ABI

A plugin exports its name, its command count, its command names and one `run`
entry point:

| Export | Signature | Meaning |
|---|---|---|
| `npp_name` | `() -> i32` | Pointer to a NUL-terminated UTF-8 name |
| `npp_command_count` | `() -> i32` | How many commands the plugin offers |
| `npp_command_name` | `(i32) -> i32` | Pointer to a command's name |
| `npp_run` | `(i32) -> i32` | Run command `n`; zero is success |
| `npp_message` | `() -> ()` | Optional: a message arrived; read it with `msg_len` |

Host functions live in the import module `npp`:

| Import | Signature | Meaning |
|---|---|---|
| `log` | `(ptr, len)` | Append a line to the plugin's log |
| `status` | `(ptr, len)` | Set the plugin's field in the status bar |
| `send` | `(target, tlen, payload, plen) -> i32` | Hand a string to the plugin named `target` |
| `msg_len` | `() -> i32` | The message being handled, in bytes |
| `msg_read` | `(offset, ptr, len) -> i32` | Copy the message out; returns the count |
| `msg_from` | `(ptr, len) -> i32` | Copy the sender's name out; empty for a launch argument |
| `text_len` | `() -> i32` | Document length in bytes |
| `text_read` | `(offset, ptr, len) -> i32` | Copy bytes out; returns the count |
| `text_replace` | `(ptr, len) -> i32` | Replace the whole document |
| `text_insert` | `(offset, ptr, len) -> i32` | Insert at an offset |
| `text_replace_range` | `(offset, remove, ptr, len) -> i32` | Replace `remove` bytes at `offset` |
| `caret` | `() -> i32` | The caret's byte offset |
| `set_caret` | `(offset)` | Move the caret |
| `line_count` | `() -> i32` | How many lines the document has |
| `line_start` | `(line) -> i32` | Byte offset of a line's first byte |
| `line_len` | `(line) -> i32` | A line's length, without its terminator |
| `line_of_pos` | `(offset) -> i32` | Which line a byte offset is on |
| `sel_start` | `() -> i32` | The selection's lower byte offset |
| `sel_end` | `() -> i32` | The selection's upper byte offset |
| `set_sel` | `(start, end)` | Select from `start` to `end` |

The two that face the reader are `log` and `status`, and they are different in
kind. A log line is a trace of what the last command did and belongs to that
command. The status field is a state the plugin keeps: it stands in front of the
line and column, in both the window and the terminal, and stays there until the
plugin sends an empty string to give it back. A command that replaces twelve
matches can leave `3 of 12` visible while the reader looks at the lines it
changed, without holding a dialog open or overwriting the editor's own messages.

Four more of them are how plugins talk to each other. `send` hands a string to
the plugin named in it, and answers whether a plugin by that name is installed:
Notepad++'s `NPPM_MSGTOPLUGIN`, and its answer, because a sender that has been
told nobody is listening can do something else with the text. Delivery is not
on the spot: a plugin is in the middle of a command, so what it sends is a
queue, drained once that command returns. A name that is installed but switched
off therefore drops the message, and the editor's log says so rather than the
call failing.

The receiving end exports `npp_message`, which takes no arguments: it asks
`msg_len` how long the message is and copies it into a buffer of its own with
`msg_read`, and asks `msg_from` who sent it. The pointer dance is the same shape
as `text_read` for the same reason -- a plugin's memory is its own, and only the
plugin knows where it can spare the room. A module without the export is not
broken: handling messages is opt-in, and a delivery to it is reported and
skipped. `-pluginMessage=` reaches a plugin the same way, with an empty sender,
which is how a handler tells the user's launch argument from another plugin's
word. A handler's edits are dropped: a message is a notification, and the
document belongs to the command the reader ran.

A chain of plugins answering each other is stopped at eight plugins deep and at
sixty-four messages, because two plugins that answer every message would
otherwise fill the queue until the editor stopped responding. Both limits are
reported in the log rather than enforced silently.

`text_replace`, `text_insert` and `text_replace_range` return zero on success and
non-zero on refusal -- a read-only document, or an offset past the end -- so a
plugin can tell the difference between "done" and "the editor said no" without a
second call. Strings are capped at 256 bytes: a name is a label in a menu, and a
plugin that wants to return a kilobyte of text has misunderstood the interface.

Everything crossing the boundary is a byte offset, because a plugin measures the
UTF-8 it is handed in bytes; the editor counts characters and converts at the
boundary. Line functions take a line index rather than a byte offset, as their
names say, and return bytes again.

Eight of them -- the line and selection calls -- arrived with the commands that
need them. A command worth writing is about a *range* -- surround this
selection, align these lines, convert the width of this run -- and with only
whole-document functions each one has to copy the document in, find its range in
the copy, rebuild the string and push it back, which loses the selection and
leaves a full-document replacement in the undo stack. The list is append-only: a module imports the names it was built against,
and instantiation fails if one is missing, so no name here ever changes meaning.

A plugin gets a scratch copy of the document, the caret and a log rather than
the document itself. The bridge is read back afterwards and the change applied in
one step, which is what makes a plugin's edit a single undo entry instead of a
hundred, and what makes a command that traps halfway through leave the text
untouched.

### Writing a plugin

The supported way to write one is the `nn-plugin` SDK in `plugins/sdk`: `plugin!`
generates the four exports, and `host` is the fifteen imports as typed Rust
functions, so a command is a function from `&str` to `String` plus a decision
about the range it applies to. `plugins/build.sh` builds the workspace for
`wasm32-unknown-unknown` and copies the results into the plugins directory.

Five ship as worked examples: `align` (Align on Equals, on Colon, on Comma),
`halfwidth` (To Half Width, To Full Width), `surround` (quotes, brackets,
parentheses, Select Quoted Text), `json` (Pretty Print, Minify, Validate) and
`xml` (Pretty Print, Linearize, Check Well-Formedness, Escape Entities, Unescape
Entities). They are implementations of the commands described in this reference,
not copies of anyone's source.

The ABI itself is plain WebAssembly with integer imports, so another language
could target it from the tables above. No SDK ships for one, and every plugin in
the tree is Rust, because that is what the editor and its tests are built with.

### Load and unload

Disabling a plugin takes its commands out of the menu and drops its module,
keeping only its name and the file it came from. Enabling reads that file again
and instantiates it; re-reading is deliberate, because a plugin rebuilt while the
editor was open should come back as the new build rather than as the bytes that
were already in memory.

What is persisted is the name. `settings.txt` holds one `plugin <name>` line per
enabled plugin and the names are applied at startup, so the set that is on
survives a restart. The folder is what is installed, the settings file is which
of those are running, and everything else starts off: a `.wasm` that arrived a
minute ago should not be handed the document on trust.

Names rather than paths, because a list of paths breaks when a plugin is rebuilt
and reinstalled. A name that no longer matches a file on disk is ignored rather
than reported as an error, which is what makes deleting a plugin a matter of
deleting its file. "Reload Plugins" re-scans the folder and re-enables by name,
which is also how a `.wasm` copied in by hand is picked up.

A file that has disappeared since it was installed is reported rather than
forgotten: the plugin stays in the list, switched off, and switching it on again
says why it cannot.

Loading and unloading are not menu rows of their own. They were, one
`Load <name>` per disabled plugin and one `Unload <name>` per enabled one, and
the pair made the Plugins dropdown a second, worse copy of the manager: the rows
shifted every time one of them was used, so the row the user was aiming at was
not the row under the pointer, and there were two places to look for the same
state. The manager is the one place now. The dropdown keeps the three rows that
open it and gives the space under them to one submenu per running plugin, which
is where a user who wants a command looks.

### Managing plugins

"Manage Plugins..." opens a list of every plugin in the folder with its state
beside it, `Enabled` or `Disabled`, and a line under the cursor naming the file
the row came from, so two plugins with similar names can be told apart. The
arrows move, Space toggles the row and applies it at once -- the menu behind the
list is rebuilt then, so there is no restart and no reload in between -- and Esc
closes. Everything found is listed, not only what is running, because a manager
that hides the disabled half is a manager for people who have already enabled
them.

"Open Plugins Folder..." opens the directory, and "Import plugin(s)..." in the
Settings menu copies a `.wasm` file into it. Switching a plugin on gives it a
submenu of its own in the Plugins dropdown and puts its commands within reach of
`npp-mcp`; switching it off takes both away again. A file that fails to load is
recorded rather than skipped silently: a plugin whose commands never run is a
bug report waiting to happen, and the log says which file and why.

### Plugins over MCP

A submenu is one door onto a plugin's commands, and it is the one that needs a
window. `npp-mcp` is the other: it serves the plugins this machine has, so those
same commands are reachable from anything that speaks the Model Context
Protocol. It reads the same directory the editor reads and honours the same
`plugin <name>` lines in `settings.txt`: a plugin switched off in the manager is
switched off over the protocol, because a way round a switch is not a feature.

`list_plugins` answers with one row per installed plugin -- its name, its file,
whether it is on, and the commands it offers -- and with the arguments to use
when one of them is runnable. `run_plugin_command` takes `plugin`, `command` and
`text`, runs that command over the text with the interpreter and the host
functions the editor uses, and answers with what the plugin left. Offsets in
`caret` and `selection` are bytes, as everywhere on the plugin side of the
boundary, and a selection may name its ends in either order.

The first content block is the document and nothing else, so a caller that asked
for minified JSON can use the answer as it stands. When the plugin reported
something -- "valid JSON", the line and column of a parse error, a refusal
because the document is read-only -- that goes in a second block, and a command
that only moved the caret or the selection says where it left them: a protocol
client has no caret to look at.

The folder is read again when a call needs something it does not have, so a
plugin switched on since the server started is usable by the next call rather
than by the next process.

## Commands over the API

Every door onto a command -- the menu, the keymap, `npp --call`, the MCP server --
opens onto one table. `nn_core::ops` names the commands whose whole effect is a
function of the text: sort, dedupe, reverse, join and split, trim, case, comment,
tabs and spaces, indent. Thirty-seven of them. The menu row for "Sort Lines
Ascending", the keybinding that does the same thing, `command.run` over the API
and `run_command` over MCP all reach the same function, so a change lands in one
place and cannot be true on one surface and false on another. The two rows whose
menu is a submenu or a prompt -- `sort_lines` with its key and order,
`split_lines` with its delimiter -- are in the table too, named the way a caller
would name them.

A command whose effect depends on where the caret is (`duplicate_line`,
`move_line_up`, `delete_line`) is not in that table: there is no text in, text out
for those. They are reachable in a window, through `command.run`.

### Without a window

`run_command` over MCP runs one command over a string or over a file and answers
with the result. It needs no window, no display and no session bus, so it works in
a container, over ssh, and in a client that has never started the editor.

```
{"command": "sort_asc", "text": "c\na\nb\n"}           -> "a\nb\nc\n"
{"command": "tabs_to_spaces", "path": "a.rs", "write": true}
```

`path` without `write` reads the file and changes nothing, which is what a caller
checking a result wants; `write` puts the result back. `text` and `path` are
alternatives, not a pair. The options a command reads are the ones `list_commands`
names beside it: `sort_key`, `sort_order`, `case_sensitive`, `width`, `delimiter`,
`prefix`, `block_open`, `block_close`, `seed`.

### In the window

`npp --call '<json>'` hands one call to the editor that is already running and
prints its answer as one JSON object on stdout. Nothing opens and nothing takes
the focus: the process is a client, not a launch.

```
npp --call '{"method":"document.list"}'
npp --call '{"method":"command.run","command":"sort_asc","whole_document":true}'
```

`-C` and `--call=...` are the same switch. The methods:

- `app.status` -- the version, how many documents are open, which one is active.
- `document.list` -- every open document in tab order: its path, its language,
  whether it has unsaved changes, and which one is active.
- `document.get` -- one document's text, caret, selection, line ending and size.
  `path` names one, leaving it out means the active tab, and `range` asks for a
  span of characters instead of the whole.
- `document.set` -- replaces a document's text, or a `range` of it, and answers
  with the path and the new size.
- `document.save` -- writes it to the file it came from.
- `command.run` -- runs any command in the menu, by its action name.
- `help` -- the list above, from the binary itself.

A failed call answers `{"error": {"code": ..., "message": ...}}` and exits 0: the
call reached the editor and was refused, which is an answer. A call that finds no
editor exits 1 and says why on stderr.

`command.run` runs the command the way the menu does -- over the selection, or
over the line the caret is on -- because that is what makes one name mean the same
thing everywhere. A caller that means a block says so: `whole_document` selects
everything first, and `range` takes `[start, end]` in characters. They are
alternatives; sending both is refused rather than guessed at. Without either,
`sort_asc` on a document with no selection sorts the one line the caret is on,
which is worth reading twice before wondering why nothing changed.

A document whose text a call replaces is coloured again before the next frame,
from the top of what the reader can see. `document.set` and a `whole_document`
command throw away every style and every lexer state the page had, so the tab
forgets the range it had coloured and the frame asks for it again. A page further
down the file is coloured when it is scrolled to, which is the rule every page
follows: a 13 MB file is never coloured whole to show one screenful.

The answer is thin -- a path, a character count, or the text when `return_text`
asks for it -- because a caller that knows what it sent rarely needs it echoed.

A call is answered by the window's own event loop, not by the process that
connected: the client queues the request over D-Bus, the window runs it between
frames, and the client collects the answer with a second call. A blocking method
would stall the message loop that has to deliver its own reply. The client asks
every 5 ms and gives up after 5 s.

### Over HTTP

`--rest` serves the same call table over HTTP on `127.0.0.1`, for a client that
would rather fetch a URL than speak JSON-RPC on a pipe or find a session bus. The
port is `8085` unless `--rest=PORT` says otherwise, and the `rest_port` key sets
the default for a launch that names none.

| Method and path | Call | Reads |
|---|---|---|
| `GET /` | -- | the route list, as JSON |
| `GET /help` | `app.help` | -- |
| `GET /status` | `app.status` | -- |
| `GET /documents` | `document.list` | -- |
| `GET /document` | `document.get` | `path`, `range` |
| `PUT /document` | `document.set` | `path`, `range`; body is the new text |
| `POST /document/save` | `document.save` | `path` |
| `POST /command/<name>` | `command.run` | `return_text`, `whole_document`, `range` |

```sh
curl -s http://127.0.0.1:8085/status
curl -s -X PUT --data-binary @notes.txt http://127.0.0.1:8085/document
curl -s -X POST 'http://127.0.0.1:8085/command/sort_asc?whole_document=1'
```

`path` names a document and leaving it out means the active tab, exactly as in
`--call`. `range` is `start-end`, half-open character offsets, the same pair the
JSON spelling takes. A `PUT` body is the document's new text; with
`Content-Type: application/json` it is `{"text": ..., "range": [start, end]}`
instead, which is how a caller sends a span without percent-encoding it into a
query.

A route does not validate anything. It builds the request object a `--call` user
would have typed and hands it to the same parser, so the one rule about whether
`whole_document` and `range` can travel together is stated once, in the place that
already had tests for it, and the REST face cannot answer a request the other two
faces would refuse. What HTTP adds is the status line: `200` when the call
answered, `400` for a malformed request, `404` for a path or a document that is
not there, `405` with an `Allow` header for the wrong verb, `500` for a call that
failed, `503` when no window answered in 5 s. The body is always the `error`
object `--call` answers with, so a client parses one thing.

`--rest` is the switch for one launch. The listener can also be described in
`api.yaml` or `api.json` in the configuration directory, which is what a machine
that runs a harness wants: the file is written once and every launch of the editor
serves the API without a wrapper script.

```yaml
# ~/.config/npp/api.yaml
rest:
  enabled: true
  port: 8085
  token: "a long random string"
  read_only: false
```

```json
{"rest": {"enabled": true, "port": 8085, "read_only": true}}
```

| Key | Values | Default |
|---|---|---|
| `enabled` | `true`, `false` | off unless `--rest` says otherwise |
| `port` | 1 to 65535 | the `rest_port` setting, then 8085 |
| `token` | a string; empty means no check | none |
| `read_only` | `true`, `false` | `false` |

The keys may sit inside a `rest:` section or at the top of a file that holds
nothing else, and the nested spelling wins when a file has both. YAML is read as
the subset a configuration needs -- `key: value`, one level of nesting, `#`
comments, quoted or bare values -- and a list or a second level is refused with the
line number rather than half-read; JSON is read as JSON, nesting and all. The two
file names are looked for in that order, so `api.yaml` wins and the ignored
`api.json` is named on stderr rather than silently skipped.

What beats what is specificity. `--rest=PORT` wins over the file, the file wins
over `settings.txt`, and `NPP_REST_TOKEN` wins over the file for the token, because
a secret is better in the environment than on disk. A configuration file that
exists and does not load stops the launch with the file name, the line and the
reason: a typo in `port` must not turn into a listener somewhere unexpected, and a
typo in `token` must never turn into a listener with no token at all. A token in a
file other users can read is served, and warned about on the same startup line.

`read_only: true` turns the API into a reader: `document.set`, `document.save` and
`command.run` answer `403` with the code `read_only`, and everything that only
reads keeps working. It is the setting for a dashboard or a monitor that should be
able to see the editor's state without being able to change it.

The listener is loopback and nothing else. A request that carries an `Origin`
header is refused with `403`, because no shell tool sends one and every browser
does: that single rule is what stops a page on another site from replacing the
text in an open window and saving it. `NPP_REST_TOKEN` in the environment of the
launch adds a bearer check (`Authorization: Bearer <token>`), and so does `token`
in the configuration file for the case where the file is the only thing that can
carry it. Neither goes into `settings.txt`: that file is a record of preferences
and a secret is not a preference. Eight requests may be
in flight at once and a body may be 32 MiB; past either, the answer is `413` or
`503` rather than a thread or an allocation per connection.

### Over MCP

`live_call` takes the call itself -- `method` and whatever that method reads --
and forwards it to `npp`, so it answers with exactly what a shell would see. It is
the way to do something that needs the window: work on the selection, save the tab
someone has open, reach `duplicate_line` and its neighbours. It needs an editor to
talk to: `NPP_BIN` first, then a sibling of `npp-mcp`, then PATH.

The two tools are chosen by what the work touches. Text that only needs
transforming goes to `run_command`: no window, no focus, no session. Work that has
to happen in the window someone is looking at goes to `live_call`. `get_command`
says which command needs the window and which does not, and it answers to both
vocabularies: `upper_case` comes back with its shortcut and its menu path because
the keymap binds it, and `sort_asc` comes back with the options it reads and no
menu path because its row is one of fourteen behind a submenu.

## The MCP Server

`npp-mcp` serves this document over the Model Context Protocol. It is a separate
crate with no dependency on the window, so it builds and runs on a machine that
has never started the editor: the markdown is embedded into the binary at build
time and cut into sections at startup, and every answer about a feature, a menu
row or a default key comes from that one file. An answer therefore cannot
disagree with the PDF built from the same markdown, which is why the headings are
stable and every menu row appears here literally.

```sh
cargo build --release -p nn-mcp      # writes target/release/npp-mcp
target/release/npp-mcp               # reads stdin, writes stdout
```

It takes no arguments: a client starts it and talks over a pipe. Everything that
is not protocol goes to stderr, including the startup line, so stdout carries the
protocol and nothing else.

### The protocol

JSON-RPC 2.0, one object per line, in both directions -- no headers, no length
prefixes, no framing beyond the newline. The revision is `2024-11-05`. The server
answers `initialize`, `ping`, `notifications/initialized`, `tools/list`,
`tools/call`, `resources/list`, `resources/read` and `prompts/list`; it publishes
no prompts. A notification is never answered, not even when its method is
unknown, because a line the client is not waiting for is a protocol error of its
own. Unknown methods get `-32601`, mismatched params `-32602`, a line that is not
JSON `-32700`, and a resource URI that names nothing `-32002`. A tool that fails
is not a protocol error: the call succeeds with `"isError": true` and a text
block saying what went wrong.

### Tools

| Tool | Arguments | Returns |
|---|---|---|
| `search_features` | `query`, optional `limit` (1-50, default 10) | the matching sections, best match first, with headings, URIs and a line of context |
| `get_section` | `section`: a heading or a slug | that section as markdown, plus its resource URI |
| `list_sections` | none | the table of contents |
| `list_shortcuts` | none | all 74 default key bindings with their commands and action names |
| `get_command` | `name`: a menu label, an action name, or a `run_command` name | the shortcut, the action, the menu path, the section that documents it, and whether it runs with no window |
| `list_plugins` | none | every installed plugin: its name, its file, whether it is on, and its commands |
| `run_plugin_command` | `plugin`, `command`, `text`, optional `caret`, `selection` | what the plugin made of the text, plus its log when it wrote one |
| `run_command` | `command`, `text` or `path`, optional `write` and the command's options | the text after the command ran, or a note that the file was written; no window involved |
| `live_call` | the API call itself | the editor's answer as JSON, from the window that is already open |
| `list_commands` | none | the 37 commands that work on text with no window, with the options each reads |

Search ranks a heading that is the query above a heading that contains it, above
a heading with one of its words, above a mention in the body; whole words beat
fragments, so "bin" does not pull in every page that says "bindable". Search
finds sections in all three front-ends' documentation because it is one document
-- this one.

`run_command` is the headless half: text in, text out, no display and no session
bus, so it works in a container or over ssh. `live_call` is the other half: it
forwards to `npp --call` and prints what the window answered, which is how a
client reaches the caret, the selection and the open tabs. It looks for the
editor in `NPP_BIN`, then beside `npp-mcp`, then on `PATH`.

The server also runs the editor's WebAssembly plugins, from the same folder and
the same `settings.txt` lines: a plugin switched off in the manager is switched
off here, and one that is on is on in both places.

### Resources

Every section is a resource, addressed by its slug -- and the slug rule is the
PDF's anchor rule, so a URI here and a link in the PDF name the same section.

```
nekopp://features                 the index: every section with its URI
nekopp://features/the-terminal    this document's chapter on the terminal
nekopp://features/folding         the Folding chapter
nekopp://features/plugins         the Plugins menu
nekopp://features/plugins-1       the Plugins chapter (the second heading with that name)
```

### Registering it with a client

Any client that speaks MCP over stdio can run it. Claude Desktop reads
`claude_desktop_config.json`:

```json
{
  "mcpServers": {
    "nekopp": {
      "command": "/opt/DEV/nn/target/release/npp-mcp",
      "args": []
    }
  }
}
```

VS Code reads `.vscode/mcp.json` with a `servers` object instead of `mcpServers`.
The Vibe CLI reads `[[mcp_servers]]` entries, in `~/.vibe/config.toml` for every
project or in a trusted project's `.vibe/config.toml`, and writes one itself:

```sh
vibe mcp add nekopp --transport stdio --command /opt/DEV/nn/target/release/npp-mcp
```

### A session

Five lines in, four lines out: the `notifications/initialized` line is a
notification and is not answered. The startup line on stderr counts the sections,
the shortcuts and the plugins this machine has, so it differs from one
installation to the next.

```sh
printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"shell","version":"1"}}}' \
  '{"jsonrpc":"2.0","method":"notifications/initialized"}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"search_features","arguments":{"query":"brace","limit":2}}}' \
  | target/release/npp-mcp
```

## Localisation

Twenty-three localisations ship compiled into the binary: Chinese (simplified and
traditional), Czech, Danish, Dutch, Finnish, French, German, Greek, Hebrew,
Italian, Japanese, Korean, Norwegian, Polish, Portuguese (Brazil and Portugal),
Romanian, Russian, Spanish, Swedish, Turkish and Ukrainian.

A file in the `localization` directory still wins over the bundled one of the
same name. That is what makes a translation editable: copy `german.xml` out, fix
a label, and the fix is picked up without recompiling.

### The file format

Notepad++'s own localisations stopped being readable at version 8: they key on a
`menuId` attribute, and the ids they use are not the labels the editor draws.
Reading them would need a table mapping several hundred ids to English text.

Neko++ reads two schemas instead. A file whose `id` is a number is a Notepad++
file, and it is paired with `english.xml`: reading both gives `"New" ->
"Nouveau"` without a single hard-coded id. That is why a Notepad++ localisation
needs its English counterpart present. A file whose `id` is a word is a direct
mapping -- `<Item id="new" name="Nouveau"/>` translates the action named `new` --
which needs no pair, no id table, and survives a menu item being renamed in
English.

```xml
<NotepadPlus>
  <Native-Langue name="French" filename="french.xml">
    <Menu>
      <Item id="new" name="Nouveau"/>
      <Item id="open" name="Ouvrir..."/>
    </Menu>
  </Native-Langue>
</NotepadPlus>
```

### What is translated

Every menu label, every toolbar tooltip, every dialog row, every status message
with a fixed word in it, and the panel titles. Words that are the same in every
language are not translated: palette names, programming-language names and the
single-character submenu letters are proper nouns, and the case-conversion rows
are samples of the effect rather than words. A completeness test walks the menu
and the toolbar and fails when a translatable label has no entry, so a new
feature cannot quietly ship in English only.

Plugin names and the commands under them are the plugin's own words and are
never translated: the editor has no catalog for a vocabulary it did not write,
and a plugin called "JSON" would be surprised to find itself renamed. Those rows
are marked literal when the menu is built, so the completeness test walks past
them rather than asking the catalogs for an entry that cannot exist.

### Choosing a language

Preferences > Language cycles the bundled files and any file found in the
localization directory. The choice is stored as a file name rather than a path: a
stored absolute path would break the moment the configuration moves. A file that
cannot be parsed leaves the editor in English rather than in a half-translated
state.

## Accessibility

A screen reader on Linux talks AT-SPI over D-Bus. `accesskit_unix` speaks that
protocol; the editor's job is to say *what* is on screen, and
`accesskit_winit`'s job is to deliver it.

The tree is built from a snapshot rather than from the live widgets. Every widget
would otherwise need a font system, a theme and a window to be described, and the
tree is the one thing a screen reader user cannot check by looking. Flattening
the widgets into plain strings and indices makes the whole shape of the tree, the
node ids and the action mapping a pure function that can be tested without a
display.

The tree exposes the window, the menu bar and its menus and items, the tab list
with the selected tab, the multiline text input with its value, selection and
caret, and the status bar. Activating a menu item from the tree runs the same
action a click does, because the tree is built from the same row list the menu
draws. A submenu is described as a submenu rather than as a command that does
nothing.

## Keyboard Shortcuts

Every command the menu can invoke is reachable from the keyboard, and the chord
for each lives in one table rather than in a `match` arm. The menu reads its
shortcut column from the same table, so a rebinding cannot leave the menu lying
about what a key does.

Seventy-four chords are bound by default. The table below is the whole default
keymap, in the order the table lists it -- which is menu order, not alphabetical,
because a list that groups the file commands and then the edit commands is easier
to scan than one that starts with `Ctrl+A`.

| Shortcut | Command | Action name |
|---|---|---|
| `Ctrl+N` | New | `new` |
| `Ctrl+O` | Open... | `open` |
| `Ctrl+S` | Save | `save` |
| `Ctrl+Shift+S` | Save As... | `save_as` |
| `Ctrl+W` | Close | `close_tab` |
| `Ctrl+Shift+Q` | Exit | `exit` |
| `Ctrl+Z` | Undo | `undo` |
| `Ctrl+Y` | Redo | `redo` |
| `Ctrl+X` | Cut | `cut` |
| `Ctrl+C` | Copy | `copy` |
| `Ctrl+V` | Paste | `paste` |
| `Ctrl+A` | Select All | `select_all` |
| `Ctrl+Space` | Word Completion | `complete_word` |
| `Ctrl+Shift+Space` | Function Completion | `complete_function` |
| `Ctrl+Shift+Alt+Space` | Function Parameters Hint | `param_hint` |
| `Ctrl+Alt+Space` | Path Completion | `complete_path` |
| `Ctrl+F` | Find... | `find` |
| `Ctrl+H` | Replace... | `replace` |
| `F3` | Find Next | `find_next` |
| `Shift+F3` | Find Previous | `find_prev` |
| `Ctrl+Shift+F` | Find in Files... | `find_in_files` |
| `Ctrl+G` | Go to... | `goto_line` |
| `Ctrl+F2` | Toggle Bookmark | `toggle_bookmark` |
| `F2` | Next Bookmark | `next_bookmark` |
| `Shift+F2` | Previous Bookmark | `prev_bookmark` |
| `Ctrl+Alt+F` | Toggle Fold on Current Line | `fold_toggle` |
| `Ctrl+Alt+A` | Fold All | `fold_all` |
| `Ctrl+Alt+Shift+F` | Unfold All | `unfold_all` |
| `Ctrl++` | Zoom In (Ctrl+Mouse Wheel Up) | `zoom_in` |
| `Ctrl+-` | Zoom Out (Ctrl+Mouse Wheel Down) | `zoom_out` |
| `Ctrl+0` | Restore Default Zoom | `zoom_reset` |
| `Ctrl+Alt+M` | Document Map | `toggle_minimap` |
| `Ctrl+Alt+L` | Function List | `toggle_function_list` |
| `Ctrl+Alt+W` | Word wrap | `toggle_wrap` |
| `Ctrl+Alt+T` | Toggle Theme | `toggle_theme` |
| `Ctrl+,` | Preferences... | `preferences` |
| `F5` | Run... | `run` |
| `Ctrl+Shift+R` | Start Recording | `toggle_recording` |
| `Ctrl+Shift+P` | Playback | `play_macro` |
| `Ctrl+Shift+U` | UPPERCASE | `upper_case` |
| `Ctrl+U` | lowercase | `lower_case` |
| `Ctrl+Q` | Toggle Single Line Comment | `toggle_comment` |
| `Ctrl+D` | Duplicate Current Line | `duplicate_line` |
| `Ctrl+Shift+Up` | Move Up Current Line | `move_line_up` |
| `Ctrl+Shift+Down` | Move Down Current Line | `move_line_down` |
| `Ctrl+Tab` | Document Peeker | `document_peeker` |
| `Ctrl+PageDown` | Next Tab | `next_tab` |
| `Ctrl+PageUp` | Previous Tab | `prev_tab` |
| `Ctrl+Alt+S` | Save All | `save_all` |
| `Ctrl+P` | Print... | `print` |
| `Ctrl+Alt+Shift+P` | Print Now | `print_now` |
| `Ctrl+Shift+W` | Close All | `close_all` |
| `Ctrl+Alt+R` | Reload from Disk | `reload` |
| `Ctrl+L` | Delete Current Line | `delete_line` |
| `Ctrl+Shift+L` | Select Current Line | `select_line` |
| `Ctrl+]` | Increase Line Indent | `indent` |
| `Ctrl+[` | Decrease Line Indent | `unindent` |
| `Ctrl+Alt+D` | Insert Date Time | `insert_datetime` |
| `Ctrl+Alt+Up` | Add Caret Above | `add_caret_above` |
| `Ctrl+Alt+Down` | Add Caret Below | `add_caret_below` |
| `F11` | Toggle Full Screen Mode | `full_screen` |
| `F12` | Distraction Free Mode | `distraction_free` |
| `Ctrl+Alt+B` | Cycle Tab Layout | `tab_layout` |
| `Ctrl+Alt+H` | Change History Panel | `change_history` |
| `Ctrl+Alt+C` | Character Panel | `char_panel` |
| `Ctrl+Alt+K` | Playground | `playground` |
| `Ctrl+Alt+I` | Incremental Search | `incremental_search` |
| `Ctrl+Shift+M` | Mark All | `mark_all` |
| `Ctrl+B` | Go to Matching Brace | `goto_brace` |
| `Ctrl+Alt+Shift+V` | Split Vertically | `split_vertical` |
| `Ctrl+Alt+Shift+H` | Split Horizontally | `split_horizontal` |
| `Ctrl+Alt+Shift+U` | Remove the Split | `unsplit` |
| `Ctrl+Alt+Shift+Right` | Move to Other View | `move_to_other_view` |
| `Ctrl+Alt+Shift+Left` | Clone to Other View | `clone_to_other_view` |

### Rebinding

"Settings > Shortcut Mapper > Open Shortcut Mapper..." lists every bindable
command with its chord. Pressing Enter on a row puts it into capture, and the next
chord that arrives is bound to that row, whatever it is. Capture is a mode rather
than a field, because that is the only way to bind a chord the dialog would
otherwise swallow: `Ctrl+N` has to be capturable while the dialog is open, and it
is also the chord that would open a new tab.

A chord means one thing. Binding a chord that is already taken removes it from
the previous command, so the keymap cannot contain a chord with two meanings and
the editor cannot have a command that fires or does not fire depending on the
order of a linear scan.

Both front-ends show the same list: the window as a dialog and the terminal as a
box of cells, with the same commands in the same order and the same rules. The
terminal offers only the chords it can send -- a control letter, `Ctrl+Space`,
the paging pair and the function keys -- because a printable key belongs to the
document, and a binding on one would be a key that never fires.

Motions, typing and the modal widgets are deliberately not bindable. They are not
commands with a name, and a user who rebinds `Ctrl+D` should not lose
`Ctrl+Left`.

### The keymap file

The keymap is stored in `settings.txt` as one line per binding:

```
key new Ctrl+N
key find Ctrl+F
key move_to_other_view Ctrl+Alt+Shift+Right
```

The left-hand side is the command's stable name -- the same word the settings file
has used since the first version, derived from the enum by hand rather than from
its `Debug` output, because a user's `key` lines have to keep meaning the same
thing across versions. A line naming a command this build does not know is
reported and skipped, so a file written by a newer version still loads the rest.

### Notepad++ interoperability

"Import Notepad++ Config..." reads a Notepad++ installation's `config.xml` for
the theme and the default font, and its `shortcuts.xml` for the shortcuts the
user changed from the defaults. Both are XML, and this crate has no XML parser --
but the subset needed is a handful of elements with quoted attributes, so the
reader is a scanner rather than a parser. It never fails: a file it cannot make
sense of imports nothing, and a file that is not there is not an error.

The import is deliberately partial. Notepad++ has commands this editor does not
and settings with no counterpart here; those are counted and reported rather than
guessed at. "Export Shortcuts..." goes the other way and is partial for the same
reason, and "Validate shortcuts.xml" is what makes the round trip trustworthy: it
reads a file written by either program and lists the rows the other one would not
understand.

The Run menu travels too, in the section Notepad++ keeps it in. Each saved
command becomes a `<Command>` element under `<UserDefinedCommands>`, with its
chord on the element and its command line as the element's text, which is the
shape Notepad++'s own dialog writes and the shape its reader looks for; reading
the file back brings those rows into the Run menu with their chords, and a
command already saved is not added twice, so importing the same installation
again is not two of everything. What the file cannot carry is the "save the
document first" flag: Notepad++ keeps no such thing, so a command read from a
file saves first, which is this editor's default and the failure worth avoiding.

The element spelling is the one thing worth knowing about the internal commands,
because getting it wrong costs nothing visible. A menu command is `<Shortcut
id="41005" ...>` under `<InternalCommands>`; a `<ScintKey menuCmdID="...">` is a
Scintilla message and belongs under `<ScintillaKeys>`, and Notepad++ skips one
found in the wrong place without a word. This editor wrote the second spelling
until the source was read, which made an export that looked right and imported as
nothing. Both spellings are accepted on the way in, so a file written by the older
build still reads.

## Configuration Files

Everything the editor remembers is a text file with a keyword and a value per
line, because a settings file is small, read once at startup, and worth being
able to fix in an editor when it goes wrong.

### settings.txt

| Keyword | Values | Default |
|---|---|---|
| `theme` | `system`, `light`, `dark` or a palette key | `system` |
| `font_size` | pixels | `15` |
| `ui_scale` | furniture scale, `0` follows the display | `0` |
| `tab_width` | columns | `4` |
| `wrap` | `on`, `off` | `off` |
| `minimap` | `on`, `off` | `on` |
| `toolbar` | `on`, `off` | `on` |
| `function_list` | `on`, `off` | `off` |
| `volatile_find` | `on`, `off` | `on` |
| `find_case` | `on`, `off`: the bar tells case apart | `off` |
| `find_word` | `on`, `off`: whole words only | `off` |
| `find_mode` | `normal`, `extended`, `regex` | `normal` |
| `find_wrap` | `on`, `off`: a search past the end continues at the start | `on` |
| `style <slot> #RRGGBB` | one line per overridden style slot | none |
| `run <command>` | one line per saved Run command | none |
| `macro <steps>` | one line per saved macro, steps separated by `;` | none |
| `tab_layout` | `horizontal`, `multiline`, `vertical` | `horizontal` |
| `backup` | `none`, `simple`, `verbose` | `none` |
| `backup_dir` | an absolute path, written only when one is set | none |
| `backup_keep` | count | `10` |
| `autosave_seconds` | seconds, `0` is off | `7` |
| `datetime_format` | a `strftime` pattern | `%Y-%m-%d %H:%M:%S` |
| `search_engine` | URL template with `$(CURRENT_WORD)` | DuckDuckGo |
| `zoom_sync` | `on`, `off` | `off` |
| `sync_scroll_v` | `on`, `off` | `off` |
| `sync_scroll_h` | `on`, `off` | `off` |
| `theme_path` | path to an imported `stylers.xml`, or to one picked from the themes folder | none |
| `rest` | `on`, `off`: start the REST listener with the window | `off` |
| `rest_port` | the port `--rest` takes when it names none | `8085` |
| `file_dialog` | `portal`, `builtin` | `portal` |
| `new_eol` | `lf`, `crlf`, `cr`: line endings a new document is written with | `lf` |
| `new_encoding` | an encoding name or code page, as the Encoding menu lists it | `utf8` |
| `new_language` | a language name, `-` for none | none |
| `print_paper` | `a4`, `a5`, `letter`, `legal`, `tabloid` | `a4` |
| `print_landscape` | `on`, `off` | `off` |
| `print_line_numbers` | `on`, `off` | `off` |
| `print_header` | three tab-separated zones | empty |
| `print_footer` | three tab-separated zones | `$(PAGE)` |
| `language` | a file name in `localization/` | English |
| `plugin <name>` | one line per enabled plugin | none |
| `key <command> <chord>` | one line per binding | the default keymap |

Unknown keywords are ignored rather than rejected, so a file written by a newer
version still loads and an older version still starts. A malformed value falls
back to the default for that row alone.

### session.txt

```
recent /home/user/src/main.rs
tab4 41 9 0 none - 38 0 12,40 7 /home/user/src/main.rs
active 0
```

Paths come last on their line so a path containing spaces needs no quoting. A
tab's numbers are the caret's line and column, zero-based, then its pinned state
as `0` or `1` and its colour by name. After those come the view: the line at the
top of the screen, the first column on it, the collapsed lines and the bookmarked
ones, the two lists comma-separated with `-` for none. A list a reader cannot
make sense of costs the folds and not the tab, because the path after it cannot
be reconstructed from anything else.

The three older forms are still read: `tab 41 9 /home/user/src/main.rs` from
before tabs could be pinned or painted, `tab2` with the pin and the colour, and
`tab3` with the language. Each leaves the view at the top with nothing folded
and nothing bookmarked, which is exactly what those sessions said.

A `tab5` line adds one field in front of the path: `1` when the document was
wrapped and `0` when it was not. A document switched by hand then comes back the
way it was left rather than the way the `Word Wrap: New Documents` preference
says, and a line that omits the field is a document the preference decides for.

### projects.txt

Three project slots, each with a name and a list of roots. Written with the
settings, read at startup, and created empty so the first project panel has a
place to put its first root.

### The plugin directory

One `.wasm` file per plugin, plus an `OFL.txt`-style licence beside anything the
plugin's author ships. A file that fails to load is logged to stderr, because a
plugin that does not appear in the menu has to be explicable.

## Unicode and Script Support

Text is Unicode throughout: the rope stores `char`s, the caret is a character
index, and every boundary is a character boundary rather than a byte offset. The
editor does not have a "Unicode mode"; there is no other mode.

Shaping is per line and chooses between a basic shaper and an advanced one. The
basic shaper picks the one font the attributes name and draws a box for every
glyph that font does not have; the advanced shaper runs the shaping engine, which
is what makes Arabic join, Hebrew read right to left, and Devanagari cluster. A
line is shaped the cheap way when its text is plain left-to-right Latin and the
expensive way otherwise, so the common case pays nothing for the rare one.

Font fallback is per glyph, which is what lets one line mix Latin, Greek,
Cyrillic, Hebrew, Arabic and CJK without a font choice from the user. One script
is shipped with the program: Korean. The one face on a typical Linux machine that
claims any Hangul at all claims U+AC00 and nothing beside it, so every Korean menu
label, tab title and status message drew as a row of boxes. The program therefore
carries `NekoHangul-Regular.ttf`, a subset of NanumGothic holding all 11172
syllables of U+AC00-U+D7A3, both jamo blocks, Latin-1 and general punctuation --
1.3 MB of the original 2 MB. NanumGothic is under the SIL Open Font License 1.1,
and because the licence reserves the name and a subset counts as a modified
version, the face is renamed "Neko Hangul". It is registered before the font
system is built, because fallback lists are computed from the faces present at
construction.

### Sample text

The paragraph below is drawn in this document with the same fallback principle:
the body font carries Latin, Greek and Cyrillic, DejaVu carries Hebrew and Arabic,
and Droid Sans Fallback carries CJK and Hangul. If the glyphs are boxes, the
font is missing; if they are letters, the fallback chain found them.

> Greek: Ξεσκεπάζω την ψυχοφθόρα βδελυγμία.
> Cyrillic: Съешь же ещё этих мягких французских булок, да выпей чаю.
> Hebrew: דג סקרן שט בים מאוכזב ולפתע מצא חברה.
> Arabic: نص حكيم له سر قاطع وذو شأن عظيم مكتوب على ثوب أخضر ومغلف بجلد أزرق.
> Korean: 다람쥐 헌 쳇바퀴에 타고파.
> Japanese: いろはにほへと ちりぬるを わかよたれそ つねならむ.
> Chinese: 视之不见，听之不闻，搏之不得.

### Right-to-left text

Hebrew and Arabic are shaped and drawn right to left, and the glyphs are placed
correctly. The caret, however, is positioned as `column * char_width`, which is
only true for a left-to-right run. On a right-to-left line the caret therefore
sits on the wrong side of the character it is between.

That is why "Text Direction RTL" and "Text Direction LTR" are absent from the
View menu. Notepad++ has both rows; this build does not, because a row that
appears to work and does not is worse than a row that is not there. The text
renders; the caret arithmetic has not been taught about bidirectional runs yet.
This is the largest known gap in the editor and it is stated here rather than
buried.

### Normalisation

Text is stored exactly as it arrives. No Unicode normalisation is applied on load
or on save, because an editor that silently rewrites composed characters changes
files it was asked to display; a document with `e` plus a combining acute stays
two code points.

Decoding is lossy by design. A byte sequence that is not valid UTF-8 in the
declared encoding becomes U+FFFD rather than an error, because a mostly-readable
file that opens is worth more than a refusal to open it. The consequence is
stated plainly: saving such a document writes the replacement characters back,
so a file with a corrupt stretch should be inspected rather than edited. There is
no read-only guard for this case; the editor tells you the encoding in the status
bar and leaves the judgement to you.

## Deliberate Omissions

An editor that silently lacks a row is harder to trust than one that says why.
These are Notepad++ features this build does not have, and the reason.

Two rows here had drifted from the tree by the time anyone read them again: the
matcher had learned to cross a line break and the replacement had learned to
expand a group, and the table still denied both. Nothing failed, because prose
does not compile. So an absence claimed below is worth checking against the code
whenever this chapter is touched: `git grep` for the row's own words is enough,
and a row that surprises the reader with its own confidence is the one to check
first.

| Not there | Why |
|---|---|
| A Shortcut Mapper *dialog* with Import and Export buttons | There is no such dialog. The two operations are rows under Settings > Shortcut Mapper, one level down, and they are the same two operations in the same place. |
| Plugin Admin | There is no plugin repository. Plugins are files a user copies in, and "Manage Plugins..." lists what was found and switches each one on or off. |
| A macro editor | A macro is recorded, replayed and saved as a command. Editing one by hand is editing a settings file. |
| Spell checking | It needs a dictionary per language and a hunspell-compatible reader, and neither is vendored. |
| A terminal inside the editor | The editor opens a terminal in the document's directory instead, which is what the row is for. |
| Scintilla's C plugin ABI | Plugins are WebAssembly. The reason is in "Plugins": a DLL has the run of the address space, and a bad one takes the editor down with it. |
| Session *sets* with named workspaces | One session file plus "Save Session..." covers the same ground without a second list to maintain. |
| A conditional replacement, `(?1yes:no)` | Every group and escape the Find dialog offers is read: `$1..$9`, `\1..\9`, `${name}`, `\n \t \r \\`, `\U \L \E \u \l`. The conditional is the one that is missing, because it needs a syntax for asking a question about a group and then two answers to it. |
| Paste RTF Content | Rich text would need a reader for `text/rtf` and a raw MIME target that the clipboard library has no call for, and nothing on Linux sends the format. A table copied out of a word processor arrives as its words, which is what the plain-text paste gives anyway. |

Everything else in Notepad++'s menu tree that this document lists is
implemented. If a row is in the menu and this document describes it, it does
something; the rows that do nothing are the ones listed above, and they are not
in the menu.

## About and Credits

Neko++ is a Rust workspace of two crates and one binary. The product name is
Neko++; the program is `npp`; the crate is `nn-app`. `nn` names the workspace and
`npp` names the program, so the two cannot drift apart by accident.

The editor is built on `winit`, `wgpu`, `cosmic-text`, `glyphon`, `ropey`,
`regex`, `accesskit`, `zbus` and the `serde` family. Four things are written out
rather than pulled in, and each has a reason in its module: the MD5/SHA family
(the four hashes are short and a dependency would be larger), the WebAssembly
interpreter (no runtime is vendored, and the sandbox limits should be ours), the
PDF writer (CUPS wants PDF and a full PDF crate is a large dependency for one
page layout), and the XML scanner (the subset Notepad++ writes is a handful of
tags with quoted attributes).

The Korean font is NanumGothic, subset and renamed, under the SIL Open Font
License 1.1; the licence is kept beside the font in `assets/OFL.txt`.

The source is under the GNU General Public License version 3, and the terms are
applied the way the Free Software Foundation describes: the unmodified text is
`LICENSE` at the top of the tree, and every source file in `crates/`, `plugins/`,
`packaging/`, `debian/` and `docs/` opens with the copyright line and the
permission notice, in the comment syntax of its language. The version is 3, not
"or later", which is what `license = "GPL-3.0-only"` in `Cargo.toml` says and what
`debian/copyright` says, so the three cannot drift apart. It is a workalike
written from scratch and contains no code from Notepad++ or Scintilla.

The About box carries the notice an interactive program is asked to show: the
copyright, the licence by name and version, and the sentence that there is no
warranty, in the box rather than in a terminal a window does not have. It also
names the version, and -- when the window is drawn by a software rasterizer such
as `llvmpipe` -- the adapter's name and a line saying that the frame rate is the
encoder's and not the program's, in the twenty-three complete languages like
every other label. Its one interactive element is the LinkedIn address, drawn in
the theme's link colour and opened with the desktop's handler; the licence itself
is a row in the Help menu, one click away from the paragraph that explains it.
