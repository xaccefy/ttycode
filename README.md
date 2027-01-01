<div align="center">

<img src="assets/logo.svg" width="96" alt="ttycode logo">

# ttycode

**The VS Code workbench, inside your terminal.**<br>
One native Rust program. No Chromium, no Electron, no Node. About 34 MB of memory.

[Install](#install) · [Use](#use) · [Terminals](#terminals) · [Language servers](#language-servers) · [What is left out](#what-is-left-out)

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/light.png">
  <img src="docs/dark.png" alt="ttycode with a file explorer, a Rust file and a terminal panel" width="900">
</picture>

</div>

## Why

- **Familiar.** The explorer, tabs, splits, command palette, shortcuts and `settings.json` of VS Code.
- **Light.** About 34 MB with a file and a terminal open, and no processor time when idle.
- **Real pixels.** Drawn through the kitty graphics protocol, in the colors of your terminal.
- **Complete enough to work in.** Language servers, search, source control, diffs, tasks and terminals.
- **Your extensions' looks.** Themes, grammars, snippets and shortcuts from [Open VSX](https://open-vsx.org).
- **Remote.** Edit a folder on another machine over SSH, with nothing installed there.

> [!NOTE]
> ttycode is an unofficial rewrite of [terminal-code (`tode`)](https://github.com/zenbu-labs/terminal-code)
> by Zenbu Labs, and not affiliated with or endorsed by Zenbu Labs or Microsoft. It is young: expect rough
> edges, and please report them.

## Memory

| | Resident memory |
|---|---|
| **ttycode**, a file and a terminal open | **about 34 MB** |
| `tode`, a TypeScript file open | about 1.2 GB, its language service included |

Measured on one Linux machine, with a release build of ttycode at 1440 x 912 pixels. Language servers are
programs of their own here and come on top: about 100 MB for TypeScript, several hundred for rust-analyzer.

## Install

You need Rust 1.89 or newer, a C compiler, and a [terminal that can show pictures](#terminals).

```sh
cargo install --locked --git https://github.com/xaccefy/ttycode ttycode
```

Run the same command with `--force` to update. Developed on Linux; macOS has not been tried yet, and Windows
is not supported.

## Use

```sh
ttycode                    # the current folder
ttycode <folder or file>
ttycode -g file:12:4       # at a line and column
ttycode -d a.txt b.txt     # compare two files
ttycode --review           # open on source control
ttycode --split right      # in a new pane of the terminal
ttycode --ssh user@host    # a folder on another machine; nothing is installed there
ttycode --import           # settings, keybindings, snippets and extensions of another editor
ttycode --shortcut-setup   # free shortcuts the terminal takes (Ghostty, kitty)
ttycode --help             # everything else
```

Shortcuts, the command palette and `settings.json` work as in VS Code. Settings are in
`~/.local/share/ttycode/vscode/user-data/User/`. They are separate from those of `tode`;
`ttycode --import tode` brings them over.

## Terminals

The terminal has to support the [kitty graphics protocol](https://sw.kovidgoyal.net/kitty/graphics-protocol/).
Ghostty is recommended; kitty is the other obvious choice. Other terminals with the protocol should work.
Terminals without it get a message saying so.

Inside **tmux** the pictures are passed through to the terminal around it, which has to support the
protocol's Unicode placeholders (Ghostty and kitty do). ttycode turns on `allow-passthrough`,
`focus-events` and `extended-keys` in the running tmux and leaves them on. Inside tmux it cannot tell
whether the outer terminal shows pictures: without support you see an empty screen.

Most testing is done in the project's own in-memory test terminal (`crates/vterm`) and in one real
terminal, so please report what you see in others.

## What is left out

On purpose:

- The JavaScript of extensions does not run. What extensions declare does work: themes, grammars,
  languages, snippets, shortcuts, settings. Extensions come from [Open VSX](https://open-vsx.org).
- No debugger, Copilot or chat, notebooks, webviews, port forwarding, accounts or Microsoft marketplace.
- Deleting a file moves it to the trash.

Not there yet: a side view for call and type hierarchy, rename preview, a merge editor, and
a number of smaller commands.

## Language servers

ttycode does not ship VS Code's language extensions. It uses the language servers installed on your
`PATH`, for example:

| Language | One of |
|---|---|
| TypeScript, JavaScript | `typescript-language-server`, `vtsls`, `tsgo`; `deno` in Deno projects |
| Rust | `rust-analyzer` |
| Python | `basedpyright`, `pyright`, `ty`, `pylsp`; `ruff` beside it |
| Go | `gopls` |
| C, C++ | `clangd` |
| JSON, HTML, CSS | `vscode-json-language-server` and its siblings; some help is built in |

Many more are known; the list is in `src/lsp/servers.rs`. In `settings.json`,
`ttycode.languageServers` adds others (`{"name": {"command": ["program", "--stdio"], "languages": ["id"]}}`)
or turns one off (`{"rust-analyzer": false}`).

## Building and testing

```sh
cargo build
cargo test
```

`tests/window` drives the program end to end in the in-memory terminal.

## License

MIT, see [LICENSE](LICENSE). It carries work of others: [NOTICE](NOTICE) names it,
[THIRD-PARTY-LICENSES](THIRD-PARTY-LICENSES) has the license texts. Pass all three on with any copy of
the program, including binaries.
