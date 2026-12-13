"""Incremental local course synchronizer for Moodle materials."""

from __future__ import annotations

import json
import re
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

from .client import MoodleClient, MoodleError
from .models import FileAttachment, SyncAction, SyncReport

MANIFEST_FILENAME = ".moodle-sync.json"


def sanitize_name(name: str, *, max_len: int = 100, fallback: str = "item") -> str:
    """Turn a Moodle course/section/file name into a safe filesystem segment."""
    cleaned = name.strip().replace("/", "-").replace("\\", "-")
    cleaned = re.sub(r'[:*?"<>|\x00-\x1f]', "_", cleaned)
    cleaned = re.sub(r"\s+", " ", cleaned).strip(" .")
    if not cleaned or cleaned in {".", ".."}:
        return fallback
    if len(cleaned) > max_len:
        # Preserve file extension if present
        p = Path(cleaned)
        if p.suffix and len(p.suffix) <= 12:
            stem = p.stem[: max_len - len(p.suffix)].rstrip(" .")
            cleaned = f"{stem}{p.suffix}"
        else:
            cleaned = cleaned[:max_len].rstrip(" .")
    return cleaned or fallback


def _load_manifest(course_dir: Path) -> dict[str, Any]:
    path = course_dir / MANIFEST_FILENAME
    if not path.exists():
        return {"version": 1, "files": {}}
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
        if isinstance(data, dict) and isinstance(data.get("files"), dict):
            return data
    except (OSError, json.JSONDecodeError):
        pass
    return {"version": 1, "files": {}}


def _save_manifest(course_dir: Path, manifest: dict[str, Any]) -> None:
    course_dir.mkdir(parents=True, exist_ok=True)
    path = course_dir / MANIFEST_FILENAME
    tmp = path.with_suffix(".json.tmp")
    tmp.write_text(json.dumps(manifest, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    tmp.replace(path)


def _write_text_if_changed(path: Path, content: str, *, dry_run: bool) -> SyncAction:
    if path.exists():
        try:
            if path.read_text(encoding="utf-8") == content:
                return SyncAction(status="skipped", kind="markdown", path=str(path), detail="unchanged")
        except OSError:
            pass
    if dry_run:
        return SyncAction(status="dry_run", kind="markdown", path=str(path), detail="would write")
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(content, encoding="utf-8")
    return SyncAction(
        status="written",
        kind="markdown",
        path=str(path),
        bytes=len(content.encode("utf-8")),
    )


def _should_skip_file(
    client: MoodleClient,
    url: str,
    target: Path,
    manifest_files: dict[str, Any],
    *,
    force: bool,
    check_remote: bool,
) -> bool:
    if force or not target.exists():
        return False
    prev = manifest_files.get(url)
    if not isinstance(prev, dict):
        return False
    if not check_remote:
        return True

    remote = client.head_file(url)
    if not remote:
        # HEAD unsupported or empty: trust existing manifest + matching file size
        prev_len = prev.get("content_length")
        if prev_len and str(target.stat().st_size) == str(prev_len):
            return True
        return True

    if prev.get("etag") and remote.get("etag") and prev["etag"] == remote["etag"]:
        return True
    if (
        prev.get("last_modified")
        and remote.get("last_modified")
        and prev["last_modified"] == remote["last_modified"]
        and (
            not remote.get("content_length")
            or str(prev.get("content_length")) == str(remote.get("content_length"))
        )
    ):
        return True
    if (
        not remote.get("etag")
        and not remote.get("last_modified")
        and prev.get("content_length")
        and remote.get("content_length")
        and str(prev["content_length"]) == str(remote["content_length"])
    ):
        return True
    return False


def _sync_file(
    client: MoodleClient,
    att: FileAttachment,
    target_dir: Path,
    manifest_files: dict[str, Any],
    *,
    dry_run: bool,
    force: bool,
    check_remote: bool,
    kind: str = "file",
) -> SyncAction:
    sub = target_dir
    if att.subfolder:
        for part in Path(att.subfolder).parts:
            sub = sub / sanitize_name(part, fallback="sub")
    fname = sanitize_name(att.name, fallback="file")
    target = sub / fname

    if _should_skip_file(client, att.url, target, manifest_files, force=force, check_remote=check_remote):
        return SyncAction(
            status="skipped",
            kind=kind,
            path=str(target),
            source_url=att.url,
            detail="up to date",
        )

    if dry_run:
        return SyncAction(
            status="dry_run",
            kind=kind,
            path=str(target),
            source_url=att.url,
            detail="would download",
        )

    try:
        saved_path, nbytes, meta = client.download_file(att.url, target)
        manifest_files[att.url] = {
            "path": str(saved_path),
            "etag": meta.get("etag"),
            "last_modified": meta.get("last_modified"),
            "content_length": meta.get("content_length") or str(nbytes),
            "synced_at": datetime.now(timezone.utc).isoformat(),
        }
        return SyncAction(
            status="downloaded",
            kind=kind,
            path=str(saved_path),
            source_url=att.url,
            bytes=nbytes,
        )
    except Exception as exc:
        return SyncAction(
            status="failed",
            kind=kind,
            path=str(target),
            source_url=att.url,
            detail=str(exc),
        )


def sync_course(
    client: MoodleClient,
    course_id: int,
    dest_root: Path,
    *,
    dry_run: bool = False,
    force: bool = False,
    check_remote: bool = True,
    include_forums: bool = False,
) -> SyncReport:
    """Incrementally synchronize a single Moodle course into dest_root."""
    course = client.get_course(course_id)
    course_slug = f"{course.id}-{sanitize_name(course.fullname, max_len=70, fallback=f'course-{course.id}')}"
    course_dir = dest_root / course_slug

    manifest = _load_manifest(course_dir)
    manifest_files: dict[str, Any] = manifest.setdefault("files", {})

    actions: list[SyncAction] = []

    for sec in course.sections:
        sec_slug = f"{sec.section_num:02d}-{sanitize_name(sec.name, max_len=60, fallback=f'section-{sec.section_num}')}"
        sec_dir = course_dir / sec_slug

        # Inline section attachments
        for att in sec.files:
            actions.append(
                _sync_file(
                    client,
                    att,
                    sec_dir,
                    manifest_files,
                    dry_run=dry_run,
                    force=force,
                    check_remote=check_remote,
                    kind="section_file",
                )
            )

        for mod in sec.modules:
            if mod.modname == "resource":
                try:
                    att = client.resolve_resource(mod.cmid)
                except MoodleError as exc:
                    actions.append(
                        SyncAction(
                            status="failed",
                            kind="resource",
                            path=str(sec_dir / sanitize_name(mod.name)),
                            source_url=mod.url,
                            detail=str(exc),
                        )
                    )
                    continue
                if att:
                    actions.append(
                        _sync_file(
                            client,
                            att,
                            sec_dir,
                            manifest_files,
                            dry_run=dry_run,
                            force=force,
                            check_remote=check_remote,
                            kind="resource",
                        )
                    )

            elif mod.modname == "folder":
                try:
                    folder = client.get_folder(mod.cmid)
                except MoodleError as exc:
                    actions.append(
                        SyncAction(
                            status="failed",
                            kind="folder",
                            path=str(sec_dir / sanitize_name(mod.name)),
                            source_url=mod.url,
                            detail=str(exc),
                        )
                    )
                    continue
                folder_dir = sec_dir / sanitize_name(folder.title or mod.name, max_len=60, fallback=f"folder-{mod.cmid}")
                for att in folder.files:
                    actions.append(
                        _sync_file(
                            client,
                            att,
                            folder_dir,
                            manifest_files,
                            dry_run=dry_run,
                            force=force,
                            check_remote=check_remote,
                            kind="folder_file",
                        )
                    )

            elif mod.modname == "assign":
                try:
                    assign = client.get_assignment(mod.cmid)
                except MoodleError as exc:
                    actions.append(
                        SyncAction(
                            status="failed",
                            kind="assignment",
                            path=str(sec_dir / sanitize_name(mod.name)),
                            source_url=mod.url,
                            detail=str(exc),
                        )
                    )
                    continue
                assign_dir = sec_dir / sanitize_name(assign.title or mod.name, max_len=60, fallback=f"assign-{mod.cmid}")
                lines = [f"# {assign.title}", "", f"- URL: {assign.url}"]
                if assign.due_date:
                    lines.append(f"- Due: {assign.due_date}")
                if assign.submission_status:
                    lines.append(f"- Submission status: {assign.submission_status}")
                if assign.grading_status:
                    lines.append(f"- Grading status: {assign.grading_status}")
                if assign.description:
                    lines.extend(["", "## Description", "", assign.description])
                lines.append("")
                actions.append(
                    _write_text_if_changed(assign_dir / "assignment.md", "\n".join(lines), dry_run=dry_run)
                )
                for att in assign.attachments:
                    actions.append(
                        _sync_file(
                            client,
                            att,
                            assign_dir,
                            manifest_files,
                            dry_run=dry_run,
                            force=force,
                            check_remote=check_remote,
                            kind="assignment_file",
                        )
                    )

            elif mod.modname == "page":
                try:
                    page = client.get_page(mod.cmid)
                except MoodleError as exc:
                    actions.append(
                        SyncAction(
                            status="failed",
                            kind="page",
                            path=str(sec_dir / f"{sanitize_name(mod.name)}.md"),
                            source_url=mod.url,
                            detail=str(exc),
                        )
                    )
                    continue
                md = f"# {page.title}\n\nSource: {page.url}\n\n{page.content_markdown}\n"
                actions.append(
                    _write_text_if_changed(
                        sec_dir / f"{sanitize_name(page.title or mod.name, max_len=60)}.md",
                        md,
                        dry_run=dry_run,
                    )
                )
                for att in page.attachments:
                    actions.append(
                        _sync_file(
                            client,
                            att,
                            sec_dir,
                            manifest_files,
                            dry_run=dry_run,
                            force=force,
                            check_remote=check_remote,
                            kind="page_file",
                        )
                    )

            elif mod.modname == "url":
                try:
                    target_url = client.resolve_url_module(mod.cmid)
                except MoodleError as exc:
                    actions.append(
                        SyncAction(
                            status="failed",
                            kind="url",
                            path=str(sec_dir / f"{sanitize_name(mod.name)}.url.md"),
                            source_url=mod.url,
                            detail=str(exc),
                        )
                    )
                    continue
                if target_url:
                    md = f"# {mod.name}\n\n- Link: {target_url}\n- Moodle: {mod.url}\n"
                    if mod.description:
                        md += f"\n{mod.description}\n"
                    actions.append(
                        _write_text_if_changed(
                            sec_dir / f"{sanitize_name(mod.name, max_len=60)}.url.md",
                            md,
                            dry_run=dry_run,
                        )
                    )

            elif mod.modname == "forum" and include_forums:
                try:
                    discussions = client.list_discussions(
                        mod.cmid,
                        course_id=course.id,
                        course_name=course.fullname,
                        limit=30,
                    )
                except MoodleError as exc:
                    actions.append(
                        SyncAction(
                            status="failed",
                            kind="forum",
                            path=str(course_dir / "forums" / sanitize_name(mod.name)),
                            source_url=mod.url,
                            detail=str(exc),
                        )
                    )
                    continue
                forum_dir = course_dir / "forums" / sanitize_name(mod.name, max_len=60, fallback=f"forum-{mod.cmid}")
                for d in discussions:
                    try:
                        detail = client.get_discussion(d.id)
                    except MoodleError:
                        continue
                    post_blocks = [f"# {detail.subject}", "", f"URL: {detail.url}", ""]
                    for p in detail.posts:
                        header = f"## {p.subject or detail.subject}"
                        meta = " — ".join(x for x in (p.author, p.created) if x)
                        post_blocks.append(header)
                        if meta:
                            post_blocks.append(f"*{meta}*")
                        post_blocks.append("")
                        post_blocks.append(p.body_markdown)
                        post_blocks.append("")
                    fname = f"{d.id}-{sanitize_name(d.subject, max_len=55, fallback='post')}.md"
                    actions.append(
                        _write_text_if_changed(forum_dir / fname, "\n".join(post_blocks), dry_run=dry_run)
                    )

            else:
                # Inline pluginfile attachments on labels or other modules
                for att in mod.files:
                    actions.append(
                        _sync_file(
                            client,
                            att,
                            sec_dir,
                            manifest_files,
                            dry_run=dry_run,
                            force=force,
                            check_remote=check_remote,
                            kind="inline_file",
                        )
                    )

    if not dry_run:
        manifest["course_id"] = course.id
        manifest["course_name"] = course.fullname
        manifest["last_sync"] = datetime.now(timezone.utc).isoformat()
        _save_manifest(course_dir, manifest)

    return SyncReport(
        course_id=course.id,
        course_name=course.fullname,
        output_dir=str(course_dir),
        dry_run=dry_run,
        downloaded=sum(1 for a in actions if a.status == "downloaded"),
        written=sum(1 for a in actions if a.status == "written"),
        skipped=sum(1 for a in actions if a.status == "skipped"),
        failed=sum(1 for a in actions if a.status == "failed"),
        actions=actions,
    )
