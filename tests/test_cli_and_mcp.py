"""Tests for Typer CLI help and MCPServer tool registration."""

from __future__ import annotations

import asyncio
from datetime import datetime, timezone
from zoneinfo import ZoneInfo

from typer.testing import CliRunner

from moodle_cli.cli import _format_due_datetime, _resolve_timezone, app
from moodle_cli.mcp_server import create_mcp_server

runner = CliRunner()


def test_cli_help() -> None:
    result = runner.invoke(app, ["--help"])
    assert result.exit_code == 0
    for cmd in ("auth", "courses", "course", "deadlines", "assignment", "sync", "mcp"):
        assert cmd in result.stdout


def test_deadline_date_formatting_and_timezones() -> None:
    berlin = ZoneInfo("Europe/Berlin")
    ny = ZoneInfo("America/New_York")
    now_utc = datetime(2026, 12, 13, 17, 50, tzinfo=timezone.utc)

    # 2026-12-17 11:40 UTC == 12:40 CET (Berlin) == 06:40 EST (New York)
    due_ts = int(datetime(2026, 12, 17, 11, 40, tzinfo=timezone.utc).timestamp())

    formatted_de, rel_de, is_past_de, is_soon_de = _format_due_datetime(
        due_ts, None, tz=berlin, now=now_utc
    )
    assert formatted_de == "Thu, 17 Dec, 12:40 CET"
    assert rel_de == "in 3d 17h"
    assert is_past_de is False
    assert is_soon_de is False

    formatted_ny, _, _, _ = _format_due_datetime(due_ts, None, tz=ny, now=now_utc)
    assert formatted_ny == "Thu, 17 Dec, 06:40 EST"

    # Next year includes the year explicitly
    next_year_ts = int(datetime(2027, 1, 15, 8, 0, tzinfo=timezone.utc).timestamp())
    formatted_next, rel_next, _, _ = _format_due_datetime(
        next_year_ts, None, tz=berlin, now=now_utc
    )
    assert formatted_next == "Fri, 15 Jan 2027, 09:00 CET"
    assert rel_next == "in 32d"

    # Overdue detection
    past_ts = int(datetime(2026, 12, 13, 15, 50, tzinfo=timezone.utc).timestamp())
    _, rel_past, is_past, is_soon = _format_due_datetime(past_ts, None, tz=berlin, now=now_utc)
    assert rel_past == "2h ago"
    assert is_past is True
    assert is_soon is False

    # Soon (<48h) detection
    soon_ts = int(datetime(2026, 12, 14, 17, 50, tzinfo=timezone.utc).timestamp())
    _, rel_soon, is_past_s, is_soon_s = _format_due_datetime(soon_ts, None, tz=berlin, now=now_utc)
    assert rel_soon == "in 1d"
    assert is_past_s is False
    assert is_soon_s is True

    # Auto-detect local timezone returns a valid tzinfo
    assert _resolve_timezone(None) is not None


def test_mcp_server_registers_all_tools() -> None:
    server = create_mcp_server()
    tools = asyncio.run(server.list_tools())
    names = {t.name for t in tools}
    expected = {
        "moodle_whoami",
        "moodle_list_courses",
        "moodle_get_course",
        "moodle_get_deadlines",
        "moodle_get_assignment",
        "moodle_get_page",
        "moodle_get_folder",
        "moodle_list_forums",
        "moodle_list_discussions",
        "moodle_get_discussion",
        "moodle_get_announcements",
        "moodle_sync_course",
    }
    assert expected.issubset(names)
