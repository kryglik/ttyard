# TTYard

TTYard keeps several shells and coding agents open at once. The background server owns the terminals, so you can close the dashboard or detach and return to the same running process. TTYard can reconnect to sessions started by Shellkeep in the same user account.

## Build and run

Build with Rust 1.95 or newer and a system linker. Run the executable in an interactive terminal.

### Linux

On Debian and Ubuntu, the `build-essential` package provides the system linker.

```sh
cargo build --release --locked
./target/release/yd
```

TTYard starts the shell in `$SHELL` or uses `/bin/sh` when `$SHELL` is unset.

### Windows

```powershell
cargo build --release --locked
.\target\release\yd.exe
```

TTYard starts PowerShell by default.

## Dashboard

The left sidebar shows sessions and agent status. In the dashboard, press **Ctrl+G** to focus the sidebar while keeping the terminal in view. Use **↑** and **↓** to preview sessions, then press **Enter** to attach and send input. Press **N** to open a shell, **C** for Claude Code, or **Q** to quit from the sidebar.

Press **Shift+↑** or **Shift+↓** in the sidebar to move the selected session up or down the list, or drag a session with the mouse. If your terminal uses those keys itself, press **Shift+K** and **Shift+J** instead. Every window and `yd ls` show the same order, and TTYard remembers it. Until you move a session, the list is sorted by name; after that, new sessions go last.

Press **M** to mark the selected session as one to come back to. The sidebar shows **MARKED** until you open the session.

Press **S** in the sidebar to change how it looks. The menu sets the design and the colors separately, and the sidebar shows each choice as you move through the lists. Use **↑** and **↓** to choose, **←** and **→** to switch between designs and colors, **Enter** to keep the choice, or **Esc** to go back to the previous look. You can also click an entry. There are 17 designs, from Classic to Boxes, Tree, Table and Labeled fields, and 17 color palettes, including CGA, Paper and Sand for light terminals, Color-blind safe, Calm, which colors only what needs you, and Terminal, which uses your terminal's own colors. Every session in a design takes the same rows: a session outside git shows *no branch* on its branch line. In every design, the session shown in the pane stands out: it has a highlighted background and a marker at its left, and the sidebar's edge beside it is lit. TTYard remembers your choice.

Auto-named sessions use the current folder name as their sidebar label. The current Git branch appears beneath the title in a checkout.

Click a session in the sidebar to switch to it. Use the mouse wheel over the sidebar to scroll the session list, or over an attached terminal to scroll its history. Programs that enable mouse tracking receive mouse input in the active pane when it is managed by the updated background server. Hold **Shift** while dragging to select text with your terminal, as in Windows Terminal or Konsole. Programs that copy text themselves, such as Claude Code's `/copy`, reach your terminal's clipboard through the open window. [Windows Terminal selection](https://learn.microsoft.com/en-us/windows/terminal/selection)

Inside a terminal, **Shift+Page Up** and **Shift+Page Down** scroll through its history. When the shell exits, focus returns to the sidebar and the last screen stays visible.

Press **X** in the sidebar to clear all exited sessions. You can clear an individual exited session with `yd close NAME`. When an earlier background server still owns running shells, cleanup hides exited sessions from the sidebar and `ls`. Their output is available through `yd peek NAME` until the server stops.

## Command line

Run `yd` when TTYard's executable is on your PATH. Each session starts in the directory where you run the command. Pass `--cwd DIRECTORY` to `yd new` or `yd claude` to pick another directory.

| Command | Action |
| --- | --- |
| `yd new dev` | Start a named shell in the background. |
| `yd new review -- codex` | Start a specific program in a session. |
| `yd claude research` | Start Claude Code with live status hooks. |
| `yd claude research --cwd "./example project"` | Start Claude Code in a specific directory with live status hooks. |
| `yd watch` | Open the session dashboard. |
| `yd ls` | List sessions and their current status. |
| `yd attach dev` | Reconnect to the shell. Press **Ctrl+G** to detach. |
| `yd peek research` | Print the latest visible screen. |
| `yd close dev` | End the session and remove it from the list. |
| `yd mark dev` | Mark the session until it is opened. `yd unmark dev` clears the mark. |
| `yd restore` | Start the sessions the last server left running. `yd restore --forget` drops them. |
| `yd clean` | Clear all exited sessions from the list. |
| `yd stop` | Stop the background server after all sessions exit. |

## Agent status

`yd claude` uses per-session hooks to show when Claude is working, waiting for permission, done with a turn, or has reported an error. Claude Code needs to be installed, on PATH and configured for use. To pass arguments to Claude, use `yd claude research -- --continue` or put other Claude flags after `--`. [Claude Code hooks reference](https://code.claude.com/docs/en/hooks)

Run `cd` to your project and then `claude` in any TTYard shell. The sidebar identifies Claude and shows **Working**, **Waiting**, or **Idle** from Claude's session status, read from the config folder each Claude uses (`CLAUDE_CONFIG_DIR`). Claude counts background shells it is waiting for as working. For older Claude releases, TTYard reads cues from the visible terminal and shows **Running** when the state is unclear. [Claude Code session status](https://code.claude.com/docs/en/agent-view#list-sessions-as-json)

When Claude finishes a turn, the sidebar marks it **DONE**. It stays **DONE** while you only look: when you preview the session, open it, scroll it, or move it in the list. Pressing a key or clicking inside the open session changes it to **IDLE**.

Run `agy` in any TTYard shell and the sidebar identifies **Antigravity** and tracks **Working**, **Waiting**, **DONE**, and **IDLE** from the visible terminal cues.

TTYard also detects Codex, Gemini CLI, OpenCode, GitHub Copilot CLI, Aider, and Qwen Code. For those sessions, **Output** means the terminal recently produced output and **Quiet** means it has been silent for a few seconds. A custom program can use `yd new review --agent "Custom Agent" -- my-agent` and report its state from inside the session with `yd report working`, `waiting`, `done`, `idle`, or `error`.

Sessions and their recent screen history live in memory. They survive client detach and terminal closure, and end if the background server or machine shuts down.

TTYard remembers each running session's folder and program in `~/.local/state/ttyard`. If the server stops with sessions still running, after a crash, logout, or reboot, the dashboard offers **R** to restore them, and `yd restore` does the same. Sessions come back in the order you gave them. A restored shell starts in the same folder, and the agent you started in it is typed again. Claude comes back in the same conversation with `claude --resume`, with the same `CLAUDE_CONFIG_DIR`, and Antigravity comes back with `agy --continue`. Sessions you close or exit are not restored. On Windows and macOS, restored sessions start in the same folder without the agent.

After an upgrade, let your existing shells exit, run `yd stop`, then create a session with `yd new` to start the updated server.
