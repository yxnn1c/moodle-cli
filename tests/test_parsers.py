"""Tests for Moodle 4.x HTML parsers."""

from moodle_cli.parsers import (
    extract_login_error,
    extract_logintoken,
    extract_moodle_cfg,
    extract_user_fullname,
    parse_assignment_page,
    parse_course_page,
    parse_discussion_posts,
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
