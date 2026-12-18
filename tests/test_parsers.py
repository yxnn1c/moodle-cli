"""Tests for Moodle 4.x HTML parsers."""

from moodle_cli.parsers import (
    extract_login_error,
    extract_logintoken,
    extract_moodle_cfg,
    extract_user_fullname,
    parse_assignment_page,
    parse_course_page,
    parse_courseformat_state,
    parse_discussion_posts,
    merge_course_details,
    parse_folder_module,
    parse_forum_discussions,
    parse_page_module,
    parse_resource_file_url,
)

BASE = "https://moodle.example.edu"


def test_login_and_cfg_extraction() -> None:
    login_html = """
    <form id="login" method="post">
      <input type="hidden" name="logintoken" value="abc123TOKEN">
      <input name="username"><input type="password" name="password">
    </form>
    <div class="loginerrors"><div class="alert alert-danger">Invalid login, please try again</div></div>
    """
    assert extract_logintoken(login_html) == "abc123TOKEN"
    assert extract_login_error(login_html) == "Invalid login, please try again"

    dash_html = """
    <script>M.cfg = {"wwwroot":"https://moodle.example.edu","sesskey":"Sk9988","userId":42};</script>
    <div class="usermenu"><img class="userpicture" title="Max Mustermann"></div>
    """
    cfg = extract_moodle_cfg(dash_html)
    assert cfg["sesskey"] == "Sk9988"
    assert cfg["userId"] == 42
    assert extract_user_fullname(dash_html) == "Max Mustermann"


def test_parse_course_page_boost_union() -> None:
    html = """
    <div class="page-header-headings"><h1>Datenbanken (WS 2026/27)</h1></div>
    <ul class="topics">
      <li id="section-0" class="section course-section main" data-sectionid="100" data-number="0">
        <h3 class="sectionname">Allgemeines</h3>
        <div class="summary"><p>Willkommen! <a href="https://moodle.example.edu/pluginfile.php/10/course/section/100/syllabus.pdf">Syllabus</a></p></div>
        <ul>
          <li id="module-501" class="activity forum modtype_forum" data-id="501">
            <a class="aalink" href="https://moodle.example.edu/mod/forum/view.php?id=501">
              <span class="instancename">Ankündigungen<span class="accesshide"> Forum</span></span>
            </a>
          </li>
        </ul>
      </li>
      <li id="section-1" class="section course-section main" data-sectionid="101" data-number="1">
        <h3 class="sectionname">Woche 1: ER-Modell</h3>
        <ul>
          <li id="module-502" class="activity resource modtype_resource" data-id="502">
            <a class="aalink" href="https://moodle.example.edu/mod/resource/view.php?id=502">
              <span class="instancename">Vorlesung 01<span class="accesshide"> Datei</span></span>
            </a>
          </li>
          <li id="module-503" class="activity assign modtype_assign" data-id="503">
            <a class="aalink" href="https://moodle.example.edu/mod/assign/view.php?id=503">
              <span class="instancename">Übungsblatt 1<span class="accesshide"> Aufgabe</span></span>
            </a>
          </li>
        </ul>
      </li>
    </ul>
    """
    course = parse_course_page(html, 77, BASE)
    assert course.fullname == "Datenbanken (WS 2026/27)"
    assert len(course.sections) == 2
    assert course.sections[0].name == "Allgemeines"
    assert len(course.sections[0].files) == 1
    assert course.sections[0].files[0].name == "syllabus.pdf"
    assert course.sections[0].modules[0].name == "Ankündigungen"
    assert course.sections[0].modules[0].modname == "forum"
    assert course.sections[1].modules[0].cmid == 502
    assert course.sections[1].modules[0].name == "Vorlesung 01"
    assert course.sections[1].modules[1].modname == "assign"


def test_parse_assignment_german_labels() -> None:
    html = """
    <script>M.cfg = {"courseId": 77, "sesskey": "abc"};</script>
    <div class="page-header-headings"><h1>Übungsblatt 1</h1></div>
    <div role="main">
      <div class="activity-dates">
        <div><strong>Fällig:</strong> Freitag, 20. Dezember 2026, 23:59</div>
      </div>
      <div class="activity-description">
        <p>Erstellen Sie ein <strong>ER-Diagramm</strong>.</p>
        <a href="https://moodle.example.edu/pluginfile.php/99/mod_assign/introattachment/0/blatt1.pdf">blatt1.pdf</a>
      </div>
      <div class="submissionstatustable">
        <table class="generaltable">
          <tr><th>Abgabestatus</th><td>Kein Versuch</td></tr>
          <tr><th>Bewertungsstatus</th><td>Nicht bewertet</td></tr>
          <tr><th>Verbleibende Zeit</th><td>7 Tage 5 Stunden</td></tr>
        </table>
      </div>
    </div>
    """
    assign = parse_assignment_page(html, 503, BASE)
    assert assign.title == "Übungsblatt 1"
    assert assign.course_id == 77
    assert assign.submission_status == "Kein Versuch"
    assert assign.grading_status == "Nicht bewertet"
    assert assign.due_date == "Freitag, 20. Dezember 2026, 23:59"
    assert "**ER-Diagramm**" in assign.description
    assert len(assign.attachments) == 1
    assert assign.attachments[0].name == "blatt1.pdf"


def test_parse_folder_nested_and_page_and_resource() -> None:
    folder_html = """
    <div class="page-header-headings"><h1>Vorlesungsfolien</h1></div>
    <div class="foldertree">
      <ul>
        <li>
          <span class="fp-filename">Vorlesungsfolien</span>
          <ul>
            <li>
              <span class="fp-filename">Kapitel 1</span>
              <ul>
                <li><a href="https://moodle.example.edu/pluginfile.php/5/mod_folder/content/0/Kapitel%201/slides1.pdf"><span class="fp-filename">slides1.pdf</span></a></li>
              </ul>
            </li>
            <li><a href="https://moodle.example.edu/pluginfile.php/5/mod_folder/content/0/readme.txt"><span class="fp-filename">readme.txt</span></a></li>
          </ul>
        </li>
      </ul>
    </div>
    """
    folder = parse_folder_module(folder_html, 600, BASE)
    assert folder.title == "Vorlesungsfolien"
    assert len(folder.files) == 2
    assert folder.files[0].name == "slides1.pdf"
    assert folder.files[0].subfolder == "Kapitel 1"
    assert folder.files[1].name == "readme.txt"
    assert folder.files[1].subfolder is None

    page_html = """
    <div class="page-header-headings"><h1>Prüfungsinfos</h1></div>
    <div role="main"><div class="box generalbox"><h2>Termine</h2><ul><li>Klausur am 15.02.</li></ul></div></div>
    """
    page = parse_page_module(page_html, 601, BASE)
    assert page.title == "Prüfungsinfos"
    assert "## Termine" in page.content_markdown
    assert "- Klausur am 15.02." in page.content_markdown

    embed_html = '<div class="resourceworkaround"><a href="/pluginfile.php/5/mod_resource/content/1/skript.pdf">skript.pdf</a></div>'
    assert parse_resource_file_url(embed_html, BASE) == f"{BASE}/pluginfile.php/5/mod_resource/content/1/skript.pdf"


def test_parse_courseformat_state_multitopic_tabs() -> None:
    import json

    state = {
        "section": [
            {"id": 103, "number": 3, "title": "V3", "cmlist": []},
            {"id": 102, "number": 2, "title": "V2", "cmlist": [504]},
            {
                "id": 100,
                "number": 0,
                "title": "Allgemeines",
                "cmlist": [501],
                "summary": "<p>Willkommen im Kurs.</p>",
            },
            {"id": 101, "number": 1, "title": "V1", "cmlist": [502, 503, 505]},
        ],
        "cm": [
            {
                "id": 501,
                "name": "Ankündigungen",
                "module": "forum",
                "modname": "Forum",
                "url": f"{BASE}/mod/forum/view.php?id=501",
                "visible": True,
                "uservisible": True,
                "sectionid": 100,
                "sectionnumber": 0,
            },
            {
                "id": 502,
                "name": "Vorlesung 01",
                "module": "resource",
                "modname": "Datei",
                "url": f"{BASE}/mod/resource/view.php?id=502",
                "visible": True,
                "uservisible": True,
                "sectionid": 101,
                "sectionnumber": 1,
            },
            {
                "id": 503,
                "name": "Externer Link",
                "modname": "Link/URL",
                "url": f"{BASE}/mod/url/view.php?id=503",
                "visible": True,
                "uservisible": True,
                "sectionid": 101,
                "sectionnumber": 1,
            },
            {
                "id": 505,
                "name": "Fragen",
                "module": "forum",
                "modname": "Forum",
                "url": f"{BASE}/mod/forum/view.php?id=505",
                "visible": True,
                "uservisible": True,
                "sectionid": 101,
                "sectionnumber": 1,
            },
            {
                "id": 504,
                "name": "Übungsblatt 1",
                "module": "assign",
                "modname": "Aufgabe",
                "url": f"{BASE}/mod/assign/view.php?id=504",
                "visible": False,
                "uservisible": False,
                "sectionid": 102,
                "sectionnumber": 2,
            },
            {
                "id": 506,
                "name": "Infos",
                "module": "page",
                "modname": "Textseite",
                "url": f"{BASE}/mod/page/view.php?id=506",
                "visible": True,
                "uservisible": True,
                "sectionid": 103,
                "sectionnumber": 3,
            },
        ],
    }

    course = parse_courseformat_state(
        json.dumps(state),
        77,
        "Datenbanken (WS 2026/27)",
        BASE,
    )
    assert course.fullname == "Datenbanken (WS 2026/27)"
    assert [s.section_num for s in course.sections] == [0, 1, 2, 3]
    assert [s.name for s in course.sections] == ["Allgemeines", "V1", "V2", "V3"]
    assert course.sections[0].summary is not None
    assert "Willkommen im Kurs." in course.sections[0].summary
    assert [m.cmid for m in course.sections[0].modules] == [501]

    v1 = course.sections[1]
    assert [m.cmid for m in v1.modules] == [502, 503, 505]
    assert [m.modname for m in v1.modules] == ["resource", "url", "forum"]
    assert v1.modules[1].url == f"{BASE}/mod/url/view.php?id=503"

    v2 = course.sections[2]
    assert [m.modname for m in v2.modules] == ["assign"]
    assert v2.modules[0].visible is False

    # Module missing from cmlist is attached by sectionnumber/sectionid.
    v3 = course.sections[3]
    assert [m.cmid for m in v3.modules] == [506]
    assert v3.modules[0].modname == "page"

    # Wrapped {"state": ...} payload also works.
    wrapped = parse_courseformat_state(
        {"state": state},
        77,
        "Datenbanken (WS 2026/27)",
        BASE,
    )
    assert len(wrapped.sections) == 4
    assert [s.name for s in wrapped.sections] == ["Allgemeines", "V1", "V2", "V3"]


def test_merge_course_details_keeps_all_tabs() -> None:
    state = {
        "section": [
            {"id": 100, "number": 0, "title": "Allgemeines", "cmlist": [501]},
            {"id": 101, "number": 1, "title": "V1", "cmlist": [502, 503]},
            {"id": 102, "number": 2, "title": "V2", "cmlist": []},
            {"id": 103, "number": 3, "title": "V3", "cmlist": []},
        ],
        "cm": [
            {
                "id": 501,
                "name": "Ankündigungen",
                "module": "forum",
                "modname": "Forum",
                "url": f"{BASE}/mod/forum/view.php?id=501",
                "visible": True,
                "uservisible": True,
                "sectionid": 100,
                "sectionnumber": 0,
            },
            {
                "id": 502,
                "name": "Vorlesung 01",
                "module": "resource",
                "modname": "Datei",
                "url": f"{BASE}/mod/resource/view.php?id=502",
                "visible": True,
                "uservisible": True,
                "sectionid": 101,
                "sectionnumber": 1,
            },
            {
                "id": 503,
                "name": "Übungsblatt 1",
                "module": "assign",
                "modname": "Aufgabe",
                "url": f"{BASE}/mod/assign/view.php?id=503",
                "visible": True,
                "uservisible": True,
                "sectionid": 101,
                "sectionnumber": 1,
            },
        ],
    }
    ajax_course = parse_courseformat_state(state, 77, "", BASE)
    assert ajax_course.fullname == "Course 77"

    html = f"""
    <div class="page-header-headings"><h1>Datenbanken (WS 2026/27)</h1></div>
    <ul>
      <li class="section course-section" data-sectionid="101" data-number="1">
        <h3 class="sectionname">V1</h3>
        <div class="summary"><p>Willkommen in V1! <a href="{BASE}/pluginfile.php/10/course/section/101/syllabus.pdf">Syllabus</a></p></div>
        <ul>
          <li id="module-502" class="activity resource modtype_resource" data-id="502">
            <a class="aalink" href="{BASE}/mod/resource/view.php?id=502"><span class="instancename">Vorlesung 01</span></a>
            <div class="description"><p>Vorlesungsfolien als PDF.</p></div>
            <a href="{BASE}/pluginfile.php/10/mod_resource/content/1/skript.pdf">skript.pdf</a>
          </li>
          <li id="module-503" class="activity assign modtype_assign" data-id="503">
            <a class="aalink" href="{BASE}/mod/assign/view.php?id=503"><span class="instancename">Übungsblatt 1</span></a>
            <div class="description"><p>Abgabe bis Freitag.</p></div>
            <a href="{BASE}/pluginfile.php/10/mod_assign/intro/blatt1.pdf">blatt1.pdf</a>
          </li>
        </ul>
      </li>
    </ul>
    """
    html_course = parse_course_page(html, 77, BASE)
    merged = merge_course_details(ajax_course, html_course)

    assert merged.fullname == "Datenbanken (WS 2026/27)"
    assert [s.name for s in merged.sections] == ["Allgemeines", "V1", "V2", "V3"]
    assert merged.sections[0].modules[0].cmid == 501

    v1 = merged.sections[1]
    assert v1.summary is not None and "Willkommen in V1!" in v1.summary
    assert [f.name for f in v1.files] == ["syllabus.pdf"]
    assert [m.cmid for m in v1.modules] == [502, 503]
    assert v1.modules[0].description == "Vorlesungsfolien als PDF."
    assert [f.name for f in v1.modules[0].files] == ["skript.pdf"]
    assert v1.modules[1].description == "Abgabe bis Freitag."
    assert [f.name for f in v1.modules[1].files] == ["blatt1.pdf"]

    # Sections/tabs without HTML representation are preserved from AJAX state.
    assert merged.sections[2].modules == []
    assert merged.sections[3].modules == []

    # Empty AJAX state falls back to HTML sections.
    empty_ajax = parse_courseformat_state({}, 77, html_course.fullname, BASE)
    fallback = merge_course_details(empty_ajax, html_course)
    assert [s.name for s in fallback.sections] == ["V1"]


def test_parse_forum_and_discussion() -> None:
    forum_html = """
    <table class="discussion-list">
      <tbody>
        <tr class="discussion pinned">
          <th><a href="https://moodle.example.edu/mod/forum/discuss.php?d=9001" title="Raumänderung">Raumänderung</a></th>
          <td class="author"><div class="author-info"><div class="text-truncate">Prof. Dr. Beispiel</div><time>10 Dec 2026</time></div></td>
          <td class="replies">2</td>
        </tr>
      </tbody>
    </table>
    """
    discussions = parse_forum_discussions(forum_html, 501, 77, "Datenbanken", BASE)
    assert len(discussions) == 1
    assert discussions[0].id == 9001
    assert discussions[0].pinned is True
    assert discussions[0].author == "Prof. Dr. Beispiel"
    assert discussions[0].replies == 2

    discuss_html = """
    <h3 class="discussionname">Raumänderung</h3>
    <article class="forum-post-container" data-post-id="12001">
      <header>
        <h3 class="h6">Raumänderung</h3>
        <address><a href="/user/view.php?id=3">Prof. Dr. Beispiel</a></address>
        <time>10 Dec 2026, 09:00</time>
      </header>
      <div class="post-content-container"><p>Die Vorlesung findet in <b>Haus 4, Raum 201</b> statt.</p></div>
    </article>
    """
    detail = parse_discussion_posts(discuss_html, 9001, BASE)
    assert detail.subject == "Raumänderung"
    assert len(detail.posts) == 1
    assert detail.posts[0].author == "Prof. Dr. Beispiel"
    assert "**Haus 4, Raum 201**" in detail.posts[0].body_markdown
