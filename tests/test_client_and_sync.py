"""End-to-end mocked HTTP tests for MoodleClient and incremental sync_course."""

from __future__ import annotations

import json
import time
from pathlib import Path

import httpx
import pytest

from moodle_cli.client import MoodleAuthError, MoodleClient
from moodle_cli.sync import sync_course

BASE = "https://moodle.example.edu"


class FakeMoodleServer:
    def __init__(self) -> None:
        self.login_count = 0
        self.file_downloads = 0
        self.expire_next_ajax = False

    def handler(self, request: httpx.Request) -> httpx.Response:
        path = request.url.path
        query = str(request.url.query)

        # Public config
        if path == "/lib/ajax/service.php" and "tool_mobile_get_public_config" in query:
            return httpx.Response(
                200,
                json=[{"error": False, "data": {"sitename": "Example University LMS"}}],
            )

        # Login page
        if path == "/login/index.php" and request.method == "GET":
            return httpx.Response(
                200,
                text='<form id="login"><input name="logintoken" value="tok_123"><input name="username"><input type="password" name="password"></form>',
                headers={"set-cookie": "MoodleSession=init_cookie; Path=/"},
            )

        if path == "/login/index.php" and request.method == "POST":
            body = request.content.decode("utf-8")
            if "password=secret" not in body or "logintoken=tok_123" not in body:
                return httpx.Response(
                    200,
                    text='<form id="login"><input name="password"><div class="loginerrors"><div class="alert">Invalid login</div></div></form>',
                )
            self.login_count += 1
            return httpx.Response(
                303,
                headers={
                    "location": f"{BASE}/my/",
                    "set-cookie": f"MoodleSession=auth_cookie_{self.login_count}; Path=/",
                },
            )

        if path == "/my/":
            return httpx.Response(
                200,
                text='<script>M.cfg = {"sesskey":"SESS_OK","userId":42};</script><div class="usermenu"><img class="userpicture" title="Alice Example"></div>',
            )

        # Authenticated AJAX
        if path == "/lib/ajax/service.php" and request.method == "POST":
            if self.expire_next_ajax:
                self.expire_next_ajax = False
                return httpx.Response(
                    200,
                    json=[
                        {
                            "error": True,
                            "exception": {"errorcode": "servicerequireslogin", "message": "Session expired"},
                        }
                    ],
                )
            payload = json.loads(request.content.decode("utf-8"))
            method = payload[0]["methodname"]
            if method == "core_course_get_enrolled_courses_by_timeline_classification":
                return httpx.Response(
                    200,
                    json=[
                        {
                            "error": False,
                            "data": {
                                "courses": [
                                    {
                                        "id": 77,
                                        "fullname": "Datenbanken (WS 26/27)",
                                        "shortname": "DB-WS26",
                                        "coursecategory": "Informatik",
                                        "viewurl": f"{BASE}/course/view.php?id=77",
                                        "progress": 40,
                                        "isfavourite": True,
                                    }
                                ]
                            },
                        }
                    ],
                )
            if method == "core_calendar_get_action_events_by_timesort":
                due = int(time.time()) + 3 * 86400
                return httpx.Response(
                    200,
                    json=[
                        {
                            "error": False,
                            "data": {
                                "events": [
                                    {
                                        "id": 8801,
                                        "name": "Übungsblatt 1 ist fällig",
                                        "modulename": "assign",
                                        "timesort": due,
                                        "url": f"{BASE}/mod/assign/view.php?id=503",
                                        "course": {"id": 77, "fullname": "Datenbanken (WS 26/27)"},
                                    }
                                ]
                            },
                        }
                    ],
                )
            if method == "core_calendar_get_calendar_upcoming_view":
                return httpx.Response(200, json=[{"error": False, "data": {"events": []}}])

        # Course view
        if path == "/course/view.php":
            return httpx.Response(
                200,
                text=f"""
                <div class="page-header-headings"><h1>Datenbanken (WS 26/27)</h1></div>
                <ul>
                  <li class="section course-section" data-sectionid="1" data-number="1">
                    <h3 class="sectionname">Woche 1</h3>
                    <ul>
                      <li id="module-502" class="activity resource modtype_resource" data-id="502">
                        <a class="aalink" href="{BASE}/mod/resource/view.php?id=502"><span class="instancename">Folien 01</span></a>
                      </li>
                      <li id="module-503" class="activity assign modtype_assign" data-id="503">
                        <a class="aalink" href="{BASE}/mod/assign/view.php?id=503"><span class="instancename">Übungsblatt 1</span></a>
                      </li>
                      <li id="module-504" class="activity page modtype_page" data-id="504">
                        <a class="aalink" href="{BASE}/mod/page/view.php?id=504"><span class="instancename">Infos</span></a>
                      </li>
                    </ul>
                  </li>
                </ul>
                """,
            )

        if path == "/mod/resource/view.php":
            return httpx.Response(
                303,
                headers={"location": f"{BASE}/pluginfile.php/10/mod_resource/content/1/folien01.pdf"},
            )

        if path == "/mod/assign/view.php":
            return httpx.Response(
                200,
                text=f"""
                <div class="page-header-headings"><h1>Übungsblatt 1</h1></div>
                <div role="main">
                  <div class="activity-description">
                    <p>Löse Aufgabe 1.</p>
                    <a href="{BASE}/pluginfile.php/10/mod_assign/intro/blatt1.pdf">blatt1.pdf</a>
                  </div>
                </div>
                """,
            )

        if path == "/mod/page/view.php":
            return httpx.Response(
                200,
                text='<div class="page-header-headings"><h1>Infos</h1></div><div role="main"><div class="box generalbox"><p>Raum 201</p></div></div>',
            )

        if path.startswith("/pluginfile.php/"):
            data = b"%PDF-1.4 fake pdf bytes for " + path.encode()
            headers = {
                "content-type": "application/pdf",
                "etag": f'"etag-{path.rsplit("/", 1)[-1]}"',
                "content-length": str(len(data)),
            }
            if request.method == "HEAD":
                return httpx.Response(200, headers=headers)
            self.file_downloads += 1
            return httpx.Response(200, content=data, headers=headers)

        return httpx.Response(404, text="not found")


def test_login_courses_deadlines_and_relogin(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("MOODLE_CLI_CONFIG_DIR", str(tmp_path / "cfg"))
    server = FakeMoodleServer()
    http = httpx.Client(transport=httpx.MockTransport(server.handler), follow_redirects=True)

    with MoodleClient(base_url=BASE, http_client=http) as client:
        with pytest.raises(MoodleAuthError):
            client.login("alice", "wrong")

        info = client.login("alice", "secret", save_pw=True)
        assert info.logged_in is True
        assert info.fullname == "Alice Example"
        assert info.site_name == "Example University LMS"

        courses = client.list_courses()
        assert len(courses) == 1
        assert courses[0].id == 77
        assert courses[0].is_favourite is True

        # Simulate expired session -> transparent auto-relogin
        server.expire_next_ajax = True
        deadlines = client.get_deadlines(days=14)
        assert server.login_count == 2
        assert len(deadlines) == 1
        assert deadlines[0].cmid == 503
        assert deadlines[0].course_id == 77


def test_incremental_sync_and_dry_run(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("MOODLE_CLI_CONFIG_DIR", str(tmp_path / "cfg"))
    server = FakeMoodleServer()
    http = httpx.Client(transport=httpx.MockTransport(server.handler), follow_redirects=True)

    with MoodleClient(base_url=BASE, http_client=http) as client:
        client.login("alice", "secret")

        # Dry run touches nothing
        dry = sync_course(client, 77, tmp_path / "courses", dry_run=True)
        assert dry.dry_run is True
        assert not (tmp_path / "courses").exists()
        assert server.file_downloads == 0

        # First real sync downloads 2 PDFs + writes 2 markdown files
        rep1 = sync_course(client, 77, tmp_path / "courses")
        assert rep1.downloaded == 2
        assert rep1.written == 2
        assert rep1.failed == 0
        assert server.file_downloads == 2

        course_dir = Path(rep1.output_dir)
        assert (course_dir / "01-Woche 1" / "folien01.pdf").exists()
        assert (course_dir / "01-Woche 1" / "Übungsblatt 1" / "assignment.md").exists()
        assert (course_dir / "01-Woche 1" / "Übungsblatt 1" / "blatt1.pdf").exists()
        assert (course_dir / "01-Woche 1" / "Infos.md").exists()

        # Second sync skips everything via ETag + unchanged markdown
        rep2 = sync_course(client, 77, tmp_path / "courses")
        assert rep2.downloaded == 0
        assert rep2.written == 0
        assert rep2.skipped == 4
        assert server.file_downloads == 2
