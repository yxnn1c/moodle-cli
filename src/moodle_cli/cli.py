"""Typer CLI for moodle-cli (human-friendly Rich tables + --json output + MCP subcommand)."""

from __future__ import annotations

import json
import sys
from datetime import datetime, timezone, tzinfo
from pathlib import Path
from typing import Annotated, Any
from zoneinfo import ZoneInfo, ZoneInfoNotFoundError

import typer
from rich.console import Console
from rich.markdown import Markdown
from rich.panel import Panel
from rich.table import Table

from .client import MoodleAuthError, MoodleClient, MoodleError
from .config import clear_session, default_download_dir, get_config_dir, load_config
from .mcp_server import run_mcp_server
from .sync import sync_course

app = typer.Typer(
    name="moodle",
    help="CLI & MCP server for interacting with Moodle (courses, deadlines, forums, file sync).",
    no_args_is_help=True,
)
auth_app = typer.Typer(help="Authenticate with your Moodle instance and manage sessions.", no_args_is_help=True)
app.add_typer(auth_app, name="auth")

console = Console()
err_console = Console(stderr=True)


def _emit_json(data: Any) -> None:
    if hasattr(data, "model_dump"):
        payload = data.model_dump()
    elif isinstance(data, list):
        payload = [x.model_dump() if hasattr(x, "model_dump") else x for x in data]
    else:
        payload = data
    sys.stdout.write(json.dumps(payload, indent=2, ensure_ascii=False) + "\n")


def _die(msg: str, code: int = 1) -> None:
    err_console.print(f"[red]Error:[/red] {msg}")
    raise typer.Exit(code=code)


def _resolve_timezone(tz_name: str | None = None) -> tzinfo:
    """Resolve an explicit IANA timezone or auto-detect the user's local system timezone."""
    if tz_name:
        try:
            return ZoneInfo(tz_name)
        except ZoneInfoNotFoundError:
            _die(f"Unknown timezone '{tz_name}'. Use an IANA name like 'Europe/Berlin' or 'UTC'.")
    return datetime.now().astimezone().tzinfo or timezone.utc


def _format_relative(dt: datetime, now: datetime) -> tuple[str, bool]:
    """Return a compact human-readable relative delta and whether dt is in the past."""
    delta_secs = int((dt - now).total_seconds())
    is_past = delta_secs < 0
    secs = abs(delta_secs)

    if secs < 60:
        label = "just now" if is_past else "<1m"
    elif secs < 3600:
        mins = secs // 60
        label = f"{mins}m ago" if is_past else f"in {mins}m"
    elif secs < 86400:
        hours = secs // 3600
        mins = (secs % 3600) // 60
        span = f"{hours}h {mins}m" if hours < 6 and mins else f"{hours}h"
        label = f"{span} ago" if is_past else f"in {span}"
    else:
        days = secs // 86400
        hours = (secs % 86400) // 3600
        span = f"{days}d {hours}h" if days < 7 and hours else f"{days}d"
        label = f"{span} ago" if is_past else f"in {span}"
    return label, is_past


def _format_due_datetime(
    due_timestamp: int | None,
    due_at: str | None,
    *,
    tz: tzinfo | None = None,
    now: datetime | None = None,
) -> tuple[str, str, bool, bool]:
    """Format a deadline into the user's timezone.

    Returns (formatted_date, relative_text, is_overdue, is_soon).
    """
    target_tz = tz or _resolve_timezone()
    ref_now = (now or datetime.now(timezone.utc)).astimezone(target_tz)

    dt: datetime | None = None
    if due_timestamp is not None:
        dt = datetime.fromtimestamp(due_timestamp, tz=timezone.utc).astimezone(target_tz)
    elif due_at:
        try:
            parsed = datetime.fromisoformat(due_at)
            if parsed.tzinfo is None:
                parsed = parsed.replace(tzinfo=timezone.utc)
            dt = parsed.astimezone(target_tz)
        except ValueError:
            return due_at, "-", False, False

    if dt is None:
        return "-", "-", False, False

    tz_abbr = dt.tzname() or ""
    tz_suffix = f" {tz_abbr}" if tz_abbr else ""
    if dt.year == ref_now.year:
        formatted = f"{dt.strftime('%a, %d %b, %H:%M')}{tz_suffix}"
    else:
        formatted = f"{dt.strftime('%a, %d %b %Y, %H:%M')}{tz_suffix}"

    rel, is_past = _format_relative(dt, ref_now)
    is_soon = not is_past and (dt - ref_now).total_seconds() <= 48 * 3600
    return formatted, rel, is_past, is_soon


@auth_app.command("login")
def auth_login(
    url: Annotated[str | None, typer.Option("--url", help="Moodle base URL")] = None,
    username: Annotated[str | None, typer.Option("--username", "-u", help="Moodle username")] = None,
    save_password: Annotated[
        bool,
        typer.Option(
            "--save-password/--no-save-password",
            help="Store password locally (0600) for automatic session refresh when MoodleSession expires.",
        ),
    ] = False,
    json_out: Annotated[bool, typer.Option("--json", help="Output JSON")] = False,
) -> None:
    """Log in to Moodle with username and password (session cookie + sesskey)."""
    cfg = load_config()
    target_url = url or cfg.base_url
    if not url and not json_out:
        if target_url:
            target_url = typer.prompt("Moodle URL", default=target_url)
        else:
            target_url = typer.prompt("Moodle URL (e.g. https://moodle.example.edu)")
    if not target_url:
        _die("Moodle URL is required. Pass --url or set MOODLE_URL.")

    user = username or cfg.username
    if not user:
        user = typer.prompt("Username")

    password = typer.prompt("Password", hide_input=True)

    try:
        with MoodleClient(base_url=target_url, auto_relogin=False) as client:
            info = client.login(user, password, save_pw=save_password)
    except MoodleError as exc:
        _die(str(exc))

    if json_out:
        _emit_json(info)
        return

    name_part = f" ({info.fullname})" if info.fullname else ""
    site_part = f" — {info.site_name}" if info.site_name else ""
    console.print(f"[green]Logged in[/green] as [bold]{info.username}[/bold]{name_part}{site_part}")
    console.print(f"Session stored in [dim]{get_config_dir() / 'session.json'}[/dim] (mode 0600)")
    if save_password:
        console.print("[dim]Auto-relogin enabled (credentials stored with mode 0600).[/dim]")


@auth_app.command("status")
def auth_status(
    verify: Annotated[bool, typer.Option("--verify/--no-verify", help="Verify session against Moodle live")] = True,
    json_out: Annotated[bool, typer.Option("--json", help="Output JSON")] = False,
) -> None:
    """Show current Moodle authentication status."""
    try:
        with MoodleClient() as client:
            info = client.whoami(verify=verify)
    except MoodleAuthError as exc:
        if json_out:
            _emit_json({"logged_in": False, "error": str(exc)})
            raise typer.Exit(code=1)
        _die(str(exc))
    except MoodleError as exc:
        _die(str(exc))

    if json_out:
        _emit_json(info)
        return

    status_str = "[green]Active[/green]" if info.logged_in else "[yellow]Not logged in[/yellow]"
    console.print(f"Status:   {status_str}")
    console.print(f"Site:     {info.site_name or '-'} ({info.base_url})")
    console.print(f"User:     {info.fullname or '-'} ({info.username or '-'})")
    if info.user_id:
        console.print(f"User ID:  {info.user_id}")


@auth_app.command("logout")
def auth_logout() -> None:
    """Clear stored Moodle session cookies and saved credentials."""
    clear_session()
    console.print("[green]Cleared stored Moodle session and credentials.[/green]")


@app.command("courses")
def cmd_courses(
    classification: Annotated[
        str,
        typer.Option(
            "--filter",
            "-f",
            help="Course classification: inprogress, all, past, future, favourites, hidden",
        ),
    ] = "inprogress",
    json_out: Annotated[bool, typer.Option("--json", help="Output JSON")] = False,
) -> None:
    """List enrolled Moodle courses."""
    try:
        with MoodleClient() as client:
            courses = client.list_courses(classification=classification)
    except MoodleError as exc:
        _die(str(exc))

    if json_out:
        _emit_json(courses)
        return

    if not courses:
        console.print(f"[yellow]No courses found for filter '{classification}'. Try --filter all.[/yellow]")
        return

    table = Table(title=f"Moodle Courses ({classification})")
    table.add_column("ID", style="cyan", justify="right")
    table.add_column("Course", style="bold")
    table.add_column("Category", style="dim")
    table.add_column("Progress", justify="right")
    for c in courses:
        prog = f"{c.progress:.0f}%" if c.progress is not None else "-"
        star = "★ " if c.is_favourite else ""
        table.add_row(str(c.id), f"{star}{c.fullname}", c.category or "-", prog)
    console.print(table)


@app.command("course")
def cmd_course(
    course_id: Annotated[int, typer.Argument(help="Moodle course ID")],
    json_out: Annotated[bool, typer.Option("--json", help="Output JSON")] = False,
) -> None:
    """Show sections, activities, files, and assignments in a course."""
    try:
        with MoodleClient() as client:
            course = client.get_course(course_id)
    except MoodleError as exc:
        _die(str(exc))

    if json_out:
        _emit_json(course)
        return

    console.print(Panel(f"[bold]{course.fullname}[/bold]\n[dim]{course.url}[/dim]", title=f"Course #{course.id}"))
    for sec in course.sections:
        if not sec.modules and not sec.files and not sec.summary:
            continue
        console.print(f"\n[bold cyan]{sec.section_num:02d}. {sec.name}[/bold cyan]")
        if sec.summary:
            console.print(f"[dim]{sec.summary[:240]}[/dim]")
        for f in sec.files:
            console.print(f"  [green]file[/green]  {f.name}")
        for m in sec.modules:
            vis = "" if m.visible else " [dim](hidden)[/dim]"
            console.print(f"  [magenta]{m.modname:<10}[/magenta] [dim]cmid={m.cmid:<6}[/dim] {m.name}{vis}")


@app.command("deadlines")
def cmd_deadlines(
    days: Annotated[int, typer.Option("--days", "-d", help="Lookahead window in days")] = 30,
    course_id: Annotated[int | None, typer.Option("--course", "-c", help="Filter by course ID")] = None,
    limit: Annotated[int, typer.Option("--limit", "-n", help="Maximum events")] = 50,
    include_overdue: Annotated[bool, typer.Option("--overdue/--no-overdue", help="Include overdue items")] = True,
    tz_name: Annotated[
        str | None,
        typer.Option("--tz", help="Override timezone (IANA name, e.g. Europe/Berlin). Defaults to system timezone."),
    ] = None,
    json_out: Annotated[bool, typer.Option("--json", help="Output JSON")] = False,
) -> None:
    """List upcoming deadlines, assignments, and calendar events."""
    try:
        with MoodleClient() as client:
            events = client.get_deadlines(
                days=days,
                course_id=course_id,
                limit=limit,
                include_overdue=include_overdue,
            )
    except MoodleError as exc:
        _die(str(exc))

    if json_out:
        _emit_json(events)
        return

    if not events:
        console.print(f"[green]No upcoming deadlines in the next {days} days.[/green]")
        return

    local_tz = _resolve_timezone(tz_name)
    now_local = datetime.now(timezone.utc).astimezone(local_tz)
    tz_label = now_local.tzname() or str(local_tz)

    table = Table(title=f"Upcoming Deadlines (next {days} days · {tz_label})")
    table.add_column("Due", style="cyan", no_wrap=True)
    table.add_column("In", no_wrap=True)
    table.add_column("Course")
    table.add_column("Activity", style="bold")
    table.add_column("Type", style="magenta")
    table.add_column("CMID", justify="right", style="dim")
    for ev in events:
        due_str, rel_str, is_past, is_soon = _format_due_datetime(
            ev.due_timestamp, ev.due_at, tz=local_tz, now=now_local
        )
        is_overdue = ev.overdue or is_past
        if is_overdue:
            due_cell = f"[red]{due_str}[/red]"
            rel_cell = f"[bold red]OVERDUE ({rel_str})[/bold red]"
        elif is_soon:
            due_cell = f"[yellow]{due_str}[/yellow]"
            rel_cell = f"[yellow]{rel_str}[/yellow]"
        else:
            due_cell = due_str
            rel_cell = f"[dim]{rel_str}[/dim]"
        table.add_row(
            due_cell,
            rel_cell,
            ev.course_name or (str(ev.course_id) if ev.course_id else "-"),
            ev.name,
            ev.modname or "-",
            str(ev.cmid) if ev.cmid else "-",
        )
    console.print(table)


@app.command("assignment")
def cmd_assignment(
    cmid: Annotated[int, typer.Argument(help="Assignment course-module ID (cmid)")],
    json_out: Annotated[bool, typer.Option("--json", help="Output JSON")] = False,
) -> None:
    """Inspect a Moodle assignment's description, due date, status, and attachments."""
    try:
        with MoodleClient() as client:
            detail = client.get_assignment(cmid)
    except MoodleError as exc:
        _die(str(exc))

    if json_out:
        _emit_json(detail)
        return

    meta_lines = [f"[dim]{detail.url}[/dim]"]
    if detail.due_date:
        meta_lines.append(f"[bold]Due:[/bold] {detail.due_date}")
    if detail.time_remaining:
        meta_lines.append(f"[bold]Remaining:[/bold] {detail.time_remaining}")
    if detail.submission_status:
        meta_lines.append(f"[bold]Submission:[/bold] {detail.submission_status}")
    if detail.grading_status:
        meta_lines.append(f"[bold]Grading:[/bold] {detail.grading_status}")
    console.print(Panel("\n".join(meta_lines), title=detail.title))

    if detail.description:
        console.print(Markdown(detail.description))
    if detail.attachments:
        console.print("\n[bold]Attachments:[/bold]")
        for att in detail.attachments:
            console.print(f"  - {att.name}  [dim]{att.url}[/dim]")


@app.command("page")
def cmd_page(
    cmid: Annotated[int, typer.Argument(help="Page course-module ID (cmid)")],
    json_out: Annotated[bool, typer.Option("--json", help="Output JSON")] = False,
) -> None:
    """Read a Moodle Page module as Markdown."""
    try:
        with MoodleClient() as client:
            page = client.get_page(cmid)
    except MoodleError as exc:
        _die(str(exc))

    if json_out:
        _emit_json(page)
        return

    console.print(Panel(f"[dim]{page.url}[/dim]", title=page.title))
    if page.content_markdown:
        console.print(Markdown(page.content_markdown))


@app.command("folder")
def cmd_folder(
    cmid: Annotated[int, typer.Argument(help="Folder course-module ID (cmid)")],
    json_out: Annotated[bool, typer.Option("--json", help="Output JSON")] = False,
) -> None:
    """List files inside a Moodle Folder module."""
    try:
        with MoodleClient() as client:
            folder = client.get_folder(cmid)
    except MoodleError as exc:
        _die(str(exc))

    if json_out:
        _emit_json(folder)
        return

    table = Table(title=f"{folder.title} (cmid={folder.cmid})")
    table.add_column("Subfolder", style="dim")
    table.add_column("File", style="bold")
    table.add_column("URL", style="dim")
    for f in folder.files:
        table.add_row(f.subfolder or ".", f.name, f.url)
    console.print(table)


@app.command("forums")
def cmd_forums(
    course_id: Annotated[int, typer.Argument(help="Moodle course ID")],
    json_out: Annotated[bool, typer.Option("--json", help="Output JSON")] = False,
) -> None:
    """List all forums in a course."""
    try:
        with MoodleClient() as client:
            forums = client.list_forums(course_id)
    except MoodleError as exc:
        _die(str(exc))

    if json_out:
        _emit_json(forums)
        return

    if not forums:
        console.print("[yellow]No forums found in this course.[/yellow]")
        return

    table = Table(title=f"Forums (Course #{course_id})")
    table.add_column("CMID", style="cyan", justify="right")
    table.add_column("Name", style="bold")
    table.add_column("Announcements")
    for f in forums:
        table.add_row(str(f.cmid), f.name, "yes" if f.is_announcements else "-")
    console.print(table)


@app.command("forum")
def cmd_forum(
    forum_cmid: Annotated[int, typer.Argument(help="Forum course-module ID (cmid)")],
    limit: Annotated[int, typer.Option("--limit", "-n", help="Max discussions")] = 20,
    json_out: Annotated[bool, typer.Option("--json", help="Output JSON")] = False,
) -> None:
    """List discussions inside a forum."""
    try:
        with MoodleClient() as client:
            discussions = client.list_discussions(forum_cmid, limit=limit)
    except MoodleError as exc:
        _die(str(exc))

    if json_out:
        _emit_json(discussions)
        return

    if not discussions:
        console.print("[yellow]No discussions found.[/yellow]")
        return

    table = Table(title=f"Forum Discussions (cmid={forum_cmid})")
    table.add_column("ID", style="cyan", justify="right")
    table.add_column("Subject", style="bold")
    table.add_column("Author")
    table.add_column("Last Post", style="dim")
    table.add_column("Replies", justify="right")
    for d in discussions:
        pin = "📌 " if d.pinned else ""
        table.add_row(
            str(d.id),
            f"{pin}{d.subject}",
            d.author or "-",
            d.last_post or d.created or "-",
            str(d.replies) if d.replies is not None else "-",
        )
    console.print(table)


@app.command("discussion")
def cmd_discussion(
    discussion_id: Annotated[int, typer.Argument(help="Forum discussion ID (d=...)")],
    json_out: Annotated[bool, typer.Option("--json", help="Output JSON")] = False,
) -> None:
    """Read all posts in a forum discussion."""
    try:
        with MoodleClient() as client:
            detail = client.get_discussion(discussion_id)
    except MoodleError as exc:
        _die(str(exc))

    if json_out:
        _emit_json(detail)
        return

    console.print(Panel(f"[bold]{detail.subject}[/bold]\n[dim]{detail.url}[/dim]", title=f"Discussion #{detail.id}"))
    for post in detail.posts:
        meta = " — ".join(x for x in (post.author, post.created) if x)
        console.print(f"\n[bold cyan]{post.subject or detail.subject}[/bold cyan]  [dim]{meta}[/dim]")
        if post.body_markdown:
            console.print(Markdown(post.body_markdown))
        for att in post.attachments:
            console.print(f"  [green]attachment:[/green] {att.name}  [dim]{att.url}[/dim]")


@app.command("announcements")
def cmd_announcements(
    course_id: Annotated[int | None, typer.Option("--course", "-c", help="Filter by course ID")] = None,
    limit: Annotated[int, typer.Option("--limit", "-n", help="Maximum announcements")] = 15,
    json_out: Annotated[bool, typer.Option("--json", help="Output JSON")] = False,
) -> None:
    """List recent announcements across enrolled courses."""
    try:
        with MoodleClient() as client:
            items = client.get_announcements(course_id=course_id, limit=limit)
    except MoodleError as exc:
        _die(str(exc))

    if json_out:
        _emit_json(items)
        return

    if not items:
        console.print("[yellow]No announcements found.[/yellow]")
        return

    table = Table(title="Recent Announcements")
    table.add_column("ID", style="cyan", justify="right")
    table.add_column("Course")
    table.add_column("Subject", style="bold")
    table.add_column("Author")
    table.add_column("Date", style="dim")
    for d in items:
        table.add_row(
            str(d.id),
            d.course_name or "-",
            d.subject,
            d.author or "-",
            d.last_post or d.created or "-",
        )
    console.print(table)


@app.command("download")
def cmd_download(
    target: Annotated[str, typer.Argument(help="Direct Moodle URL or resource cmid")],
    out: Annotated[
        Path | None,
        typer.Option(
            "--out",
            "-o",
            help="Output file or directory (defaults to your OS Downloads folder or MOODLE_DOWNLOAD_DIR)",
        ),
    ] = None,
    json_out: Annotated[bool, typer.Option("--json", help="Output JSON")] = False,
) -> None:
    """Download a single Moodle file by URL or resource cmid."""
    try:
        with MoodleClient() as client:
            if target.isdigit():
                att = client.resolve_resource(int(target))
                if not att:
                    _die(f"Could not resolve a downloadable file for resource cmid={target}.")
                download_url = att.url
            else:
                download_url = target
            use_default_dir = out is None
            raw_out = out if out is not None else default_download_dir()
            dest = raw_out.expanduser().resolve()
            if use_default_dir or (dest.exists() and dest.is_dir()) or str(raw_out).endswith("/"):
                dest.mkdir(parents=True, exist_ok=True)
                target_path = dest
            else:
                target_path = dest
            saved, nbytes, meta = client.download_file(download_url, target_path)
    except MoodleError as exc:
        _die(str(exc))

    result = {"path": str(saved), "bytes": nbytes, "url": download_url, "meta": meta}
    if json_out:
        _emit_json(result)
        return
    console.print(f"[green]Saved[/green] {saved} ({nbytes:,} bytes)")


@app.command("sync")
def cmd_sync(
    course_id: Annotated[int | None, typer.Argument(help="Course ID to sync (omit with --all)")] = None,
    sync_all: Annotated[bool, typer.Option("--all", help="Sync all in-progress courses")] = False,
    out: Annotated[Path, typer.Option("--out", "-o", help="Destination directory for synced courses")] = Path("./courses"),
    dry_run: Annotated[bool, typer.Option("--dry-run", help="Preview changes without downloading")] = False,
    force: Annotated[bool, typer.Option("--force", help="Re-download all files even if unchanged")] = False,
    check_remote: Annotated[
        bool,
        typer.Option("--remote-check/--no-remote-check", help="Check ETag/Last-Modified via HEAD before skipping"),
    ] = True,
    include_forums: Annotated[bool, typer.Option("--include-forums", help="Also export forum discussions as Markdown")] = False,
    json_out: Annotated[bool, typer.Option("--json", help="Output JSON")] = False,
) -> None:
    """Incrementally sync course files, folders, pages, and assignments to local disk."""
    if course_id is None and not sync_all:
        _die("Provide a <course_id> or pass --all to sync all in-progress courses.")

    dest_root = out.expanduser().resolve()
    reports = []
    try:
        with MoodleClient() as client:
            ids = [course_id] if course_id is not None else [c.id for c in client.list_courses(classification="inprogress")]
            for cid in ids:
                report = sync_course(
                    client,
                    cid,
                    dest_root,
                    dry_run=dry_run,
                    force=force,
                    check_remote=check_remote,
                    include_forums=include_forums,
                )
                reports.append(report)
    except MoodleError as exc:
        _die(str(exc))

    if json_out:
        _emit_json(reports if sync_all else reports[0])
        return

    for rep in reports:
        mode = " [yellow](dry-run)[/yellow]" if rep.dry_run else ""
        console.print(
            f"[bold]{rep.course_name}[/bold]{mode} -> [dim]{rep.output_dir}[/dim]  "
            f"[green]downloaded={rep.downloaded}[/green] [cyan]written={rep.written}[/cyan] "
            f"[dim]skipped={rep.skipped}[/dim] [red]failed={rep.failed}[/red]"
        )
        for act in rep.actions:
            if act.status == "skipped":
                continue
            color = {"downloaded": "green", "written": "cyan", "dry_run": "yellow", "failed": "red"}.get(act.status, "white")
            extra = f" ({act.detail})" if act.detail else ""
            console.print(f"  [{color}]{act.status:<10}[/{color}] {act.path}{extra}")


@app.command("mcp")
def cmd_mcp() -> None:
    """Start the Moodle MCP server over stdio."""
    run_mcp_server()
