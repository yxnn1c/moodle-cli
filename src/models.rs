//! Shared domain models and error types for moodle-cli, TUI, and MCP server.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum MoodleError {
    #[error("{0}")]
    Auth(String),

    #[error("Moodle AJAX error ({code}): {message}")]
    Ajax { code: String, message: String },

    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, MoodleError>;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UserInfo {
    pub base_url: String,
    pub site_name: Option<String>,
    pub logged_in: bool,
    pub user_id: Option<u64>,
    pub username: Option<String>,
    pub fullname: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Course {
    pub id: u64,
    pub fullname: String,
    #[serde(default)]
    pub shortname: String,
    pub category: Option<String>,
    pub view_url: String,
    pub start_date: Option<String>,
    pub end_date: Option<String>,
    pub progress: Option<f64>,
    #[serde(default)]
    pub is_favourite: bool,
    #[serde(default)]
    pub hidden: bool,
    pub classification: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileAttachment {
    pub name: String,
    pub url: String,
    pub mime_type: Option<String>,
    pub size: Option<u64>,
    pub subfolder: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CourseModule {
    pub cmid: u64,
    pub name: String,
    pub modname: String,
    pub url: String,
    pub description: Option<String>,
    #[serde(default = "default_true")]
    pub visible: bool,
    #[serde(default)]
    pub files: Vec<FileAttachment>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CourseSection {
    pub id: Option<u64>,
    pub section_num: u64,
    pub name: String,
    pub summary: Option<String>,
    #[serde(default)]
    pub modules: Vec<CourseModule>,
    #[serde(default)]
    pub files: Vec<FileAttachment>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CourseDetail {
    pub id: u64,
    pub fullname: String,
    pub shortname: Option<String>,
    pub url: String,
    #[serde(default)]
    pub sections: Vec<CourseSection>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeadlineEvent {
    pub id: u64,
    pub name: String,
    pub course_id: Option<u64>,
    pub course_name: Option<String>,
    pub modname: Option<String>,
    pub cmid: Option<u64>,
    pub due_at: Option<String>,
    pub due_timestamp: Option<i64>,
    #[serde(default)]
    pub overdue: bool,
    pub description: Option<String>,
    pub url: Option<String>,
    pub action_name: Option<String>,
    pub action_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AssignmentDetail {
    pub cmid: u64,
    pub course_id: Option<u64>,
    pub title: String,
    pub url: String,
    #[serde(default)]
    pub description: String,
    pub submission_status: Option<String>,
    pub grading_status: Option<String>,
    pub due_date: Option<String>,
    pub time_remaining: Option<String>,
    pub last_modified: Option<String>,
    #[serde(default)]
    pub status_rows: BTreeMap<String, String>,
    #[serde(default)]
    pub attachments: Vec<FileAttachment>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PageDetail {
    pub cmid: u64,
    pub title: String,
    pub url: String,
    #[serde(default)]
    pub content_markdown: String,
    #[serde(default)]
    pub attachments: Vec<FileAttachment>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FolderDetail {
    pub cmid: u64,
    pub title: String,
    pub url: String,
    pub description: Option<String>,
    #[serde(default)]
    pub files: Vec<FileAttachment>,
    pub download_zip_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ForumSummary {
    pub cmid: u64,
    pub course_id: u64,
    pub course_name: Option<String>,
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub is_announcements: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ForumDiscussionSummary {
    pub id: u64,
    pub forum_cmid: Option<u64>,
    pub course_id: Option<u64>,
    pub course_name: Option<String>,
    pub subject: String,
    pub author: Option<String>,
    pub created: Option<String>,
    pub last_post: Option<String>,
    pub replies: Option<u64>,
    #[serde(default)]
    pub pinned: bool,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ForumPost {
    pub id: Option<u64>,
    #[serde(default)]
    pub subject: String,
    pub author: Option<String>,
    pub created: Option<String>,
    #[serde(default)]
    pub body_markdown: String,
    #[serde(default)]
    pub attachments: Vec<FileAttachment>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ForumDiscussionDetail {
    pub id: u64,
    pub subject: String,
    pub url: String,
    #[serde(default)]
    pub posts: Vec<ForumPost>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SyncStatus {
    Downloaded,
    Skipped,
    Written,
    Failed,
    DryRun,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncAction {
    pub status: SyncStatus,
    pub kind: String,
    pub path: String,
    pub source_url: Option<String>,
    pub bytes: Option<u64>,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncReport {
    pub course_id: u64,
    pub course_name: String,
    pub output_dir: String,
    pub dry_run: bool,
    pub downloaded: usize,
    pub written: usize,
    pub skipped: usize,
    pub failed: usize,
    #[serde(default)]
    pub actions: Vec<SyncAction>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RemoteFileMeta {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub content_length: Option<String>,
    pub content_type: Option<String>,
}
