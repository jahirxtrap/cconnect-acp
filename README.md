<p align="center">
  <img src="https://raw.githubusercontent.com/jahirxtrap/cconnect-acp/master/.github/assets/banner.png" alt="CConnect ACP" width="760">
</p>

Any **Agent Client Protocol** agent in your terminal, with the look of **Claude Code**. Claude,
Codex, Gemini, Copilot and the rest of the ACP registry open in the same prompt box, with the same
tool cards, diffs, permission prompts and status line, from one small native binary for Windows,
macOS and Linux.

<p align="center">
  <a href="https://cconnect.dev">Website</a> ·
  <a href="https://agentclientprotocol.com">Agent Client Protocol</a> ·
  <a href="https://github.com/jahirxtrap/cconnect-acp/releases/latest">Download</a> ·
  <a href="https://github.com/jahirxtrap/cconnect">CConnect</a>
</p>

```
[cconnect-acp] ──JSON-RPC over stdio──> [ACP agent: claude-acp, codex-acp, gemini, …]
```

<p align="center">
  <img src="https://raw.githubusercontent.com/jahirxtrap/cconnect-acp/master/.github/assets/session.png" alt="Claude editing a file through cconnect-acp" width="760">
</p>

---

## Install

```bash
uv tool install cconnect-acp
```

`pipx install cconnect-acp` works the same. The package only carries the native binary, built for
Windows, macOS and Linux on x86_64 and ARM, so no Python runs once it is installed. The binaries
are also on the [latest release](https://github.com/jahirxtrap/cconnect-acp/releases/latest).

## Use

```bash
cconnect-acp                     # open the last agent, or none, then /agent to install or open one
cconnect-acp claude-acp          # open an agent directly, installing it the first time
cconnect-acp -- my-agent --acp   # or run any command that speaks ACP over stdio
cconnect-acp agent add Mine -- my-agent --acp   # and keep it among your agents
```

On its own, `cconnect-acp` opens the last agent you used, or none, and installs nothing by itself:
`/agent` installs or opens one from there, without leaving.

Agents come from the official
[ACP registry](https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json) and install
the way CConnect installs them: the release archive for your platform when the agent ships one,
otherwise its Python package with uv or its npm package with Node.js. Each one lands in a folder of
its own, checked against the registry's checksum when it lists one, and every later start runs it
directly, with nothing to download.

cconnect-acp keeps itself up to date like Claude Code: each start checks the latest release in the
background, downloads the build for your platform, checks it against the release's checksums and
swaps it in, whether it came from uv, pipx, CConnect or the release archive. The status line says
when an update is waiting for the next start, and `cconnect-acp update` does it on demand.

<details>
<summary><b>Commands and options</b></summary>

| Command | What it does |
|---|---|
| `cconnect-acp <agent>` | Open an agent, installing it the first time |
| `cconnect-acp update` | Update cconnect-acp to its latest version |
| `cconnect-acp agent search [text]` | Browse the ACP registry, or search it |
| `cconnect-acp agent install <agent>` | Install agents from the registry |
| `cconnect-acp agent update [agent]` | Update agents, or every installed one |
| `cconnect-acp agent remove <agent>` | Remove installed agents |
| `cconnect-acp agent list` | The installed agents and their updates |
| `cconnect-acp agent add <name> [--env KEY=VALUE] -- <command>` | Keep an agent of your own, run by any command that speaks ACP |
| `cconnect-acp -- <command>` | Run any ACP agent command once, without keeping it |

| Option | What it does |
|---|---|
| `-r`, `--resume [session]` | Resume that session, or pick one from the agent's list |
| `-C`, `--cwd <dir>` | Folder the agent works in, the current one by default |
| `--fullscreen` | Use the whole screen, with the prompt pinned at the bottom |
| `--classic` | Keep the conversation in the terminal's own scrollback, whatever the config says |
| `--theme <theme>` | One of Claude Code's themes: `dark`, `light`, `dark-daltonized`, `light-daltonized`, `dark-ansi` or `light-ansi` |
| `-n`, `--name <name>` | A display name for the session it opens, shown in the prompt box and the terminal title, as Claude Code's `--name` |
| `--color <color>` | The prompt bar color of the session it opens: `red`, `blue`, `green`, `yellow`, `purple`, `orange`, `pink` or `cyan` |
| `--mode <id>` | Start new sessions in this mode when the agent offers it, as Claude Code's `--permission-mode` |
| `--option <id>=<value>` | Start new sessions with this option, such as the model, when the agent offers it; repeat it for several |

`--fullscreen`, `--classic` and `--theme` fix that setting for the run, so `/tui` and `/theme` leave
it alone, the way a program that launches cconnect-acp expects.

</details>

<details>
<summary><b>Keys and commands</b></summary>

| Key | What it does |
|---|---|
| `Enter` | Send, or queue the message while the agent works |
| `Shift+Enter`, `\` then `Enter` | New line |
| `Esc` | Stop the turn; queued messages come back to the box |
| `Shift+Tab` | Next session mode |
| `Ctrl+O` | Expand or collapse tool output, and thoughts when they are shown |
| A click, in full screen | Expand or collapse that tool result, move the cursor in the box, fill in a suggestion, or take a next step CConnect offers: it is sent, or left in the box to finish when it ends in `…` |
| Pointing at a suggestion, in full screen | Highlight it for `Enter` and `Tab` |
| A drag, double or triple click, in full screen | Select text, a word or a line; it is copied when you let go |
| `Ctrl+C`, `Ctrl+Shift+C` with a selection | Copy it; `Esc` clears it and `Shift` with the arrows extends it |
| `↑` `↓` | Move through the message, then through what you sent |
| `/` | The agent's commands and these below, matched as Claude Code does, above the box in full screen |
| `@` | Suggest a file from the folder |
| `PageUp` `PageDown`, the wheel | Scroll the conversation in full screen |
| `Ctrl+Home` `Ctrl+End` | Jump to the top or back to the bottom in full screen |
| `Ctrl+C` twice | Exit, printing how to resume the session |

| Command | What it does |
|---|---|
| `/agent` | The agent catalog: open, install, update or remove agents. Not offered for a command run after `--` |
| `/resume` | Resume one of the agent's sessions |
| `/clear` | Start a new session |
| `/model`, `/effort`, `/mode` | Change the model, the thinking level or the mode, when the agent offers them |
| `/config` | Claude Code's settings panel: Status, Config with search (verbose output, thinking summaries, copy on select, auto-scroll, updates, theme, renderer and the agent's model, thinking level and mode) and Usage |
| `/theme` | Pick one of Claude Code's themes |
| `/tui [classic\|fullscreen]` | Switch the renderer without leaving |
| `/color [color\|default]` | Color the prompt bar of this session; with no color it picks one |
| `/exit` | Exit |

</details>

---

## Features

- **The Claude Code look.** The same layout, glyphs and spacing: the prompt box between rules, `●`
  replies with Markdown, tables and highlighted code, tool cards with their `⎿` results, numbered
  diffs for every edit, the permission box, the spinner with Claude Code's own words, the task list
  under it, the line that closes each turn with the time as your system writes it, and the window
  title.
- **Claude Code's themes.** The six of them, with their exact colors: `dark` and `light` in full
  color, their colorblind-friendly versions, and `dark-ansi` and `light-ansi`, which use only the
  16 ANSI colors and so follow your terminal's palette. The header carries the CConnect logo.
- **Links you can click.** Markdown links, bare web addresses and the file in each tool card are
  terminal hyperlinks, as in Claude Code.
- **Everything ACP carries.** Plans as task lists, thoughts, session modes, the agent's model and
  thinking level, its slash commands, terminals with their live output, file reads and writes,
  context usage and permission requests.
- **Fast to open.** The header shows at once, and a new session is only created with your first
  message, keeping the model and mode you used last. A session comes back with its messages through
  `session/load`, or with `session/resume` when that is all the agent offers.
- **The whole catalog.** `/agent` opens the same tabbed manager as Claude Code's `/plugin`:
  Discover lists the registry, with `/` to search and space to pick several to install, and
  Installed groups your agents by the updates waiting, to open, update one or all, or remove, plus
  **Add custom agent** to keep any command that speaks ACP. Each agent keeps one process for all its
  sessions, so switching back is immediate, and the last one you opened opens again next time. A
  command run after `--` stays the only agent, the way a program that launches cconnect-acp needs.
- **Queue.** Write while the agent works: messages wait above the box and go together when the turn
  ends, `↑` brings them back to edit and `Esc` stops the turn.
- **Files.** `@` suggests files from the folder, skipping what `.gitignore` leaves out, and sends
  them to the agent as resource links.
- **Two layouts.** Classic, where the conversation stays in the terminal's scrollback like Claude
  Code, or Claude Code's full screen: the box pinned at the bottom, the conversation scrolling above
  it with the wheel's acceleration, the prompt you scrolled past pinned on top, **Jump to bottom**
  or **N new messages** with their divider when you scroll away, a click to open a collapsed result
  and mouse selection copied to the clipboard. Every frame is drawn at once, so nothing flickers,
  and `/tui` switches between them.
- **Light.** One native binary of a few megabytes that holds a session in about 12 MB of memory.

<p align="center">
  <img src="https://raw.githubusercontent.com/jahirxtrap/cconnect-acp/master/.github/assets/catalog.png" alt="The /agent catalog, with Discover and Installed tabs" width="760">
</p>

## Configuration

Settings live in `config.json`, which the options above override for one run:

| Key | Default | What it does |
|---|---|---|
| `theme` | from `COLORFGBG`, else `dark` | One of the six themes; `/theme` writes it |
| `fullscreen` | `false` | Start in full screen; `/tui` writes it |
| `verbose` | `false` | Show tool output in full, as Claude Code's verbose output |
| `show_thinking` | `false` | Show the agent's thoughts, folded into `Thought for 3s` until `Ctrl+O`, as Claude Code's `showThinkingSummaries` |
| `copy_on_select` | `true` | Copy a mouse selection as soon as you let go, in full screen |
| `auto_scroll` | `true` | Follow new messages to the bottom, in full screen |
| `auto_updates` | `true` | Update cconnect-acp in the background when it starts |
| `agent` | none | The agent to open when none is named; set by opening one |

It is in `%APPDATA%\CConnect\cconnect-acp\config` on Windows,
`~/Library/Application Support/dev.CConnect.cconnect-acp` on macOS and `~/.config/cconnect-acp` on
Linux. Installed agents live in the local data folder: `%LOCALAPPDATA%\CConnect\cconnect-acp\data`,
the same macOS folder, or `~/.local/share/cconnect-acp`.

## Building

```bash
cargo build --release
```

Rust 1.100 or newer. `maturin build --release` makes the wheel.

## License

[MIT](LICENSE)
