# moodle-cli (Python branch)

> **This is the `python` branch** — the pure **Python Rich CLI + MCP server** implementation.
> Looking for the **Rust CLI + Ratatui TUI + MCP** version? Use the [`main` branch](https://github.com/yxnn1c/moodle-cli/tree/main).

Read-only **CLI & MCP server** for Moodle 4.x instances — designed to work even when **Moodle Mobile Web Services (`wstoken`) are disabled**.

Uses standard Moodle session authentication (`MoodleSession` + `sesskey`), Moodle's native `/lib/ajax/service.php` JSON-RPC endpoints (including `core_courseformat_get_state` for full multi-tab / `format-multitopic` / `format-onetopic` course support), and resilient HTML parsers (Boost / Boost Union, English & German UI labels).

## Features

- **No mobile token required**: authenticates via standard `/login/index.php` form (`logintoken` + session cookie) with optional automatic session refresh.
- **All Moodle 4.x course formats**: merges `core_courseformat_get_state` AJAX state with course HTML so tabbed formats (`format-multitopic`, `format-onetopic`, tiles, etc.) expose every section and module.
- **CLI-first with `--json`**: human-readable Rich tables by default, clean JSON output on every command for scripts and AI agents.
- **Built-in MCP server (`moodle mcp`)**: exposes the same read-only core over stdio for Claude, Cursor, Antigravity, or any MCP client.
- **Incremental local course sync**: downloads PDFs, folders (preserving subfolders), assignments (with `assignment.md`), pages (as Markdown), links, and optional forum discussions — skipping unchanged files via `.moodle-sync.json`, `ETag`, and `Last-Modified`.
- **Deadlines, forums & announcements**: query upcoming deadlines across all courses, inspect assignment submission status, and read forum threads.

## Installation

Requires Python 3.12+ and [`uv`](https://docs.astral.sh/uv/):

```bash
uv tool install git+https://github.com/yxnn1c/moodle-cli@python
```

Or install from a local clone of the `python` branch:

```bash
git clone --branch python https://github.com/yxnn1c/moodle-cli.git
cd moodle-cli
uv tool install --editable .
```

## Quickstart

```bash
# 1. Authenticate against your Moodle instance
#    Add --save-password to enable automatic session refresh (stored with mode 0600 in ~/.config/moodle-cli/)
moodle auth login --url https://moodle.example.edu --save-password

# 2. Verify active session
moodle auth status

# 3. List enrolled courses
moodle courses
moodle courses --filter all --json

# 4. Inspect courses, deadlines, assignments, pages, folders, and announcements
moodle course <course_id>
moodle deadlines --days 30
moodle assignment <cmid>
moodle page <cmid>
moodle folder <cmid>
moodle announcements

# 5. Incrementally sync course materials to local disk
moodle sync <course_id> --dry-run
moodle sync --all --out ./courses --include-forums
```

### Environment Variables

Instead of saving a password on disk, you can pass credentials via environment variables:

```bash
export MOODLE_URL="https://moodle.example.edu"
export MOODLE_USERNAME="your-username"
export MOODLE_PASSWORD="your-password"
export MOODLE_DOWNLOAD_DIR="$HOME/Downloads" # optional override (defaults to your OS Downloads folder)
```

`moodle download <cmid>` saves into your OS Downloads directory by default (`MOODLE_DOWNLOAD_DIR`,
XDG `XDG_DOWNLOAD_DIR`, or `~/Downloads`). Pass `--out <path>` to choose a specific file or directory.

## MCP Server

Start the read-only MCP server over stdio:

```bash
moodle mcp
```

Example MCP client configuration:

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

### Exposed MCP Tools

- `moodle_whoami` — active user & session status
- `moodle_list_courses` — enrolled courses (`inprogress`, `all`, `past`, `future`, `favourites`, `hidden`)
- `moodle_get_course` — sections, activities, descriptions, and inline file links
- `moodle_get_deadlines` — upcoming deadlines and calendar action events
- `moodle_get_assignment` — assignment description, due date, submission/grading status, and attachments
- `moodle_get_page` — Moodle Page module rendered as Markdown
- `moodle_get_folder` — folder contents preserving nested subfolders
- `moodle_list_forums` — forums in a course (tagging announcement forums)
- `moodle_list_discussions` — discussion threads in a forum
- `moodle_get_discussion` — posts and attachments in a discussion thread
- `moodle_get_announcements` — recent announcements across courses
- `moodle_sync_course` — incremental local sync for a course

## Development

```bash
uv sync
uv run pytest -v
```

## Privacy & Security

- Read-only by design (never submits assignments, posts to forums, or modifies Moodle state).
- Session cookies and optional credentials are stored strictly outside your working directory in `~/.config/moodle-cli/` (`0700` directory, `0600` files).
- Run `moodle auth logout` to wipe stored session cookies and credentials.

## License

MIT
