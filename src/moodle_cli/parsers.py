"""Resilient HTML & Moodle 4.x (Boost / Boost Union) parsers."""

from __future__ import annotations

import json
import re
from typing import Any
from urllib.parse import parse_qs, unquote, urljoin, urlparse

from bs4 import BeautifulSoup, NavigableString, Tag

from .models import (
    AssignmentDetail,
    CourseDetail,
    CourseModule,
    CourseSection,
    FileAttachment,
    FolderDetail,
    ForumDiscussionDetail,
    ForumDiscussionSummary,
    ForumPost,
    PageDetail,
)

_SKIP_TAGS = {"script", "style", "noscript", "svg", "template"}


def _soup(html: str) -> BeautifulSoup:
    return BeautifulSoup(html, "html.parser")


def _clean_ws(text: str) -> str:
    return re.sub(r"\s+", " ", text).strip()


def extract_logintoken(html: str) -> str | None:
    soup = _soup(html)
    inp = soup.find("input", attrs={"name": "logintoken"})
    if inp and inp.get("value"):
        return str(inp["value"])
    m = re.search(r'name=["\']logintoken["\'][^>]*value=["\']([^"\']+)["\']', html)
    return m.group(1) if m else None


def extract_login_error(html: str) -> str | None:
    soup = _soup(html)
    for selector in (".loginerrors .alert", "#loginerrormessage", ".alert-danger"):
        el = soup.select_one(selector)
        if el:
            txt = _clean_ws(el.get_text(" ", strip=True))
            if txt:
                return txt
    return None


def extract_moodle_cfg(html: str) -> dict[str, object]:
    """Extract sesskey, userId, courseId, wwwroot from M.cfg or fallback markers."""
    cfg: dict[str, object] = {}

    # Moodle embeds M.cfg = {...}; in <script>
    m = re.search(r"M\.cfg\s*=\s*(\{.*?\})\s*;", html, re.S)
    if m:
        try:
            parsed = json.loads(m.group(1))
            if isinstance(parsed, dict):
                cfg.update(parsed)
        except json.JSONDecodeError:
            pass

    if "sesskey" not in cfg:
        m_sk = re.search(r'"sesskey"\s*:\s*"([^"]+)"', html)
        if not m_sk:
            m_sk = re.search(r"logout\.php\?sesskey=([A-Za-z0-9]+)", html)
        if m_sk:
            cfg["sesskey"] = m_sk.group(1)

    if "userId" not in cfg:
        m_uid = re.search(r'data-userid=["\'](\d+)["\']', html)
        if m_uid:
            cfg["userId"] = int(m_uid.group(1))

    return cfg


def extract_user_fullname(html: str) -> str | None:
    soup = _soup(html)
    for selector in (
        ".usermenu .usertext",
        ".userbutton .usertext",
        "#user-menu-toggle .userinitials",
        ".page-header-headings h1",
    ):
        el = soup.select_one(selector)
        if el:
            title = el.get("title") or el.get("aria-label")
            txt = _clean_ws(str(title) if title and selector.endswith("userinitials") else el.get_text(" ", strip=True))
            if txt and len(txt) > 1:
                return txt
    # Boost Moodle 4.x avatar image often has title="Full Name" or alt="Picture of Full Name"
    img = soup.select_one(".usermenu img.userpicture")
    if img:
        for attr in ("title", "alt"):
            val = img.get(attr)
            if val:
                cleaned = re.sub(r"^(Picture of|Bild von)\s+", "", str(val), flags=re.I).strip()
                if cleaned:
                    return cleaned
    return None


def is_login_page(html: str, final_url: str = "") -> bool:
    if "/login/index.php" in final_url:
        return True
    soup = _soup(html)
    if soup.find("form", id="login") and soup.find("input", attrs={"name": "password"}):
        return True
    return False


def html_to_markdown(node: Tag | str | None, base_url: str = "") -> str:
    """Convert Moodle HTML fragments into clean, readable Markdown."""
    if node is None:
        return ""
    if isinstance(node, str):
        soup = _soup(node)
        root: Tag = soup
    else:
        root = node

    def render(el: Tag | NavigableString, list_depth: int = 0) -> str:
        if isinstance(el, NavigableString):
            return re.sub(r"[ \t\r\n]+", " ", str(el))
        if not isinstance(el, Tag):
            return ""
        name = (el.name or "").lower()
        if name in _SKIP_TAGS:
            return ""
        # Skip visually-hidden accesshide labels that clutter Moodle output
        classes = set(el.get("class") or [])
        if "accesshide" in classes or "sr-only" in classes or "visually-hidden" in classes:
            return ""

        if name == "br":
            return "\n"
        if name == "hr":
            return "\n---\n"
        if name in {"h1", "h2", "h3", "h4", "h5", "h6"}:
            level = int(name[1])
            inner = _clean_ws("".join(render(c, list_depth) for c in el.children))
            return f"\n{'#' * level} {inner}\n\n" if inner else ""
        if name in {"strong", "b"}:
            inner = "".join(render(c, list_depth) for c in el.children).strip()
            return f"**{inner}**" if inner else ""
        if name in {"em", "i"}:
            inner = "".join(render(c, list_depth) for c in el.children).strip()
            return f"*{inner}*" if inner else ""
        if name == "code":
            inner = el.get_text()
            return f"`{inner}`" if inner else ""
        if name == "pre":
            inner = el.get_text().strip("\n")
            return f"\n```\n{inner}\n```\n\n" if inner else ""
        if name == "a":
            href = el.get("href")
            inner = _clean_ws("".join(render(c, list_depth) for c in el.children))
            if not href or str(href).startswith("#") or str(href).startswith("javascript:"):
                return inner
            full_href = urljoin(base_url, str(href)) if base_url else str(href)
            if not inner or inner == full_href:
                return full_href
            return f"[{inner}]({full_href})"
        if name == "img":
            alt = _clean_ws(str(el.get("alt") or ""))
            return f"[image: {alt}]" if alt else ""
        if name in {"ul", "ol"}:
            items: list[str] = []
            idx = 1
            for child in el.children:
                if isinstance(child, Tag) and child.name == "li":
                    prefix = f"{idx}. " if name == "ol" else "- "
                    indent = "  " * list_depth
                    body = "".join(render(c, list_depth + 1) for c in child.children).strip()
                    body = re.sub(r"\n{2,}", "\n" + indent + "  ", body)
                    if body:
                        items.append(f"{indent}{prefix}{body}")
                    idx += 1
            return ("\n" + "\n".join(items) + "\n\n") if items else ""
        if name == "blockquote":
            inner = "".join(render(c, list_depth) for c in el.children).strip()
            if not inner:
                return ""
            quoted = "\n".join(f"> {line}" for line in inner.splitlines())
            return f"\n{quoted}\n\n"
        if name == "table":
            rows: list[list[str]] = []
            for tr in el.find_all("tr"):
                cells = [_clean_ws(td.get_text(" ", strip=True)) for td in tr.find_all(["th", "td"])]
                if any(cells):
                    rows.append(cells)
            if not rows:
                return ""
            col_count = max(len(r) for r in rows)
            norm = [r + [""] * (col_count - len(r)) for r in rows]
            lines = [
                "| " + " | ".join(norm[0]) + " |",
                "| " + " | ".join("---" for _ in range(col_count)) + " |",
            ]
            for r in norm[1:]:
                lines.append("| " + " | ".join(r) + " |")
            return "\n" + "\n".join(lines) + "\n\n"
        if name in {"p", "div", "section", "article"}:
            inner = "".join(render(c, list_depth) for c in el.children).strip()
            return f"\n{inner}\n\n" if inner else ""

        return "".join(render(c, list_depth) for c in el.children)

    raw = render(root)
    lines = [line.rstrip() for line in raw.splitlines()]
    text = "\n".join(lines)
    text = re.sub(r"\n{3,}", "\n\n", text)
    return text.strip()


def _filename_from_url(url: str, fallback: str = "file") -> str:
    parsed = urlparse(url)
    segment = unquote(parsed.path.rsplit("/", 1)[-1]).strip()
    if segment and segment not in {"pluginfile.php", "view.php"}:
        return segment
    return fallback


def extract_pluginfile_links(container: Tag | BeautifulSoup, base_url: str) -> list[FileAttachment]:
    """Extract unique pluginfile.php download links inside a container."""
    found: list[FileAttachment] = []
    seen: set[str] = set()
    for a in container.find_all("a", href=True):
        href = str(a["href"])
        if "pluginfile.php" not in href:
            continue
        full_url = urljoin(base_url, href)
        # Strip forcedownload query for deduping, keep clean URL
        canon = full_url.split("#")[0]
        if canon in seen:
            continue
        seen.add(canon)
        label = _clean_ws(a.get_text(" ", strip=True))
        fname = _filename_from_url(canon, fallback=label or "file")
        found.append(FileAttachment(name=fname, url=canon))
    return found


def _extract_cmid_from_url(url: str) -> int | None:
    parsed = urlparse(url)
    qs = parse_qs(parsed.query)
    if "id" in qs and qs["id"] and qs["id"][0].isdigit():
        return int(qs["id"][0])
    return None


def _extract_modname_from_url(url: str) -> str | None:
    m = re.search(r"/mod/([a-z0-9_]+)/", url)
    return m.group(1) if m else None


def parse_course_page(html: str, course_id: int, base_url: str) -> CourseDetail:
    """Parse a Moodle 4.x / 3.x course view page into sections & modules."""
    soup = _soup(html)

    # Course title
    fullname = ""
    for sel in (".page-header-headings h1", "#page-header h1", "h1.h2", "title"):
        el = soup.select_one(sel)
        if el:
            txt = _clean_ws(el.get_text(" ", strip=True))
            if txt:
                fullname = re.sub(r"^(Course:|Kurs:)\s*", "", txt, flags=re.I)
                break
    if not fullname:
        fullname = f"Course {course_id}"

    sections: list[CourseSection] = []
    section_nodes = soup.select("li.section.course-section, li.section.main")
    # Deduplicate nested matches
    top_sections: list[Tag] = []
    for node in section_nodes:
        if not any(parent in section_nodes for parent in node.parents):
            top_sections.append(node)

    for idx, sec in enumerate(top_sections):
        sec_id_attr = sec.get("data-sectionid") or sec.get("data-id")
        sec_id = int(sec_id_attr) if sec_id_attr and str(sec_id_attr).isdigit() else None

        sec_num_attr = sec.get("data-number") or sec.get("data-section")
        if sec_num_attr is not None and str(sec_num_attr).isdigit():
            sec_num = int(sec_num_attr)
        else:
            m_num = re.search(r"section-(\d+)", str(sec.get("id") or ""))
            sec_num = int(m_num.group(1)) if m_num else idx

        # Section name
        sec_name = ""
        for sel in (".sectionname", "h3.sectionname", "h2", "[data-for='section_title']"):
            h = sec.select_one(sel)
            if h:
                # Clone-free text extraction ignoring accesshide
                parts = []
                for child in h.descendants:
                    if isinstance(child, NavigableString):
                        parent = child.parent
                        if isinstance(parent, Tag) and (
                            {"accesshide", "sr-only", "visually-hidden"}
                            & set(parent.get("class") or [])
                        ):
                            continue
                        parts.append(str(child))
                sec_name = _clean_ws("".join(parts))
                if sec_name:
                    break
        if not sec_name:
            sec_name = f"Section {sec_num}"

        # Section summary & inline files
        summary_el = sec.select_one(".summary, .summarytext")
        summary = html_to_markdown(summary_el, base_url) if summary_el else None
        sec_files = extract_pluginfile_links(summary_el, base_url) if summary_el else []

        # Activities/modules inside this section
        modules: list[CourseModule] = []
        seen_cmids: set[int] = set()
        for act in sec.select("li.activity"):
            cmid: int | None = None
            data_id = act.get("data-id")
            if data_id and str(data_id).isdigit():
                cmid = int(data_id)
            else:
                m_cm = re.search(r"module-(\d+)", str(act.get("id") or ""))
                if m_cm:
                    cmid = int(m_cm.group(1))

            classes = act.get("class") or []
            modname = ""
            for cls in classes:
                if cls.startswith("modtype_"):
                    modname = cls[len("modtype_") :]
                    break

            link_el = act.select_one("a.aalink, .activityname a, .activityinstance a")
            mod_url = urljoin(base_url, str(link_el["href"])) if link_el and link_el.get("href") else ""

            if cmid is None and mod_url:
                cmid = _extract_cmid_from_url(mod_url)
            if not modname and mod_url:
                modname = _extract_modname_from_url(mod_url) or "unknown"

            # Extract activity name cleanly (excluding .accesshide type suffixes)
            name = ""
            inst = act.select_one(".instancename, .activityname a, a.aalink")
            if inst:
                name_parts: list[str] = []
                for child in inst.descendants:
                    if isinstance(child, NavigableString):
                        parent = child.parent
                        if isinstance(parent, Tag) and (
                            {"accesshide", "sr-only", "visually-hidden"}
                            & set(parent.get("class") or [])
                        ):
                            continue
                        name_parts.append(str(child))
                name = _clean_ws("".join(name_parts))

            desc_el = act.select_one(".description, .contentafterlink, .activity-altcontent")
            desc = html_to_markdown(desc_el, base_url) if desc_el else None
            mod_files = extract_pluginfile_links(act, base_url)

            # Label modules often have no link/name, just content
            if modname == "label" and not name:
                name = (desc or "Label").splitlines()[0][:80]

            if cmid is None:
                continue
            if cmid in seen_cmids:
                continue
            seen_cmids.add(cmid)

            visible = "dimmed" not in classes and "hiddenactivity" not in classes
            modules.append(
                CourseModule(
                    cmid=cmid,
                    name=name or f"{modname} {cmid}",
                    modname=modname or "unknown",
                    url=mod_url,
                    description=desc or None,
                    visible=visible,
                    files=mod_files,
                )
            )

        sections.append(
            CourseSection(
                id=sec_id,
                section_num=sec_num,
                name=sec_name,
                summary=summary or None,
                modules=modules,
                files=sec_files,
            )
        )

    return CourseDetail(
        id=course_id,
        fullname=fullname,
        url=f"{base_url}/course/view.php?id={course_id}",
        sections=sections,
    )


def parse_assignment_page(html: str, cmid: int, base_url: str) -> AssignmentDetail:
    """Parse /mod/assign/view.php?id=<cmid>."""
    soup = _soup(html)
    cfg = extract_moodle_cfg(html)
    course_id = cfg.get("courseId")
    course_id_int = int(course_id) if isinstance(course_id, int) or (isinstance(course_id, str) and course_id.isdigit()) else None

    title = ""
    for sel in (".page-header-headings h1", "[role='main'] h2", "h1"):
        el = soup.select_one(sel)
        if el:
            txt = _clean_ws(el.get_text(" ", strip=True))
            if txt:
                title = txt
                break
    if not title:
        title = f"Assignment {cmid}"

    # Description / Intro
    desc_el = soup.select_one(".activity-description, #intro, .assignintro")
    description = html_to_markdown(desc_el, base_url) if desc_el else ""

    # Activity dates block (Moodle 4.x shows Opened/Due inside .activity-dates)
    status_rows: dict[str, str] = {}
    for date_row in soup.select(".activity-dates div, [data-region='activity-dates'] div"):
        txt = _clean_ws(date_row.get_text(" ", strip=True))
        if ":" in txt:
            k, v = txt.split(":", 1)
            status_rows[k.strip()] = v.strip()

    # Submission status table
    for table in soup.select(".submissionstatustable table, table.generaltable"):
        for tr in table.find_all("tr"):
            th = tr.find("th")
            td = tr.find("td")
            if th and td:
                k = _clean_ws(th.get_text(" ", strip=True))
                v = _clean_ws(td.get_text(" ", strip=True))
                if k:
                    status_rows[k] = v

    def _pick(*keywords: str) -> str | None:
        for k, v in status_rows.items():
            kl = k.lower()
            if any(kw in kl for kw in keywords):
                return v
        return None

    main_region = soup.select_one("[role='main']") or soup
    attachments = extract_pluginfile_links(main_region, base_url)

    return AssignmentDetail(
        cmid=cmid,
        course_id=course_id_int,
        title=title,
        url=f"{base_url}/mod/assign/view.php?id={cmid}",
        description=description,
        submission_status=_pick("submission status", "abgabestatus"),
        grading_status=_pick("grading status", "bewertungsstatus"),
        due_date=_pick("due", "fällig"),
        time_remaining=_pick("time remaining", "verbleibende zeit"),
        last_modified=_pick("last modified", "zuletzt geändert"),
        status_rows=status_rows,
        attachments=attachments,
    )


def parse_page_module(html: str, cmid: int, base_url: str) -> PageDetail:
    """Parse /mod/page/view.php?id=<cmid>."""
    soup = _soup(html)
    title = ""
    for sel in (".page-header-headings h1", "[role='main'] h2", "h1"):
        el = soup.select_one(sel)
        if el:
            txt = _clean_ws(el.get_text(" ", strip=True))
            if txt:
                title = txt
                break
    if not title:
        title = f"Page {cmid}"

    content_el = (
        soup.select_one("[role='main'] .box.generalbox")
        or soup.select_one("[role='main'] .no-overflow")
        or soup.select_one("[role='main']")
    )
    content_md = html_to_markdown(content_el, base_url) if content_el else ""
    attachments = extract_pluginfile_links(content_el or soup, base_url)

    return PageDetail(
        cmid=cmid,
        title=title,
        url=f"{base_url}/mod/page/view.php?id={cmid}",
        content_markdown=content_md,
        attachments=attachments,
    )


def parse_folder_module(html: str, cmid: int, base_url: str) -> FolderDetail:
    """Parse /mod/folder/view.php?id=<cmid>, preserving nested subfolder structure."""
    soup = _soup(html)
    title = ""
    for sel in (".page-header-headings h1", "[role='main'] h2", "h1"):
        el = soup.select_one(sel)
        if el:
            txt = _clean_ws(el.get_text(" ", strip=True))
            if txt:
                title = txt
                break
    if not title:
        title = f"Folder {cmid}"

    desc_el = soup.select_one(".activity-description, #intro")
    description = html_to_markdown(desc_el, base_url) if desc_el else None

    files: list[FileAttachment] = []
    seen_urls: set[str] = set()

    tree = soup.select_one(".foldertree, #folder_tree0")
    if tree:
        def walk_list(ul: Tag, prefix_parts: list[str]) -> None:
            for li in ul.find_all("li", recursive=False):
                # Check if this li is a file link or a subfolder
                direct_a = li.find("a", href=True)
                sub_ul = li.find("ul", recursive=False)
                if sub_ul:
                    # Subfolder name
                    fn_el = li.find(class_="fp-filename")
                    folder_name = _clean_ws(fn_el.get_text(" ", strip=True)) if fn_el else ""
                    next_prefix = prefix_parts + ([folder_name] if folder_name else [])
                    walk_list(sub_ul, next_prefix)
                elif direct_a and "pluginfile.php" in str(direct_a["href"]):
                    full_url = urljoin(base_url, str(direct_a["href"])).split("#")[0]
                    if full_url in seen_urls:
                        continue
                    seen_urls.add(full_url)
                    fn_el = li.find(class_="fp-filename")
                    name = (
                        _clean_ws(fn_el.get_text(" ", strip=True))
                        if fn_el
                        else _filename_from_url(full_url)
                    )
                    # Drop the root folder name if Moodle repeats the folder module title
                    sub_parts = prefix_parts[1:] if len(prefix_parts) > 1 else []
                    subfolder = "/".join(sub_parts) if sub_parts else None
                    files.append(FileAttachment(name=name, url=full_url, subfolder=subfolder))

        top_ul = tree.find("ul")
        if top_ul:
            walk_list(top_ul, [])

    if not files:
        main = soup.select_one("[role='main']") or soup
        files = extract_pluginfile_links(main, base_url)

    zip_url: str | None = None
    zip_form = soup.find("form", action=re.compile(r"download_folder\.php"))
    if zip_form and zip_form.get("action"):
        zip_url = urljoin(base_url, str(zip_form["action"])) + f"?id={cmid}"

    return FolderDetail(
        cmid=cmid,
        title=title,
        url=f"{base_url}/mod/folder/view.php?id={cmid}",
        description=description or None,
        files=files,
        download_zip_url=zip_url,
    )


def parse_resource_file_url(html: str, base_url: str) -> str | None:
    """When /mod/resource/view.php renders an embed/wrapper HTML instead of redirecting."""
    soup = _soup(html)
    for sel, attr in (
        (".resourceworkaround a[href]", "href"),
        (".resourcelinkdetails a[href]", "href"),
        ("#resourceobject[data]", "data"),
        ("object[data*='pluginfile.php']", "data"),
        ("iframe[src*='pluginfile.php']", "src"),
        ("a[href*='pluginfile.php']", "href"),
    ):
        el = soup.select_one(sel)
        if el and el.get(attr):
            return urljoin(base_url, str(el[attr]))
    return None


def parse_url_module_target(html: str, base_url: str) -> str | None:
    """Extract external link from /mod/url/view.php HTML fallback."""
    soup = _soup(html)
    for sel in (".urlworkaround a[href]", "[role='main'] .urlworkaround a[href]"):
        el = soup.select_one(sel)
        if el and el.get("href"):
            return urljoin(base_url, str(el["href"]))
    return None


def parse_forum_discussions(
    html: str,
    forum_cmid: int | None,
    course_id: int | None,
    course_name: str | None,
    base_url: str,
) -> list[ForumDiscussionSummary]:
    """Parse /mod/forum/view.php?id=<cmid> into a list of discussions."""
    soup = _soup(html)
    discussions: list[ForumDiscussionSummary] = []
    seen_ids: set[int] = set()

    # Standard Moodle 4.x discussion table rows
    for tr in soup.select("tr.discussion, table.discussion-list tbody tr"):
        link = tr.select_one("a[href*='discuss.php?d=']")
        if not link or not link.get("href"):
            continue
        href = urljoin(base_url, str(link["href"]))
        m_id = re.search(r"[?&]d=(\d+)", href)
        if not m_id:
            continue
        did = int(m_id.group(1))
        if did in seen_ids:
            continue
        seen_ids.add(did)

        subject = _clean_ws(link.get("title") or link.get_text(" ", strip=True))
        pinned = "pinned" in (tr.get("class") or []) or bool(tr.select_one(".icon[title*='Pin'], .fa-map-pin"))

        author_el = tr.select_one(".author-info .text-truncate, td.author .author-info, td.author")
        author = None
        if author_el:
            # First non-empty line is usually the author's name (date may be underneath)
            lines = [_clean_ws(x) for x in author_el.get_text("\n").splitlines() if _clean_ws(x)]
            if lines:
                author = lines[0]

        times = tr.select("time")
        created = _clean_ws(times[0].get_text(" ", strip=True)) if times else None
        last_post = _clean_ws(times[-1].get_text(" ", strip=True)) if len(times) > 1 else created

        replies: int | None = None
        rep_el = tr.select_one("td.replies, [data-region='replies-count']")
        if rep_el:
            m_rep = re.search(r"(\d+)", rep_el.get_text())
            if m_rep:
                replies = int(m_rep.group(1))

        discussions.append(
            ForumDiscussionSummary(
                id=did,
                forum_cmid=forum_cmid,
                course_id=course_id,
                course_name=course_name,
                subject=subject,
                author=author,
                created=created,
                last_post=last_post,
                replies=replies,
                pinned=pinned,
                url=href,
            )
        )

    # Fallback: blog-style / article list of discussions
    if not discussions:
        for link in soup.select("a[href*='discuss.php?d=']"):
            href = urljoin(base_url, str(link["href"]))
            m_id = re.search(r"[?&]d=(\d+)", href)
            if not m_id:
                continue
            did = int(m_id.group(1))
            if did in seen_ids:
                continue
            seen_ids.add(did)
            subject = _clean_ws(link.get_text(" ", strip=True))
            if not subject or subject.lower() in {"discuss this topic", "dieses thema diskutieren", "permalink"}:
                continue
            discussions.append(
                ForumDiscussionSummary(
                    id=did,
                    forum_cmid=forum_cmid,
                    course_id=course_id,
                    course_name=course_name,
                    subject=subject,
                    url=href,
                )
            )

    return discussions


def parse_discussion_posts(html: str, discussion_id: int, base_url: str) -> ForumDiscussionDetail:
    """Parse /mod/forum/discuss.php?d=<discussion_id> into structured posts."""
    soup = _soup(html)
    subject = ""
    for sel in (".discussionname", ".page-header-headings h1", "[role='main'] h3"):
        el = soup.select_one(sel)
        if el:
            txt = _clean_ws(el.get_text(" ", strip=True))
            if txt:
                subject = txt
                break

    posts: list[ForumPost] = []
    articles = soup.select("article.forum-post-container, div.forumpost")
    for art in articles:
        post_id_raw = art.get("data-post-id")
        post_id = int(post_id_raw) if post_id_raw and str(post_id_raw).isdigit() else None

        subj_el = art.select_one("[data-region-content='forum-post-core-subject'], h3.h6, .subject")
        post_subject = _clean_ws(subj_el.get_text(" ", strip=True)) if subj_el else ""

        author = None
        for sel in ("header address a", ".author a", ".mb-3 a[href*='user/view.php']"):
            a_el = art.select_one(sel)
            if a_el:
                author = _clean_ws(a_el.get_text(" ", strip=True))
                if author:
                    break

        time_el = art.select_one("header time, time")
        created = _clean_ws(time_el.get_text(" ", strip=True)) if time_el else None

        body_el = art.select_one(".post-content-container, .posting, .content .posting")
        body_md = html_to_markdown(body_el, base_url) if body_el else ""
        attachments = extract_pluginfile_links(art, base_url)

        posts.append(
            ForumPost(
                id=post_id,
                subject=post_subject,
                author=author,
                created=created,
                body_markdown=body_md,
                attachments=attachments,
            )
        )

    if not subject and posts:
        subject = posts[0].subject or f"Discussion {discussion_id}"

    return ForumDiscussionDetail(
        id=discussion_id,
        subject=subject or f"Discussion {discussion_id}",
        url=f"{base_url}/mod/forum/discuss.php?d={discussion_id}",
        posts=posts,
    )


def _to_int(value: Any) -> int | None:
    if isinstance(value, bool):
        return None
    if isinstance(value, int):
        return value if value >= 0 else None
    if isinstance(value, float):
        return int(value) if value >= 0 else None
    if isinstance(value, str):
        trimmed = value.strip()
        if trimmed.isdigit():
            return int(trimmed)
    return None


def _to_bool(value: Any) -> bool | None:
    if isinstance(value, bool):
        return value
    if isinstance(value, (int, float)):
        return value != 0
    if isinstance(value, str):
        low = value.strip().lower()
        if low in {"1", "true", "yes", "on"}:
            return True
        if low in {"0", "false", "no", "off", ""}:
            return False
    return None


def _str_field(mapping: dict[str, Any], key: str) -> str | None:
    value = mapping.get(key)
    return value if isinstance(value, str) else None


def _normalize_courseformat_state(state_data: Any) -> dict[str, Any]:
    """Unwrap JSON strings, {"state": ...} and {"data": ...} wrappers around course state."""
    value = state_data
    for _ in range(8):
        if isinstance(value, str):
            trimmed = value.strip()
            if not trimmed:
                return {}
            try:
                value = json.loads(trimmed)
            except json.JSONDecodeError:
                return {}
            continue
        if isinstance(value, dict):
            if "section" in value or "cm" in value:
                return value
            if "state" in value:
                value = value["state"]
                continue
            if "data" in value:
                value = value["data"]
                continue
            return value
        return {}
    return value if isinstance(value, dict) else {}


def _collect_mapping_values(value: Any) -> list[tuple[str | None, dict[str, Any]]]:
    if isinstance(value, list):
        return [(None, item) for item in value if isinstance(item, dict)]
    if isinstance(value, dict):
        return [(str(k), item) for k, item in value.items() if isinstance(item, dict)]
    return []


def _merge_files(base: list[FileAttachment], extra: list[FileAttachment]) -> list[FileAttachment]:
    merged = list(base)
    seen = {f.url for f in merged}
    for file in extra:
        if file.url not in seen:
            seen.add(file.url)
            merged.append(file)
    return merged


def parse_courseformat_state(
    state_data: Any,
    course_id: int,
    course_fullname: str,
    base_url: str,
) -> CourseDetail:
    """Parse `core_courseformat_get_state` AJAX output into a CourseDetail.

    Handles tabbed course formats such as `format-multitopic` and `format-onetopic`
    where only part of the course is rendered in the HTML page. Prefers the canonical
    `cm["module"]` machine name over the localized `cm["modname"]`.
    """
    state = _normalize_courseformat_state(state_data)

    fullname = (course_fullname or "").strip()
    course_info = state.get("course")
    if not isinstance(course_info, dict):
        course_info = {}
    if not fullname:
        raw_name = course_info.get("fullname")
        if isinstance(raw_name, str) and raw_name.strip():
            fullname = raw_name.strip()
        else:
            fullname = f"Course {course_id}"

    shortname: str | None = None
    raw_shortname = course_info.get("shortname")
    if isinstance(raw_shortname, str) and raw_shortname.strip():
        shortname = raw_shortname.strip()

    base = base_url.strip().rstrip("/")

    cm_map: dict[int, dict[str, Any]] = {}
    cm_order: list[int] = []
    for key, cm in _collect_mapping_values(state.get("cm")):
        cmid = _to_int(cm.get("id"))
        if cmid is None and key is not None and key.isdigit():
            cmid = int(key)
        if cmid is None:
            continue

        module_field = _str_field(cm, "module")
        module_field = module_field.strip() if module_field and module_field.strip() else None
        modname_field = _str_field(cm, "modname")
        modname_field = modname_field.strip() if modname_field and modname_field.strip() else None
        url_raw = _str_field(cm, "url")
        url_raw = url_raw.strip() if url_raw and url_raw.strip() else None
        url_derived = _extract_modname_from_url(url_raw) if url_raw else None

        canonical = module_field or url_derived or modname_field or "unknown"

        raw_name = _str_field(cm, "name")
        name = _clean_ws(raw_name) if raw_name else ""
        if not name:
            name = f"{canonical} {cmid}"

        if url_raw:
            url = urljoin(f"{base}/", url_raw) if base else url_raw
        elif canonical != "unknown":
            url = f"{base}/mod/{canonical}/view.php?id={cmid}"
        else:
            url = ""

        visible_opt = _to_bool(cm.get("visible"))
        uservisible_opt = _to_bool(cm.get("uservisible"))
        visible = (True if visible_opt is None else visible_opt) and (
            True if uservisible_opt is None else uservisible_opt
        )

        module = CourseModule(
            cmid=cmid,
            name=name,
            modname=canonical,
            url=url,
            description=None,
            visible=visible,
            files=[],
        )

        cm_order.append(cmid)
        cm_map[cmid] = {
            "module": module,
            "section_id": _to_int(cm.get("sectionid")),
            "section_number": _to_int(cm.get("sectionnumber")),
        }

    raw_sections: list[dict[str, Any]] = []
    for idx, (_key, section) in enumerate(_collect_mapping_values(state.get("section"))):
        sec_id = _to_int(section.get("id"))
        number = _to_int(section.get("number"))
        if number is None:
            number = idx
        title_field = _str_field(section, "title") or _str_field(section, "name")
        title = _clean_ws(title_field) if title_field else ""
        if not title:
            title = f"Section {number}"

        cmlist: list[int] = []
        raw_cmlist = section.get("cmlist")
        if isinstance(raw_cmlist, list):
            for entry in raw_cmlist:
                cmid = _to_int(entry)
                if cmid is not None:
                    cmlist.append(cmid)

        summary_raw = section.get("summary")
        if summary_raw is None:
            summary_raw = section.get("summarytext")
        summary: str | None = None
        if isinstance(summary_raw, str) and summary_raw.strip():
            summary_md = html_to_markdown(summary_raw, base_url)
            if summary_md:
                summary = summary_md

        raw_sections.append(
            {
                "id": sec_id,
                "number": number,
                "title": title,
                "cmlist": cmlist,
                "summary": summary,
                "original_index": idx,
            }
        )
    raw_sections.sort(key=lambda s: (s["number"], s["original_index"]))

    sections: list[CourseSection] = []
    placed: set[int] = set()
    for raw in raw_sections:
        modules: list[CourseModule] = []
        for cmid in raw["cmlist"]:
            raw_cm = cm_map.get(cmid)
            if raw_cm and cmid not in placed:
                placed.add(cmid)
                modules.append(raw_cm["module"])
        # Catch any modules missing from cmlist that explicitly belong to this section.
        for cmid in cm_order:
            if cmid in placed:
                continue
            raw_cm = cm_map.get(cmid)
            if not raw_cm:
                continue
            same_id = raw["id"] is not None and raw_cm["section_id"] == raw["id"]
            same_number = raw_cm["section_number"] == raw["number"]
            if same_id or same_number:
                placed.add(cmid)
                modules.append(raw_cm["module"])

        sections.append(
            CourseSection(
                id=raw["id"],
                section_num=raw["number"],
                name=raw["title"],
                summary=raw["summary"],
                modules=modules,
                files=[],
            )
        )

    return CourseDetail(
        id=int(course_id),
        fullname=fullname,
        shortname=shortname,
        url=f"{base}/course/view.php?id={course_id}",
        sections=sections,
    )


def merge_course_details(ajax_course: CourseDetail, html_course: CourseDetail) -> CourseDetail:
    """Merge AJAX course state (all sections/tabs) with rich HTML details.

    Sections and modules come from the AJAX state so tabbed formats (`format-multitopic`,
    `format-onetopic`) do not lose tabs. Section summaries, section files, module
    descriptions, and module files are enriched from the HTML course page.
    """
    placeholder = f"Course {ajax_course.id}"
    html_name = (html_course.fullname or "").strip()
    ajax_name = (ajax_course.fullname or "").strip()
    if html_name and html_name != placeholder:
        fullname = html_name
    elif ajax_name:
        fullname = ajax_name
    elif html_name:
        fullname = html_name
    else:
        fullname = placeholder

    shortname = ajax_course.shortname or html_course.shortname
    url = html_course.url if not (ajax_course.url or "").strip() else ajax_course.url

    if not ajax_course.sections:
        return CourseDetail(
            id=ajax_course.id,
            fullname=fullname,
            shortname=shortname,
            url=url,
            sections=list(html_course.sections),
        )

    sections: list[CourseSection] = []
    for sec in ajax_course.sections:
        html_sec = next(
            (h for h in html_course.sections if h.section_num == sec.section_num),
            None,
        )
        if html_sec is None and sec.id is not None:
            html_sec = next((h for h in html_course.sections if h.id == sec.id), None)
        if html_sec is None:
            sections.append(sec)
            continue

        fallback_name = f"Section {sec.section_num}"
        if not (sec.name or "").strip() or sec.name == fallback_name:
            name = html_sec.name if (html_sec.name or "").strip() else sec.name
        else:
            name = sec.name

        summary = (
            html_sec.summary
            if not (sec.summary or "").strip()
            else sec.summary
        )
        files = _merge_files(sec.files, html_sec.files)

        modules: list[CourseModule] = []
        for module in sec.modules:
            html_mod = next(
                (hm for hm in html_sec.modules if hm.cmid == module.cmid),
                None,
            )
            if html_mod is None:
                modules.append(module)
                continue

            default_name = f"{module.modname} {module.cmid}"
            if not (module.name or "").strip() or module.name == default_name:
                mod_name = html_mod.name if (html_mod.name or "").strip() else module.name
            else:
                mod_name = module.name

            if not (module.modname or "").strip() or module.modname == "unknown":
                modname = (
                    html_mod.modname
                    if (html_mod.modname or "").strip()
                    else module.modname
                )
            else:
                modname = module.modname

            mod_url = html_mod.url if not (module.url or "").strip() else module.url
            description = (
                html_mod.description
                if not (module.description or "").strip()
                else module.description
            )
            mod_files = _merge_files(module.files, html_mod.files)
            modules.append(
                CourseModule(
                    cmid=module.cmid,
                    name=mod_name,
                    modname=modname,
                    url=mod_url,
                    description=description,
                    visible=module.visible,
                    files=mod_files,
                )
            )

        sections.append(
            CourseSection(
                id=sec.id,
                section_num=sec.section_num,
                name=name,
                summary=summary,
                modules=modules,
                files=files,
            )
        )

    return CourseDetail(
        id=ajax_course.id,
        fullname=fullname,
        shortname=shortname,
        url=url,
        sections=sections,
    )


def parse_courses_fallback_html(html: str, base_url: str) -> list[dict[str, object]]:
    """Fallback HTML parser if AJAX course listing is ever unavailable."""
    soup = _soup(html)
    seen: set[int] = set()
    results: list[dict[str, object]] = []
    for a in soup.select("a[href*='/course/view.php?id=']"):
        href = urljoin(base_url, str(a["href"]))
        m = re.search(r"[?&]id=(\d+)", href)
        if not m:
            continue
        cid = int(m.group(1))
        if cid in seen or cid == 1:
            continue
        name = _clean_ws(a.get_text(" ", strip=True))
        if not name:
            continue
        seen.add(cid)
        results.append({"id": cid, "fullname": name, "shortname": "", "viewurl": href})
    return results
