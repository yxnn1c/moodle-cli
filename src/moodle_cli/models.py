"""Typed data models for moodle-cli and MCP responses."""

from __future__ import annotations

from typing import Literal

from pydantic import BaseModel, Field


class UserInfo(BaseModel):
    base_url: str
    site_name: str | None = None
    logged_in: bool = False
    user_id: int | None = None
    username: str | None = None
    fullname: str | None = None


class Course(BaseModel):
    id: int
    fullname: str
    shortname: str = ""
    category: str | None = None
    view_url: str
    start_date: str | None = None
    end_date: str | None = None
    progress: float | None = None
    is_favourite: bool = False
    hidden: bool = False
    classification: str | None = None


class FileAttachment(BaseModel):
    name: str
    url: str
    mime_type: str | None = None
    size: int | None = None
    subfolder: str | None = None


class CourseModule(BaseModel):
    cmid: int
    name: str
    modname: str
    url: str
    description: str | None = None
    visible: bool = True
    files: list[FileAttachment] = Field(default_factory=list)


class CourseSection(BaseModel):
    id: int | None = None
    section_num: int
    name: str
    summary: str | None = None
    modules: list[CourseModule] = Field(default_factory=list)
    files: list[FileAttachment] = Field(default_factory=list)


class CourseDetail(BaseModel):
    id: int
    fullname: str
    shortname: str | None = None
    url: str
    sections: list[CourseSection] = Field(default_factory=list)


class DeadlineEvent(BaseModel):
    id: int
    name: str
    course_id: int | None = None
    course_name: str | None = None
    modname: str | None = None
    cmid: int | None = None
    due_at: str | None = None
    due_timestamp: int | None = None
    overdue: bool = False
    description: str | None = None
    url: str | None = None
    action_name: str | None = None
    action_url: str | None = None


class AssignmentDetail(BaseModel):
    cmid: int
    course_id: int | None = None
    title: str
    url: str
    description: str = ""
    submission_status: str | None = None
    grading_status: str | None = None
    due_date: str | None = None
    time_remaining: str | None = None
    last_modified: str | None = None
    status_rows: dict[str, str] = Field(default_factory=dict)
    attachments: list[FileAttachment] = Field(default_factory=list)


class PageDetail(BaseModel):
    cmid: int
    title: str
    url: str
    content_markdown: str = ""
    attachments: list[FileAttachment] = Field(default_factory=list)


class FolderDetail(BaseModel):
    cmid: int
    title: str
    url: str
    description: str | None = None
    files: list[FileAttachment] = Field(default_factory=list)
    download_zip_url: str | None = None


class ForumSummary(BaseModel):
    cmid: int
    course_id: int
    course_name: str | None = None
    name: str
    url: str
    is_announcements: bool = False


class ForumDiscussionSummary(BaseModel):
    id: int
    forum_cmid: int | None = None
    course_id: int | None = None
    course_name: str | None = None
    subject: str
    author: str | None = None
    created: str | None = None
    last_post: str | None = None
    replies: int | None = None
    pinned: bool = False
    url: str


class ForumPost(BaseModel):
    id: int | None = None
    subject: str = ""
    author: str | None = None
    created: str | None = None
    body_markdown: str = ""
    attachments: list[FileAttachment] = Field(default_factory=list)


class ForumDiscussionDetail(BaseModel):
    id: int
    subject: str
    url: str
    posts: list[ForumPost] = Field(default_factory=list)


class SyncAction(BaseModel):
    status: Literal["downloaded", "skipped", "written", "failed", "dry_run"]
    kind: str
    path: str
    source_url: str | None = None
    bytes: int | None = None
    detail: str | None = None


class SyncReport(BaseModel):
    course_id: int
    course_name: str
    output_dir: str
    dry_run: bool = False
    downloaded: int = 0
    written: int = 0
    skipped: int = 0
    failed: int = 0
    actions: list[SyncAction] = Field(default_factory=list)
