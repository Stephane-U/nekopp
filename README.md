# Neko++

A GPU-rendered text editor in the shape of Notepad++, written in Rust. The
binary is `npp`.

It opens text files, edits them and puts them back on disk, with Notepad++'s
menus, shortcuts and file formats, because those are what a person switching
editors has to relearn. The engine underneath is new: a rope document, an
incremental lexer, a WebAssembly plugin interpreter, and a renderer that draws
the page with `wgpu`. It shares no code with Notepad++ or Scintilla.

Version 0.17.4. Linux.

## Screenshots

![A Rust file of the editor's own source](docs/shots/rust.png)

`crates/nn-app/src/main.rs` in Tokyo Night: the tab strip, the fold markers in
the gutter, doc comments in grey, the minimap down the right.

![A JSON settings file](docs/shots/json.png)

A settings file of the shape the app writes, in Gruvbox Dark. The JSON lexer
tells keys, strings and numbers apart.

![Find, floating over the text](docs/shots/find-floating.png)

`Ctrl+F` with Floating Search on: Notepad++'s panel, its buttons and its
transparency slider, floating over the text. Dracula.

![Find, docked at the bottom](docs/shots/find-docked.png)

The same search with Floating Search off: the bar docks at the bottom, option
row and count of matches -- 1 of 214 -- in view. Solarized Light.

![The playground](docs/shots/playground.png)

`Ctrl+Alt+K`: a kitten loose in a room built out of code, and the rainbow trail
a dash leaves behind it. Synthwave '84. `Esc` goes back to the document.

## What it does

- **The document**: a rope, so an insert in the middle of a 200 MB file does not
  copy it; undo, column mode, bookmarks, folding, incremental highlighting that
  stops as soon as it agrees with what it stored.
- **The window**: tabs, split view, a minimap, a function list, a folder panel, a
  results panel, sessions, autosaved snapshots and crash recovery.
- **The menus**: Notepad++'s tree, one row per command, same wording, same
  default keys. A row that does nothing is not in the menu, and
  `docs/nekopp-features.md` ends with the list of features that are missing and
  the reason for each.
- **Find and replace**: the dialog's options on the docked bar, with Enter acting
  the replacement; Notepad++'s floating Search window is a preference away.
- **Notepad++'s files**: reads `config.xml`, `shortcuts.xml`, `stylers.xml` and
  `userDefineLang.xml`, and writes `shortcuts.xml` back. Localisation files load
  as they are.
- **Encodings**: UTF-8 and UTF-16 with and without a mark, the code pages
  Notepad++ offers, and the three line endings.
- **Plugins**: WebAssembly, one `.wasm` file per plugin, run in an interpreter
  with its own limits rather than in the editor's address space.
- **Terminal**: `npp-tui` opens the same documents where there is no window at
  all -- the same menus, the same preferences, the same keys, drawn in cells.
  The reference's "The Terminal" chapter is the list of what a terminal cannot
  do and what has not been converted yet.
- **Automation**: `npp --call` takes a JSON request against the running window,
  `npp-mcp` serves the same commands over MCP on standard input with no window
  and no display, and `npp --rest` serves them as REST on `127.0.0.1`.
- **Playground**: `Ctrl+Alt+K` hands the window to a page of code with a kitten
  on it, which walks the page, climbs the furniture, takes the text apart and
  falls asleep. It is not in Notepad++.

## Building

Rust 1.88 or newer, and on Debian or Ubuntu:

```sh
sudo apt install build-essential pkg-config libxkbcommon-dev libwayland-dev \
    libx11-dev libxcb1-dev libvulkan-dev
cargo build --release
./target/release/npp some/file.txt
```

The GPU path wants a working Vulkan driver: Mesa's `mesa-vulkan-drivers`, or the
vendor's own. Where there is none -- a container, a remote session, a machine
with no adapter -- `npp --software` draws the same scene with the software
rasteriser.

```sh
cargo test
```

A working build of the newest commit is written to `latest_version/` by:

```sh
packaging/latest.sh
```

It builds the shipped profile and copies `npp`, `npp-tui` and `npp-mcp` there
with a `VERSION` line naming the commit, so the newest build is one directory
away rather than inside `target/release`. It copies `localization/` there too,
because the translations are read from a folder rather than compiled in: a
binary started straight out of `target/` has no folder beside it and offers only
the files in your own configuration directory. Link one in if you run those:

```sh
ln -s ../../localization target/release/localization
```

The editor says where its translations came from on the first line after the
display, `npp: 94 localizations from ...`, so a missing language has an answer
before it is a question. The folder is git-ignored: it holds whatever this
machine last built.

## Packaging

```sh
packaging/build-deb.sh        # dist/npp_<version>-1_amd64.deb
packaging/build-appimage.sh   # dist/npp-x86_64.AppImage (+ .zsync)
```

The Debian build makes one package, `npp`, holding all three programs with a man
page each: `npp` the window, `npp-tui` the terminal front-end and `npp-mcp` the
MCP server. The source format is `3.0 (quilt)`; the script builds the binaries in
the tree, so no orig tarball is needed unless a source package is being made.

The AppImage holds the same three. With no argument it starts the window,
`--tui` starts the terminal editor and `--mcp` the server, and a link named
after one of them starts it without a flag:

```sh
ln -s npp-x86_64.AppImage npp-tui
./npp-tui some/file.txt
```

The image updates itself from that file's own release page: Help > Check for
Updates... offers a newer version, downloads it, checks the SHA-256 the release
publishes for the asset, and writes it over the running image, which takes
effect at the next start. The check runs once a day by itself, on a thread, and
opens nothing unless there is something to install. A copy installed from the
package is told to use `apt`: replacing `/usr/bin/npp` behind `dpkg`'s back
would leave the package database describing a file that is no longer there. The
download is `curl`'s or `wget`'s job, so one of the two has to be installed, and
the digest -- not the connection -- is what is trusted.

## Languages

The ninety-four translation files are read from disk rather than compiled into
the binary, and the Language list in Preferences searches them as you type.
Nothing is downloaded: the list is whatever the folders hold, so a translation
of your own is a file dropped in beside the others. The first folder that has
the file wins:

1. `~/.config/npp/localization`, which is yours;
2. `localization/` beside the executable;
3. `../share/npp/localization` relative to it, where the packages put them.

## Documentation

| File | What it is |
|---|---|
| `docs/nekopp-features.md` | the reference: every menu row, option, key and file the editor reads, the terminal front-end, and the MCP server |
| `docs/nekopp-features.pdf` | the same document, typeset |
| `crates/nn-mcp/README.md` | the MCP server in detail: the protocol, the tools, the resources, and how to register it with a client |
| `plugins/README.md` | writing a plugin: the WebAssembly ABI, the host functions, the limits |

## The MCP server

`npp-mcp` speaks JSON-RPC on standard input, one object per line, and serves the
feature reference as searchable sections and as resources, the default keymap,
and the editor's own commands:

```sh
hello='{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"shell","version":"1"}}}'
printf '%s\n' "$hello" '{"jsonrpc":"2.0","method":"notifications/initialized"}' \
  | target/release/npp-mcp
```

`run_command` takes a command and a string or a path and answers with the text,
so a harness can sort, dedupe, re-indent or convert a file without a display.

## The tree

| Path | What is in it |
|---|---|
| `crates/nn-core` | the editor without a window: document, caret, undo, search, folding, lexers, code pages, printing layout, the WebAssembly interpreter |
| `crates/nn-app` | everything that needs a screen: the renderer, the widgets, the menus, the dialogs, the session, the settings, the dispatcher |
| `crates/nn-shared` | what both front-ends decide rather than draw: the command vocabulary today, the menu tree and the settings rows next |
| `crates/nn-tui` | the same editor in a terminal: a cell grid, escape sequences, no GPU |
| `crates/nn-mcp` | the documentation-and-commands server |
| `plugins/` | the example plugins and their own workspace |
| `packaging/`, `debian/` | the desktop entry, the icons, the package build |

## Author

Neko++ is written and maintained by Stéphane Urdy, who wrote the reference in
`docs/` as well.

## Licence

GNU General Public License, version 3, and not "or later": the whole text is
`LICENSE` at the top of the tree, `Cargo.toml` says `GPL-3.0-only`, and every
source file opens with the copyright line and the permission notice. The editor
shows the same notice in Help > About, and Help > Neko++ License opens the terms.

No code from Notepad++ or Scintilla is included; the file formats are read and
written from their descriptions, and the plugins are WebAssembly modules rather
than DLLs. The Korean font is the one exception to the licence above, and it is
under the SIL Open Font License, kept in `crates/nn-app/assets/OFL.txt`.
