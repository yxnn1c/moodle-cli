"""Core Moodle client using authenticated MoodleSession cookies, AJAX RPC, and HTML parsers."""

from __future__ import annotations

import re
import time
from datetime import datetime, timezone
from email.message import Message
from pathlib import Path
from typing import Any
from urllib.parse import unquote, urljoin, urlparse

import httpx

from .config import (
    AppConfig,
    StoredSession,
    load_config,
    load_password,
    load_session,
    normalize_base_url,
    save_config,
    save_password,
    save_session,
)
from .models import (
    AssignmentDetail,
    Course,
    CourseDetail,
    DeadlineEvent,
    FileAttachment,
    FolderDetail,
    ForumDiscussionDetail,
    ForumDiscussionSummary,
    ForumSummary,
    PageDetail,
    UserInfo,
)
from .parsers import (
    extract_login_error,
    extract_logintoken,
    extract_moodle_cfg,
    extract_user_fullname,
    html_to_markdown,
    is_login_page,
    merge_course_details,
    parse_assignment_page,
    parse_course_page,
    parse_courseformat_state,
    parse_courses_fallback_html,
    parse_discussion_posts,
    parse_folder_module,
    parse_forum_discussions,
    parse_page_module,
    parse_resource_file_url,
    parse_url_module_target,
)

DEFAULT_USER_AGENT = "moodle-cli/0.1 (+https://github.com/yxnn1c/moodle-cli)"

_ANNOUNCEMENT_KEYWORDS = (
    "ankündig",
    "ankuendig",
    "announcement",
    "nachrichten",
    "news forum",
    "neuigkeiten",
)


class MoodleError(Exception):
    """Base error for Moodle operations."""


class MoodleAuthError(MoodleError):
    """Raised when authentication fails or the session is missing/expired."""


class MoodleAjaxError(MoodleError):
    """Raised when a Moodle AJAX webservice method returns an error."""

    def __init__(self, message: str, errorcode: str | None = None) -> None:
        super().__init__(message)
        self.errorcode = errorcode


def _ts_to_iso(ts: int | float | None) -> str | None:
    if not ts:
        return None
    try:
        return datetime.fromtimestamp(int(ts), tz=timezone.utc).astimezone().isoformat(timespec="seconds")
    except (ValueError, OSError, OverflowError):
        return None


def _filename_from_headers_or_url(headers: httpx.Headers, url: str) -> str:
    cd = headers.get("content-disposition")
    if cd:
        # Handle RFC 5987 filename*=UTF-8''... first
        m_ext = re.search(r"filename\*\s*=\s*(?:UTF-8''|utf-8'')([^;\r\n]+)", cd)
        if m_ext:
            candidate = unquote(m_ext.group(1).strip().strip('"'))
            if candidate:
                return Path(candidate).name
        msg = Message()
        msg["content-disposition"] = cd
        fname = msg.get_filename()
        if fname:
            return Path(unquote(fname)).name

    parsed = urlparse(url)
    seg = unquote(parsed.path.rsplit("/", 1)[-1]).strip()
    if seg and seg not in {"pluginfile.php", "view.php"}:
        return Path(seg).name
    return "download.bin"


class MoodleClient:
    """High-level read-only Moodle client backed by session cookies + AJAX + HTML."""

    def __init__(
        self,
        base_url: str | None = None,
        *,
        http_client: httpx.Client | None = None,
        auto_relogin: bool = True,
        persist_session: bool = True,
        timeout: float = 30.0,
    ) -> None:
        self.config: AppConfig = load_config()
        self.base_url: str = normalize_base_url(base_url or self.config.base_url)
        self.auto_relogin = auto_relogin
        self.persist_session = persist_session
        self._owns_client = http_client is None
        self.http: httpx.Client = http_client or httpx.Client(
            timeout=timeout,
            follow_redirects=True,
            headers={"User-Agent": DEFAULT_USER_AGENT},
        )
        self.session: StoredSession | None = None
        self._load_existing_session()

    def close(self) -> None:
        if self._owns_client:
            self.http.close()

    def __enter__(self) -> MoodleClient:
        return self

    def __exit__(self, *args: object) -> None:
        self.close()

    def _load_existing_session(self) -> None:
        stored = load_session()
        if stored and normalize_base_url(stored.base_url) == self.base_url:
            self.session = stored
            for k, v in stored.cookies.items():
                self.http.cookies.set(k, v)

    def _save_current_session(self) -> None:
        if not self.persist_session or not self.session:
            return
        self.session.cookies = {k: v for k, v in self.http.cookies.items()}
        save_session(self.session)

    def _public_site_name(self) -> str | None:
        try:
            resp = self.http.post(
                f"{self.base_url}/lib/ajax/service.php?sesskey=&info=tool_mobile_get_public_config",
                json=[{"index": 0, "methodname": "tool_mobile_get_public_config", "args": {}}],
                timeout=10.0,
            )
            data = resp.json()
            if isinstance(data, list) and data and not data[0].get("error"):
                return data[0].get("data", {}).get("sitename")
        except Exception:
            pass
        return None

    def _require_base_url(self) -> str:
        if not self.base_url:
            raise MoodleAuthError(
                "No Moodle URL configured. Run 'moodle auth login --url https://moodle.example.edu' or set MOODLE_URL."
            )
        return self.base_url

    def login(
        self,
        username: str,
        password: str,
        *,
        save_pw: bool = False,
    ) -> UserInfo:
        """Authenticate against Moodle's standard /login/index.php form."""
        self._require_base_url()
        self.http.cookies.clear()
        login_url = f"{self.base_url}/login/index.php"
        r_get = self.http.get(login_url)
        r_get.raise_for_status()

        logintoken = extract_logintoken(r_get.text)
        form_data = {
            "anchor": "",
            "username": username,
            "password": password,
        }
        if logintoken:
            form_data["logintoken"] = logintoken

        r_post = self.http.post(login_url, data=form_data)
        r_post.raise_for_status()

        if is_login_page(r_post.text, str(r_post.url)):
            err = extract_login_error(r_post.text) or "Invalid username or password."
            raise MoodleAuthError(f"Login failed: {err}")

        html = r_post.text
        cfg = extract_moodle_cfg(html)
        if not cfg.get("sesskey"):
            r_my = self.http.get(f"{self.base_url}/my/")
            r_my.raise_for_status()
            if is_login_page(r_my.text, str(r_my.url)):
                raise MoodleAuthError("Login succeeded initially, but /my/ redirected back to login.")
            html = r_my.text
            cfg = extract_moodle_cfg(html)

        sesskey = str(cfg.get("sesskey") or "")
        if not sesskey:
            raise MoodleAuthError("Could not extract Moodle sesskey after login.")

        user_id_raw = cfg.get("userId")
        user_id = int(user_id_raw) if isinstance(user_id_raw, int) or (isinstance(user_id_raw, str) and user_id_raw.isdigit()) else None
        fullname = extract_user_fullname(html)
        site_name = self._public_site_name()

        self.session = StoredSession(
            base_url=self.base_url,
            username=username,
            sesskey=sesskey,
            user_id=user_id,
            fullname=fullname,
            site_name=site_name,
            cookies={k: v for k, v in self.http.cookies.items()},
        )

        if self.persist_session:
            save_session(self.session)
            self.config.base_url = self.base_url
            self.config.username = username
            self.config.save_password = save_pw or self.config.save_password
            save_config(self.config)
            if save_pw:
                save_password(password)

        return UserInfo(
            base_url=self.base_url,
            site_name=site_name,
            logged_in=True,
            user_id=user_id,
            username=username,
            fullname=fullname,
        )

    def _relogin_from_saved(self) -> bool:
        if not self.auto_relogin:
            return False
        username = (self.session.username if self.session else None) or self.config.username
        password = load_password()
        if not username or not password:
            return False
        self.login(username, password, save_pw=False)
        return True

    def _ensure_session(self) -> StoredSession:
        self._require_base_url()
        if self.session and self.session.sesskey and self.http.cookies:
            return self.session
        if self._relogin_from_saved() and self.session:
            return self.session
        raise MoodleAuthError(
            "Not logged in. Run 'moodle auth login' or set MOODLE_USERNAME and MOODLE_PASSWORD."
        )

    def _get_page(self, path_or_url: str, *, _retried: bool = False) -> httpx.Response:
        self._ensure_session()
        url = urljoin(f"{self.base_url}/", path_or_url.lstrip("/")) if not path_or_url.startswith(("http://", "https://")) else path_or_url
        resp = self.http.get(url)
        resp.raise_for_status()

        if is_login_page(resp.text, str(resp.url)):
            if not _retried and self._relogin_from_saved():
                return self._get_page(path_or_url, _retried=True)
            raise MoodleAuthError("Moodle session expired. Run 'moodle auth login'.")

        # Keep sesskey fresh if Moodle rotated it
        cfg = extract_moodle_cfg(resp.text)
        if cfg.get("sesskey") and self.session and str(cfg["sesskey"]) != self.session.sesskey:
            self.session.sesskey = str(cfg["sesskey"])
            self._save_current_session()

        return resp

    def ajax_call(self, methodname: str, args: dict[str, Any] | None = None, *, _retried: bool = False) -> Any:
        """Call Moodle's authenticated /lib/ajax/service.php JSON-RPC endpoint."""
        sess = self._ensure_session()
        url = f"{self.base_url}/lib/ajax/service.php?sesskey={sess.sesskey}&info={methodname}"
        payload = [{"index": 0, "methodname": methodname, "args": args or {}}]
        resp = self.http.post(url, json=payload)
        resp.raise_for_status()

        try:
            body = resp.json()
        except ValueError as exc:
            if not _retried and self._relogin_from_saved():
                return self.ajax_call(methodname, args, _retried=True)
            raise MoodleAjaxError(f"Non-JSON response from Moodle AJAX for {methodname}") from exc

        if isinstance(body, dict) and body.get("error"):
            code = str(body.get("errorcode") or "")
            if code in {"servicerequireslogin", "invalidsesskey", "requireloginerror"}:
                if not _retried and self._relogin_from_saved():
                    return self.ajax_call(methodname, args, _retried=True)
                raise MoodleAuthError(f"Moodle session expired ({code}). Run 'moodle auth login'.")
            raise MoodleAjaxError(str(body.get("error") or body.get("message") or "AJAX error"), errorcode=code)

        if not isinstance(body, list) or not body:
            raise MoodleAjaxError(f"Unexpected AJAX response shape for {methodname}")

        item = body[0]
        if item.get("error"):
            exc_info = item.get("exception") or {}
            code = str(exc_info.get("errorcode") or "")
            msg = str(exc_info.get("message") or item.get("error") or "Unknown AJAX error")
            if code in {"servicerequireslogin", "invalidsesskey", "requireloginerror"}:
                if not _retried and self._relogin_from_saved():
                    return self.ajax_call(methodname, args, _retried=True)
                raise MoodleAuthError(f"Moodle session expired ({code}). Run 'moodle auth login'.")
            raise MoodleAjaxError(msg, errorcode=code)

        return item.get("data")

    def whoami(self, *, verify: bool = False) -> UserInfo:
        if not verify:
            if not self.session:
                return UserInfo(base_url=self.base_url, logged_in=False)
            return UserInfo(
                base_url=self.base_url,
                site_name=self.session.site_name,
                logged_in=bool(self.session.sesskey and self.session.cookies),
                user_id=self.session.user_id,
                username=self.session.username,
                fullname=self.session.fullname,
            )

        resp = self._get_page("/my/")
        cfg = extract_moodle_cfg(resp.text)
        fullname = extract_user_fullname(resp.text) or (self.session.fullname if self.session else None)
        user_id_raw = cfg.get("userId")
        user_id = (
            int(user_id_raw)
            if isinstance(user_id_raw, int) or (isinstance(user_id_raw, str) and user_id_raw.isdigit())
            else (self.session.user_id if self.session else None)
        )
        if self.session:
            self.session.fullname = fullname
            self.session.user_id = user_id
            if not self.session.site_name:
                self.session.site_name = self._public_site_name()
            self._save_current_session()

        return UserInfo(
            base_url=self.base_url,
            site_name=self.session.site_name if self.session else None,
            logged_in=True,
            user_id=user_id,
            username=self.session.username if self.session else self.config.username,
            fullname=fullname,
        )

    def list_courses(
        self,
        classification: str = "inprogress",
        sort: str = "fullname",
    ) -> list[Course]:
        """List enrolled courses using Moodle's native timeline AJAX API (with HTML fallback)."""
        try:
            data = self.ajax_call(
                "core_course_get_enrolled_courses_by_timeline_classification",
                {
                    "offset": 0,
                    "limit": 0,
                    "classification": classification,
                    "sort": sort,
                },
            )
            raw_courses = data.get("courses", []) if isinstance(data, dict) else []
            courses: list[Course] = []
            for c in raw_courses:
                courses.append(
                    Course(
                        id=int(c["id"]),
                        fullname=str(c.get("fullname") or ""),
                        shortname=str(c.get("shortname") or ""),
                        category=c.get("coursecategory") or None,
                        view_url=str(c.get("viewurl") or f"{self.base_url}/course/view.php?id={c['id']}"),
                        start_date=_ts_to_iso(c.get("startdate")),
                        end_date=_ts_to_iso(c.get("enddate")),
                        progress=float(c["progress"]) if c.get("progress") is not None else None,
                        is_favourite=bool(c.get("isfavourite", False)),
                        hidden=bool(c.get("hidden", False)),
                        classification=classification,
                    )
                )
            return courses
        except MoodleAjaxError:
            resp = self._get_page("/my/courses.php")
            raw = parse_courses_fallback_html(resp.text, self.base_url)
            return [
                Course(
                    id=int(c["id"]),
                    fullname=str(c["fullname"]),
                    shortname=str(c.get("shortname") or ""),
                    view_url=str(c["viewurl"]),
                    classification=classification,
                )
                for c in raw
            ]

    def get_course(self, course_id: int) -> CourseDetail:
        """Fetch full course sections, activities, descriptions, and inline files.

        Merges `core_courseformat_get_state` AJAX state (all tabs/sections, including
        `format-multitopic` / `format-onetopic`) with the course page HTML (summaries,
        descriptions, inline files). Falls back to HTML-only if AJAX is unavailable.
        """
        resp = self._get_page(f"/course/view.php?id={course_id}")
        html_course = parse_course_page(resp.text, course_id, self.base_url)
        try:
            state = self.ajax_call("core_courseformat_get_state", {"courseid": course_id})
            ajax_course = parse_courseformat_state(
                state, course_id, html_course.fullname, self.base_url
            )
            return merge_course_details(ajax_course, html_course)
        except (MoodleError, httpx.HTTPError):
            return html_course

    def get_deadlines(
        self,
        *,
        days: int = 30,
        course_id: int | None = None,
        limit: int = 50,
        include_overdue: bool = True,
    ) -> list[DeadlineEvent]:
        """Fetch upcoming deadlines and action events via Moodle calendar AJAX API."""
        now = int(time.time())
        timesort_from = now - (14 * 86400) if include_overdue else now
        timesort_to = now + max(1, days) * 86400

        events_by_id: dict[int, DeadlineEvent] = {}

        # 1. Action events (assignments, quizzes, etc. requiring student action)
        try:
            data = self.ajax_call(
                "core_calendar_get_action_events_by_timesort",
                {
                    "timesortfrom": timesort_from,
                    "timesortto": timesort_to,
                    "limitnum": limit,
                    "limittononsuspendedevents": True,
                },
            )
            for ev in (data or {}).get("events", []):
                parsed = self._parse_calendar_event(ev, now)
                events_by_id[parsed.id] = parsed
        except MoodleAjaxError:
            pass

        # 2. Upcoming calendar view (catches general course deadlines & custom events)
        try:
            args: dict[str, Any] = {}
            if course_id is not None:
                args["courseid"] = course_id
            data = self.ajax_call("core_calendar_get_calendar_upcoming_view", args)
            for ev in (data or {}).get("events", []):
                parsed = self._parse_calendar_event(ev, now)
                if parsed.due_timestamp and parsed.due_timestamp > timesort_to:
                    continue
                if parsed.id not in events_by_id:
                    events_by_id[parsed.id] = parsed
        except MoodleAjaxError:
            pass

        result = list(events_by_id.values())
        if course_id is not None:
            result = [e for e in result if e.course_id == course_id]
        result.sort(key=lambda e: (e.due_timestamp or 10**12, e.id))
        return result[:limit]

    def _parse_calendar_event(self, ev: dict[str, Any], now: int) -> DeadlineEvent:
        course = ev.get("course") or {}
        action = ev.get("action") or {}
        ts = ev.get("timesort") or ev.get("timestart")
        ts_int = int(ts) if ts is not None else None
        desc_raw = ev.get("description") or ""
        desc = html_to_markdown(str(desc_raw), self.base_url) if desc_raw else None
        cmid = ev.get("instance")
        # Moodle calendar events often have url like .../mod/assign/view.php?id=123
        ev_url = ev.get("url") or action.get("url")
        if ev_url:
            m_id = re.search(r"[?&]id=(\d+)", str(ev_url))
            if m_id:
                cmid = int(m_id.group(1))
        return DeadlineEvent(
            id=int(ev["id"]),
            name=str(ev.get("name") or ""),
            course_id=int(course["id"]) if course.get("id") else None,
            course_name=str(course.get("fullname") or course.get("shortname") or "") or None,
            modname=str(ev.get("modulename") or "") or None,
            cmid=int(cmid) if isinstance(cmid, int) or (isinstance(cmid, str) and cmid.isdigit()) else None,
            due_at=_ts_to_iso(ts_int),
            due_timestamp=ts_int,
            overdue=bool(ev.get("overdue")) or (ts_int is not None and ts_int < now),
            description=desc or None,
            url=str(ev_url) if ev_url else None,
            action_name=str(action.get("name") or "") or None,
            action_url=str(action.get("url") or "") or None,
        )

    def get_assignment(self, cmid: int) -> AssignmentDetail:
        resp = self._get_page(f"/mod/assign/view.php?id={cmid}")
        return parse_assignment_page(resp.text, cmid, self.base_url)

    def get_page(self, cmid: int) -> PageDetail:
        resp = self._get_page(f"/mod/page/view.php?id={cmid}")
        return parse_page_module(resp.text, cmid, self.base_url)

    def get_folder(self, cmid: int) -> FolderDetail:
        resp = self._get_page(f"/mod/folder/view.php?id={cmid}")
        return parse_folder_module(resp.text, cmid, self.base_url)

    def resolve_resource(self, cmid: int, *, _retried: bool = False) -> FileAttachment | None:
        """Resolve a /mod/resource/view.php?id=<cmid> module to its direct pluginfile URL."""
        self._ensure_session()
        url = f"{self.base_url}/mod/resource/view.php?id={cmid}&redirect=1"
        resp = self.http.get(url, follow_redirects=False)

        if resp.is_redirect:
            loc = urljoin(url, resp.headers.get("location", ""))
            if "/login/index.php" in loc:
                if not _retried and self._relogin_from_saved():
                    return self.resolve_resource(cmid, _retried=True)
                raise MoodleAuthError("Moodle session expired. Run 'moodle auth login'.")
            fname = _filename_from_headers_or_url(resp.headers, loc)
            return FileAttachment(name=fname, url=loc)

        resp.raise_for_status()
        if is_login_page(resp.text, str(resp.url)):
            if not _retried and self._relogin_from_saved():
                return self.resolve_resource(cmid, _retried=True)
            raise MoodleAuthError("Moodle session expired. Run 'moodle auth login'.")

        # Direct binary response (rare, e.g., inline stream)
        ct = resp.headers.get("content-type", "")
        if "text/html" not in ct.lower():
            fname = _filename_from_headers_or_url(resp.headers, str(resp.url))
            return FileAttachment(name=fname, url=str(resp.url), mime_type=ct.split(";")[0].strip())

        file_url = parse_resource_file_url(resp.text, self.base_url)
        if not file_url:
            return None
        fname = _filename_from_headers_or_url(httpx.Headers(), file_url)
        return FileAttachment(name=fname, url=file_url)

    def resolve_url_module(self, cmid: int, *, _retried: bool = False) -> str | None:
        """Resolve a /mod/url/view.php?id=<cmid> module to its external target URL."""
        self._ensure_session()
        url = f"{self.base_url}/mod/url/view.php?id={cmid}&redirect=1"
        resp = self.http.get(url, follow_redirects=False)
        if resp.is_redirect:
            loc = urljoin(url, resp.headers.get("location", ""))
            if "/login/index.php" in loc:
                if not _retried and self._relogin_from_saved():
                    return self.resolve_url_module(cmid, _retried=True)
                raise MoodleAuthError("Moodle session expired. Run 'moodle auth login'.")
            return loc
        resp.raise_for_status()
        if is_login_page(resp.text, str(resp.url)):
            if not _retried and self._relogin_from_saved():
                return self.resolve_url_module(cmid, _retried=True)
            raise MoodleAuthError("Moodle session expired. Run 'moodle auth login'.")
        return parse_url_module_target(resp.text, self.base_url)

    def list_forums(self, course_id: int) -> list[ForumSummary]:
        course = self.get_course(course_id)
        forums: list[ForumSummary] = []
        for sec in course.sections:
            for mod in sec.modules:
                if mod.modname != "forum":
                    continue
                low = mod.name.lower()
                is_ann = any(k in low for k in _ANNOUNCEMENT_KEYWORDS)
                forums.append(
                    ForumSummary(
                        cmid=mod.cmid,
                        course_id=course.id,
                        course_name=course.fullname,
                        name=mod.name,
                        url=mod.url or f"{self.base_url}/mod/forum/view.php?id={mod.cmid}",
                        is_announcements=is_ann,
                    )
                )
        return forums

    def list_discussions(
        self,
        forum_cmid: int,
        *,
        course_id: int | None = None,
        course_name: str | None = None,
        limit: int = 20,
    ) -> list[ForumDiscussionSummary]:
        resp = self._get_page(f"/mod/forum/view.php?id={forum_cmid}")
        discussions = parse_forum_discussions(
            resp.text, forum_cmid, course_id, course_name, self.base_url
        )
        return discussions[:limit]

    def get_discussion(self, discussion_id: int) -> ForumDiscussionDetail:
        resp = self._get_page(f"/mod/forum/discuss.php?d={discussion_id}")
        return parse_discussion_posts(resp.text, discussion_id, self.base_url)

    def get_announcements(
        self,
        *,
        course_id: int | None = None,
        limit: int = 15,
    ) -> list[ForumDiscussionSummary]:
        """Collect recent announcements across one or all in-progress courses."""
        course_ids: list[int]
        if course_id is not None:
            course_ids = [course_id]
        else:
            course_ids = [c.id for c in self.list_courses(classification="inprogress")]

        all_items: list[ForumDiscussionSummary] = []
        for cid in course_ids:
            try:
                forums = self.list_forums(cid)
            except MoodleError:
                continue
            ann_forums = [f for f in forums if f.is_announcements] or forums[:1]
            for forum in ann_forums:
                try:
                    items = self.list_discussions(
                        forum.cmid,
                        course_id=forum.course_id,
                        course_name=forum.course_name,
                        limit=limit,
                    )
                    all_items.extend(items)
                except MoodleError:
                    continue
        # Higher discussion IDs are newer in Moodle
        all_items.sort(key=lambda d: d.id, reverse=True)
        return all_items[:limit]

    def head_file(self, url: str) -> dict[str, str | None]:
        """Probe remote file metadata (ETag, Last-Modified, Content-Length) for incremental sync."""
        self._ensure_session()
        try:
            resp = self.http.head(url, follow_redirects=True)
            if resp.status_code >= 400 or "/login/index.php" in str(resp.url):
                return {}
            return {
                "etag": resp.headers.get("etag"),
                "last_modified": resp.headers.get("last-modified"),
                "content_length": resp.headers.get("content-length"),
                "content_type": resp.headers.get("content-type"),
            }
        except httpx.HTTPError:
            return {}

    def download_file(
        self,
        url: str,
        dest: Path,
        *,
        _retried: bool = False,
    ) -> tuple[Path, int, dict[str, str | None]]:
        """Stream an authenticated file download safely to disk."""
        self._ensure_session()
        full_url = urljoin(f"{self.base_url}/", url) if not url.startswith(("http://", "https://")) else url

        with self.http.stream("GET", full_url, follow_redirects=True) as resp:
            resp.raise_for_status()
            if "/login/index.php" in str(resp.url):
                if not _retried and self._relogin_from_saved():
                    return self.download_file(url, dest, _retried=True)
                raise MoodleAuthError("Moodle session expired during download. Run 'moodle auth login'.")

            ct = (resp.headers.get("content-type") or "").lower()
            if dest.is_dir():
                fname = _filename_from_headers_or_url(resp.headers, str(resp.url))
                target = dest / fname
            else:
                target = dest

            target.parent.mkdir(parents=True, exist_ok=True)
            tmp = target.with_name(target.name + ".part")
            written = 0
            first_chunk = b""

            try:
                with tmp.open("wb") as fh:
                    for chunk in resp.iter_bytes():
                        if not first_chunk:
                            first_chunk = chunk[:4096]
                        fh.write(chunk)
                        written += len(chunk)

                # Guard against silently saving an HTML login page as a binary file
                if "text/html" in ct and b'id="login"' in first_chunk and b'name="password"' in first_chunk:
                    tmp.unlink(missing_ok=True)
                    if not _retried and self._relogin_from_saved():
                        return self.download_file(url, dest, _retried=True)
                    raise MoodleAuthError("Download returned Moodle login page. Run 'moodle auth login'.")

                tmp.replace(target)
            except Exception:
                tmp.unlink(missing_ok=True)
                raise

            meta = {
                "etag": resp.headers.get("etag"),
                "last_modified": resp.headers.get("last-modified"),
                "content_length": resp.headers.get("content-length") or str(written),
                "content_type": resp.headers.get("content-type"),
            }
            return target, written, meta
