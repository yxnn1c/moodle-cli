# moodle-cli

Fast, read-only **Rust CLI, Ratatui TUI, and MCP server** for Moodle 4.x instances — designed to work even when **Moodle Mobile Web Services (`wstoken`) are disabled**.

Uses standard Moodle session authentication (`MoodleSession` + `sesskey`), Moodle's native `/lib/ajax/service.php` JSON-RPC endpoints (including `core_courseformat_get_state` for full multi-tab / `format-multitopic` / `format-onetopic` course support), and resilient HTML parsers (Boost / Boost Union, English & German UI labels).

> **Choose your flavor:**
> - **`main` branch (default):** Fast native **Rust CLI + Ratatui TUI + MCP server** (`cargo install --git https://github.com/yxnn1c/moodle-cli`)
> - **[`python` branch](https://github.com/yxnn1c/moodle-cli/tree/python):** Pure **Python Rich CLI + MCP server** (`uv tool install git+https://github.com/yxnn1c/moodle-cli@python`)

## Highlights

- **Interactive Ratatui TUI (`moodle` or `moodle tui`)**: browse courses, switch horizontal course section tabs (`Allgemeines | V1 | V2 | ...`), preview assignments/pages/folders/announcements, download files (`d`), and sync courses (`s`) with vim keybindings.
- **Agent-first CLI (`--json` everywhere + `moodle agent`)**: pure JSON output on stdout for scripts and AI coding agents, plus `moodle agent prompt|skill|install|mcp-config|schema` to inject instructions or install a `SKILL.md` into Claude Code, Codex, OpenCode, or `~/.agents/skills/`.
- **Built-in stdio MCP server (`moodle mcp`)**: exposes all 12 read-only tools over JSON-RPC 2.0 stdio with zero external runtime dependencies.
- **All Moodle 4.x course formats**: merges `core_courseformat_get_state` AJAX state with course HTML so tabbed course formats (`format-multitopic`, `format-onetopic`, tiles, etc.) expose every section and module.
- **Auto-detected local timezone deadlines**: human-readable dates (`Thu, 17 Dec, 12:40 CET`) with relative countdowns (`in 3d 17h`, `OVERDUE`) and optional `--tz <IANA>`.
- **Incremental local course sync**: downloads PDFs, folders (preserving subfolders), assignments (with `assignment.md`), pages (Markdown), links, and optional forum discussions — skipping unchanged files via `.moodle-sync.json`, `ETag`, and `Last-Modified`.

## Installation

Requires Rust 1.85+ (edition 2024):

```bash
cargo install --git https://github.com/yxnn1c/moodle-cli
```

Or build from a local clone:

```bash
git clone https://github.com/yxnn1c/moodle-cli.git
cd moodle-cli
cargo install --path .
```

## Quickstart

```bash
# 1. Authenticate (prompts for URL, username & hidden password)
#    Add --save-password for automatic session refresh (stored 0600 in ~/.config/moodle-cli/)
moodle auth login --url https://moodle.example.edu --save-password

# 2. Launch the interactive Ratatui TUI
moodle
# (or explicitly: moodle tui)

# 3. Pure CLI (add --json on any command for scripts & agents)
moodle courses
moodle courses --filter all --json
moodle course <course_id>
moodle deadlines --days 30
moodle assignment <cmid>
moodle page <cmid>
moodle folder <cmid>
moodle announcements

# 4. Incrementally sync course materials
moodle sync <course_id> --dry-run
moodle sync --all --out ./courses --include-forums
```

### Environment Variables

```bash
export MOODLE_URL="https://moodle.example.edu"
export MOODLE_USERNAME="your-username"
export MOODLE_PASSWORD="your-password"
export MOODLE_DOWNLOAD_DIR="$HOME/Downloads" # optional override (auto-detects OS Downloads dir)
```

## Agent Integration (`moodle agent` & `moodle mcp`)

Inject ready-made instructions into any AI coding agent or install a reusable `SKILL.md`:

```bash
# Print concise instructions to paste/inject into an agent prompt
moodle agent prompt

# Print full SKILL.md
moodle agent skill

# Install SKILL.md into ~/.agents/skills/moodle-cli/SKILL.md (or claude/codex/opencode/all)
moodle agent install --target all

# Print MCP server config JSON or full machine-readable command schema
moodle agent mcp-config
moodle agent schema
```

Start the stdio MCP server:

```bash
moodle mcp
```

Example MCP config:

```json
{
  "mcpServers": {
    "moodle": {
      "command": "moodle",
      "args": ["mcp"]
    }
  }
}
```

## TUI Keybindings

| Key | Action |
| --- | --- |
| `1` / `2` / `3` | Switch view: Courses / Deadlines / Announcements |
| `j` / `k` or `↑` / `↓` | Move selection |
| `h` / `l` or `←` / `→` or `[` / `]` | Switch course section tabs (`Allgemeines`, `V1`, `V2`, ...) |
| `Tab` | Switch active pane |
| `Enter` | Open course / interactive folder browser / inspect module, assignment, or announcement |
| `/` | Live search filter |
| `f` | Toggle course filter (`inprogress` / `all`) |
| `d` | Download selected resource (or highlighted file inside a Folder) into your OS Downloads folder (`~/Downloads`) |
| `a` / `D` | Inside a Folder: download **all files** (preserving nested subfolders) into `~/Downloads/<folder>/` |
| `s` | Incrementally sync selected course into `./courses/` |
| `r` | Refresh current view |
| `?` | Toggle help overlay |
| `Esc` / `q` | Close overlay / Quit |

## Privacy & Security

- Read-only by design (never submits assignments, posts to forums, or modifies Moodle state).
- Session cookies and optional credentials live strictly outside your working directory in `~/.config/moodle-cli/` (`0700` dir, `0600` files).
- Run `moodle auth logout` to wipe stored session cookies and credentials.

## License

MIT
