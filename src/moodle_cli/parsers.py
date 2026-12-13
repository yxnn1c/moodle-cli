"""Resilient HTML & Moodle 4.x (Boost / Boost Union) parsers."""

from __future__ import annotations

import json
import re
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
