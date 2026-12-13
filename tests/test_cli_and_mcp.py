"""Tests for Typer CLI help and MCPServer tool registration."""

from __future__ import annotations

import asyncio

from typer.testing import CliRunner

from moodle_cli.cli import app
from moodle_cli.mcp_server import create_mcp_server

runner = CliRunner()


def test_cli_help() -> None:
    result = runner.invoke(app, ["--help"])
    assert result.exit_code == 0
    for cmd in ("auth", "courses", "course", "deadlines", "assignment", "sync", "mcp"):
        assert cmd in result.stdout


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
