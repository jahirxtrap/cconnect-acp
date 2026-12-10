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
cconnect-acp                     # open it, then /agent to install or open an agent
cconnect-acp claude-acp          # open an agent directly, installing it the first time
cconnect-acp -- my-agent --acp   # or run any command that speaks ACP over stdio
```

On its own, `cconnect-acp` opens with no agent and installs nothing by itself: `/agent` installs or
opens one from there, without leaving.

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
| `cconnect-acp -- <command>` | Run any ACP agent command, without the registry |

| Option | What it does |
|---|---|
| `-r`, `--resume [session]` | Resume that session, or pick one from the agent's list |
| `-C`, `--cwd <dir>` | Folder the agent works in, the current one by default |
| `--fullscreen` | Use the whole screen, with the prompt pinned at the bottom |
| `--classic` | Keep the conversation in the terminal's own scrollback, whatever the config says |
| `--theme dark\|light` | Colors for a dark or a light terminal |

</details>

<details>
<summary><b>Keys and commands</b></summary>

| Key | What it does |
|---|---|
| `Enter` | Send, or queue the message while the agent works |
| `Shift+Enter`, `\` then `Enter` | New line |
| `Esc` | Stop the turn; queued messages come back to the box |
| `Shift+Tab` | Next session mode |
| `Ctrl+O` | Expand or collapse tool output and thoughts |
| `↑` `↓` | Move through the message, then through what you sent |
| `/` | The agent's commands and these below |
| `@` | Suggest a file from the folder |
| `PageUp` `PageDown`, the wheel | Scroll the conversation in full screen |
| `Ctrl+C` twice | Exit, printing how to resume the session |

| Command | What it does |
|---|---|
| `/agent` | The agent catalog: open, install, update or remove agents. Not offered for a command run after `--` |
| `/resume` | Resume one of the agent's sessions |
| `/clear` | Start a new session |
| `/model`, `/effort`, `/mode` | Change the model, the thinking level or the mode, when the agent offers them |
| `/exit` | Exit |

</details>

---

## Features

- **The Claude Code look.** The same layout, glyphs and spacing: the prompt box between rules, `●`
  replies with Markdown, tables and highlighted code, tool cards with their `⎿` results, numbered
  diffs for every edit, the permission box, the spinner and the line that closes each turn.
- **Your terminal's colors.** Only the 16 ANSI colors, so it follows your theme. The header carries
  the CConnect logo.
- **Everything ACP carries.** Plans as todo lists, thoughts, session modes, the agent's model and
  thinking level, its slash commands, terminals with their live output, file reads and writes,
  context usage and permission requests.
- **Fast to open.** The header shows at once. A session comes back with `session/resume` when the
  agent offers it, otherwise it replays through `session/load` as the agent streams it.
- **The whole catalog.** `/agent` opens the same tabbed manager as Claude Code's `/plugin`:
  Discover lists the registry, with `/` to search and space to pick several to install, and
  Installed groups your agents by the updates waiting, to open, update one or all, or remove. Each
  agent keeps one process for all its sessions, so switching back is immediate. A command run after
  `--` stays the only agent, the way CConnect runs it.
- **Queue.** Write while the agent works: messages wait above the box and go together when the turn
  ends, `↑` brings them back to edit and `Esc` stops the turn.
- **Files.** `@` suggests files from the folder, skipping what `.gitignore` leaves out, and sends
  them to the agent as resource links.
- **Two layouts.** Classic, where the conversation stays in the terminal's scrollback like Claude
  Code, or full screen, with the box pinned at the bottom and the conversation scrolling above it.
- **Light.** One native binary of a few megabytes that holds a session in about 12 MB of memory.

<p align="center">
  <img src="https://raw.githubusercontent.com/jahirxtrap/cconnect-acp/master/.github/assets/catalog.png" alt="The /agent catalog, with Discover and Installed tabs" width="760">
</p>

## Configuration

Settings live in `config.json`, which the options above override for one run:

| Key | Default | What it does |
|---|---|---|
| `theme` | from `COLORFGBG`, else `dark` | `dark` or `light` |
| `fullscreen` | `false` | Start in full screen |
| `auto_updates` | `true` | Update cconnect-acp in the background when it starts |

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
