<div align="center">

<img src="assets/logo.svg" width="96" alt="ttycode logo">

# ttycode

**The VS Code workbench, inside your terminal.**<br>
One native Rust program, drawn on the CPU with <a href="https://github.com/DEEIX-AI/cpui">CPUI</a>.<br>
No Chromium, no Electron, no Node. About 35 MB of memory.

[Install](#install) · [Use](#use) · [How it draws](#how-it-draws) · [Terminals](#terminals) · [Language servers](#language-servers) · [What is left out](#what-is-left-out)

<a href="https://cdn.jsdelivr.net/gh/xaccefy/ttycode@v0.0.1/docs/ttycode.mp4"><img src="docs/ttycode.webp" alt="ttycode starting in a terminal, completing code, showing a diff, changing themes, and its memory next to that of the original" width="900"></a>

<sub>25 seconds. Every frame was drawn by ttycode itself. <a href="https://cdn.jsdelivr.net/gh/xaccefy/ttycode@v0.0.1/docs/ttycode.mp4">Watch it with sound</a></sub>

</div>

## Why

- **Familiar.** The explorer, tabs, splits, command palette, shortcuts and `settings.json` of VS Code.
- **Light.** About 35 MB with a file and a terminal open, and no processor time when idle.
- **Real pixels.** Drawn by [CPUI](#how-it-draws) and shown through the kitty graphics protocol, in the colors of
  your terminal.
- **Complete enough to work in.** Language servers, search, source control, diffs, tasks and terminals.
- **Your extensions' looks.** Themes, grammars, snippets and shortcuts from [Open VSX](https://open-vsx.org).
- **Remote.** Edit a folder on another machine over SSH, with nothing installed there.

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/light.png">
  <img src="docs/dark.png" alt="ttycode with a file explorer, a Rust file and a terminal panel" width="900">
</picture>

> [!NOTE]
> ttycode 0.0.1 is the first public version. It is an unofficial rewrite of [terminal-code (`tode`)](https://github.com/zenbu-labs/terminal-code)
> by Zenbu Labs, and not affiliated with or endorsed by Zenbu Labs or Microsoft. Expect rough
> edges, and please report them.

## Memory

| | ttycode | `tode`, the original |
|---|---|---|
| A file and a terminal open, no language servers | **35 MB** | 1,280 MB |
| The same, with a TypeScript file and its language service | **140 MB** | 1,500 MB |

The same steps in the same small project, 1600 x 900 pixels, on one Linux machine in January 2027, against
terminal-code 0.1.0. All processes count, the shell in the terminal too, and memory they share counts once.

Language servers are programs of their own and come on top: about 100 MB for TypeScript, and for rust-analyzer
from several hundred MB to more than 2 GB, depending on the project.

## Install

You need a [terminal that can show pictures](#terminals).

**Download** (Linux, x86-64): take the archive from the [latest release](https://github.com/xaccefy/ttycode/releases/latest),
unpack it, and put `ttycode` in a folder on your `PATH`.

**Build it** with Rust 1.89 or newer and a C compiler. The last step of the build takes a few minutes.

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

The grey words between the code, such as `: Vec<u8>`, come from the language server. They are not in your file:
`"editor.inlayHints.enabled": "off"` turns them off.

Shortcuts, the command palette and `settings.json` work as in VS Code. Settings are in
`~/.local/share/ttycode/vscode/user-data/User/`. They are separate from those of `tode`;
`ttycode --import tode` brings them over.

## How it draws

ttycode paints its whole window on the CPU with [`cpui-render`](https://crates.io/crates/cpui-render), the
rendering layer of [CPUI](https://github.com/DEEIX-AI/cpui) by Chenyme and DEEIX AI. CPUI shapes the text and draws
every glyph, shape and picture into an image in memory. There is no GPU context, no window and no browser.

1. For each frame, ttycode describes the whole window as a list of shapes and compares it with the last one.
2. CPUI draws only the parts that look different.
3. Only those parts go to the terminal, as images in the kitty graphics protocol: through shared memory where the
   terminal can read it, otherwise as a temporary file or compressed in the escape codes, which also works over SSH.

Scrolling has a way of its own. The terminal moves the pictures it already has, and only the lines that come into sight
are sent. ttycode compares every line with what the terminal shows by then, and sends again what does not match.

When nothing changes, nothing is drawn. The code is in [`src/gfx`](src/gfx/mod.rs) and
[`src/term/kitty.rs`](src/term/kitty.rs).

## Terminals

The terminal has to support the [kitty graphics protocol](https://sw.kovidgoyal.net/kitty/graphics-protocol/).
Terminals without it get a message saying so.

| | Shows it | Scrolls by moving pictures | Two fingers sideways |
|---|---|---|---|
| [kitty](https://sw.kovidgoyal.net/kitty/) | yes | yes | yes |
| [Ghostty](https://ghostty.org) | yes | yes | none arrived in our test |
| Tern | yes | yes | not passed on by Tern 1.0.8: hold Alt and swipe up or down |
| Others with the protocol | should work | no | if the terminal tells of it |

If something looks wrong while scrolling, start with `TTYCODE_SCROLL=send` in the environment: everything is then sent
again with every step. Please report it, with the name and version of your terminal.

`ttycode --enable-transparency` lets the background of the terminal shine through. Scrolling takes more work then, as pictures
cannot lie over each other.

Inside **tmux** the pictures are passed through to the terminal around it, which has to support the
protocol's Unicode placeholders (Ghostty and kitty do). ttycode turns on `allow-passthrough`,
`focus-events` and `extended-keys` in the running tmux and leaves them on. Inside tmux it cannot tell
whether the outer terminal shows pictures: without support you see an empty screen.

Most testing is done in the project's own in-memory test terminal (`crates/vterm`). Of real terminals, Tern is the one
ttycode is used in; kitty and Ghostty were tested for scrolling. Please report what you see in others.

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

MIT, see [LICENSE](LICENSE). It carries work of others, CPUI (Apache-2.0) among them: [NOTICE](NOTICE) names it,
[THIRD-PARTY-LICENSES](THIRD-PARTY-LICENSES) has the license texts. Pass all three on with any copy of
the program, including binaries.
