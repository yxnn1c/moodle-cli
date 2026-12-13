"""Thin MCP server exposing the MoodleClient over stdio (and optional streamable HTTP)."""

from __future__ import annotations

from pathlib import Path
from typing import Any

from mcp.server import MCPServer

from .client import MoodleClient
from .sync import sync_course


def create_mcp_server() -> MCPServer:
    mcp = MCPServer(
        name="moodle",
        instructions=(
            "Read-only Moodle assistant for courses, deadlines, assignments, pages, folders, "
            "forums, announcements, and incremental local course sync. "
            "If authentication fails, tell the user to run 'moodle auth login' in their terminal."
        ),
    )

    @mcp.tool()
    def moodle_whoami(verify: bool = True) -> dict[str, Any]:
        """Return the currently authenticated Moodle user, site name, and session status."""
        with MoodleClient() as client:
            return client.whoami(verify=verify).model_dump()

    @mcp.tool()
    def moodle_list_courses(classification: str = "inprogress") -> list[dict[str, Any]]:
        """List enrolled Moodle courses.

        classification: one of 'inprogress', 'all', 'past', 'future', 'favourites', 'hidden'.
        """
        with MoodleClient() as client:
            return [c.model_dump() for c in client.list_courses(classification=classification)]

    @mcp.tool()
    def moodle_get_course(course_id: int) -> dict[str, Any]:
        """Fetch sections, activities, files, and descriptions for a Moodle course."""
        with MoodleClient() as client:
            return client.get_course(course_id).model_dump()

    @mcp.tool()
    def moodle_get_deadlines(
        days: int = 30,
        course_id: int | None = None,
        limit: int = 50,
        include_overdue: bool = True,
    ) -> list[dict[str, Any]]:
        """Fetch upcoming deadlines, assignments, and calendar events across courses."""
        with MoodleClient() as client:
            events = client.get_deadlines(
                days=days,
                course_id=course_id,
                limit=limit,
                include_overdue=include_overdue,
            )
            return [e.model_dump() for e in events]

    @mcp.tool()
    def moodle_get_assignment(cmid: int) -> dict[str, Any]:
        """Fetch detailed assignment description, due date, submission status, and attachment links."""
        with MoodleClient() as client:
            return client.get_assignment(cmid).model_dump()

    @mcp.tool()
    def moodle_get_page(cmid: int) -> dict[str, Any]:
        """Fetch a Moodle Page resource rendered as Markdown."""
        with MoodleClient() as client:
            return client.get_page(cmid).model_dump()

    @mcp.tool()
    def moodle_get_folder(cmid: int) -> dict[str, Any]:
        """List all files and nested subfolders inside a Moodle Folder module."""
        with MoodleClient() as client:
            return client.get_folder(cmid).model_dump()

    @mcp.tool()
    def moodle_list_forums(course_id: int) -> list[dict[str, Any]]:
        """List all forums (including announcements) in a Moodle course."""
        with MoodleClient() as client:
            return [f.model_dump() for f in client.list_forums(course_id)]

    @mcp.tool()
    def moodle_list_discussions(forum_cmid: int, limit: int = 20) -> list[dict[str, Any]]:
        """List recent discussion threads in a Moodle forum."""
        with MoodleClient() as client:
            return [d.model_dump() for d in client.list_discussions(forum_cmid, limit=limit)]

    @mcp.tool()
    def moodle_get_discussion(discussion_id: int) -> dict[str, Any]:
        """Read all posts and attachment links in a Moodle forum discussion."""
        with MoodleClient() as client:
            return client.get_discussion(discussion_id).model_dump()

    @mcp.tool()
    def moodle_get_announcements(
        course_id: int | None = None,
        limit: int = 15,
    ) -> list[dict[str, Any]]:
        """Fetch recent course announcements across one or all in-progress courses."""
        with MoodleClient() as client:
            return [d.model_dump() for d in client.get_announcements(course_id=course_id, limit=limit)]

    @mcp.tool()
    def moodle_sync_course(
        course_id: int,
        output_dir: str = "./courses",
        dry_run: bool = False,
        include_forums: bool = False,
    ) -> dict[str, Any]:
        """Incrementally sync a course's files, folders, pages, and assignments to output_dir."""
        with MoodleClient() as client:
            report = sync_course(
                client,
                course_id,
                Path(output_dir).expanduser().resolve(),
                dry_run=dry_run,
                include_forums=include_forums,
            )
            return report.model_dump()

    return mcp


def run_mcp_server() -> None:
    server = create_mcp_server()
    server.run(transport="stdio")
