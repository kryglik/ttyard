# TTYard

TTYard keeps several shells and coding agents open at once. The background server owns the terminals, so you can close the dashboard or detach and return to the same running process. TTYard can reconnect to sessions started by Shellkeep in the same user account.

## Build and run

Build with Rust 1.95 or newer and a system linker. Run the executable in an interactive terminal.

### Linux

On Debian and Ubuntu, the `build-essential` package provides the system linker.

```sh
cargo build --release --locked
./target/release/ty
```

TTYard starts the shell in `$SHELL` or uses `/bin/sh` when `$SHELL` is unset. The GitLab Linux job runs the tests and saves the Debian Bookworm build as a job artifact for the runner's architecture.

### Windows

```powershell
cargo build --release --locked
.\target\release\ty.exe
```

TTYard starts PowerShell by default.

## Dashboard

The left sidebar shows sessions and agent status while the active terminal is open on the right. Press **Ctrl+G** to detach and focus the sidebar. Use **↑** and **↓** to choose a session and **Enter** to attach. Press **N** to open PowerShell, **C** for Claude Code, or **Q** to quit from the sidebar.

Click a session in the sidebar to switch to it. Use the mouse wheel over the sidebar to scroll the session list, or over the terminal to scroll its history. Programs that enable mouse tracking receive mouse input in the active pane when it is managed by the updated background server. In Windows Terminal, hold **Shift** while dragging to select text. [Windows Terminal selection](https://learn.microsoft.com/en-us/windows/terminal/selection)

Inside a terminal, **Shift+Page Up** and **Shift+Page Down** scroll through its history. When the shell exits, focus returns to the sidebar. Select an exited session and press **Enter** to review its last screen.

Press **X** in the sidebar to clear all exited sessions. You can clear an individual exited session with `ty close NAME`. When an earlier background server still owns running shells, cleanup hides exited sessions from the sidebar and `ls`. Their output is available through `ty peek NAME` until the server stops.

## Command line

Run `ty` when TTYard's executable is on your PATH. If you also use Astral's `ty` Python type checker, use the build path above to open TTYard. Each session starts in the directory where you run the command. Pass `--cwd DIRECTORY` to `ty new` or `ty claude` to pick another directory. [Astral's ty documentation](https://docs.astral.sh/ty/)

| Command | Action |
| --- | --- |
| `ty new dev` | Start a named shell in the background. |
| `ty new review -- codex` | Start a specific program in a session. |
| `ty claude research` | Start Claude Code with live status hooks. |
| `ty claude research --cwd "./example project"` | Start Claude Code in a specific directory with live status hooks. |
| `ty watch` | Open the session dashboard. |
| `ty ls` | List sessions and their current status. |
| `ty attach dev` | Reconnect to the shell. Press **Ctrl+G** to detach. |
| `ty peek research` | Print the latest visible screen. |
| `ty close dev` | End the session and remove it from the list. |
| `ty clean` | Clear all exited sessions from the list. |
| `ty stop` | Stop the background server after all sessions exit. |

## Agent status

`ty claude` uses per-session hooks to show when Claude is working, waiting for permission, done with a turn, or has reported an error. Claude Code needs to be installed, on PATH and configured for use. To pass arguments to Claude, use `ty claude research -- --continue` or put other Claude flags after `--`. [Claude Code hooks reference](https://code.claude.com/docs/en/hooks)

TTYard automatically detects Claude Code when you run `claude` in one of its shells. It also detects Codex, Gemini CLI, OpenCode, GitHub Copilot CLI, Aider, and Qwen Code. For those sessions, **Output** means the terminal recently produced output and **Quiet** means it has been silent for a few seconds. A custom program can use `ty new review --agent "Custom Agent" -- my-agent` and report its state from inside the session with `ty report working`, `waiting`, `done`, `idle`, or `error`.

Sessions and their recent screen history live in memory. They survive client detach and terminal closure, and end if the background server or machine shuts down.
