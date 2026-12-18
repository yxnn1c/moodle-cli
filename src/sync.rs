//! Incremental local course synchronizer for Moodle materials.

use crate::client::MoodleClient;
use crate::models::{
    FileAttachment, MoodleError, RemoteFileMeta, Result, SyncAction, SyncReport, SyncStatus,
};
use chrono::Utc;
use serde_json::{json, Map as JsonMap, Value};
use std::path::{Component, Path};

const MANIFEST_FILENAME: &str = ".moodle-sync.json";

#[derive(Debug, Clone, Copy)]
pub struct SyncOptions {
    pub dry_run: bool,
    pub force: bool,
    pub check_remote: bool,
    pub include_forums: bool,
}

impl Default for SyncOptions {
    fn default() -> Self {
        Self {
            dry_run: false,
            force: false,
            check_remote: true,
            include_forums: false,
        }
    }
}

pub fn sanitize_name(name: &str, max_len: usize, fallback: &str) -> String {
    let mut cleaned: String = name
        .trim()
        .chars()
        .map(|ch| {
            if ch == '/' || ch == '\\' {
                '-'
            } else if matches!(ch, ':' | '*' | '?' | '"' | '<' | '>' | '|')
                || (ch as u32) <= 0x1f
            {
                '_'
            } else {
                ch
            }
        })
        .collect();
    cleaned = cleaned
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    cleaned = cleaned
        .trim_matches(|ch| ch == ' ' || ch == '.')
        .to_string();

    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        return fallback.to_string();
    }

    if cleaned.chars().count() > max_len {
        let path = Path::new(&cleaned);
        let suffix = path
            .extension()
            .map(|ext| format!(".{}", ext.to_string_lossy()))
            .filter(|suffix| suffix.chars().count() <= 12);
        if let Some(suffix) = suffix {
            let suffix_len = suffix.chars().count();
            let budget = max_len.saturating_sub(suffix_len);
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            let truncated: String = stem.chars().take(budget).collect();
            let truncated = truncated
                .trim_end_matches(|ch| ch == ' ' || ch == '.')
                .to_string();
            cleaned = format!("{truncated}{suffix}");
        } else {
            let truncated: String = cleaned.chars().take(max_len).collect();
            cleaned = truncated
                .trim_end_matches(|ch| ch == ' ' || ch == '.')
                .to_string();
        }
    }

    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        fallback.to_string()
    } else {
        cleaned
    }
}

fn load_manifest(course_dir: &Path) -> Value {
    let fallback = || json!({"version": 1, "files": {}});
    let path = course_dir.join(MANIFEST_FILENAME);
    let Ok(raw) = std::fs::read_to_string(path) else {
        return fallback();
    };
    let Ok(data) = serde_json::from_str::<Value>(&raw) else {
        return fallback();
    };
    if data.is_object() && data.get("files").and_then(Value::as_object).is_some() {
        data
    } else {
        fallback()
    }
}

fn save_manifest(course_dir: &Path, manifest: &Value) -> Result<()> {
    std::fs::create_dir_all(course_dir)?;
    let path = course_dir.join(MANIFEST_FILENAME);
    let tmp = course_dir.join(format!("{MANIFEST_FILENAME}.tmp"));
    let mut content = serde_json::to_string_pretty(manifest)?;
    content.push('\n');
    std::fs::write(&tmp, content.as_bytes())?;
    if let Err(err) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(MoodleError::Io(err));
    }
    Ok(())
}

fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let file_name = path.file_name().ok_or_else(|| {
        MoodleError::Other(format!("Invalid output path: {}", path.display()))
    })?;
    let mut tmp_name = file_name.to_os_string();
    tmp_name.push(".tmp");
    let tmp = path.with_file_name(tmp_name);
    std::fs::write(&tmp, bytes)?;
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(MoodleError::Io(err));
    }
    Ok(())
}

fn write_text_if_changed(path: &Path, content: &str, dry_run: bool) -> SyncAction {
    if path.exists() {
        if let Ok(existing) = std::fs::read_to_string(path) {
            if existing == content {
                return SyncAction {
                    status: SyncStatus::Skipped,
                    kind: "markdown".to_string(),
                    path: path.to_string_lossy().to_string(),
                    source_url: None,
                    bytes: None,
                    detail: Some("unchanged".to_string()),
                };
            }
        }
    }
    if dry_run {
        return SyncAction {
            status: SyncStatus::DryRun,
            kind: "markdown".to_string(),
            path: path.to_string_lossy().to_string(),
            source_url: None,
            bytes: None,
            detail: Some("would write".to_string()),
        };
    }
    match atomic_write(path, content.as_bytes()) {
        Ok(()) => SyncAction {
            status: SyncStatus::Written,
            kind: "markdown".to_string(),
            path: path.to_string_lossy().to_string(),
            source_url: None,
            bytes: Some(content.len() as u64),
            detail: None,
        },
        Err(err) => SyncAction {
            status: SyncStatus::Failed,
            kind: "markdown".to_string(),
            path: path.to_string_lossy().to_string(),
            source_url: None,
            bytes: None,
            detail: Some(err.to_string()),
        },
    }
}

fn remote_is_empty(meta: &RemoteFileMeta) -> bool {
    let empty = |v: &Option<String>| v.as_deref().map(str::is_empty).unwrap_or(true);
    empty(&meta.etag)
        && empty(&meta.last_modified)
        && empty(&meta.content_length)
        && empty(&meta.content_type)
}

fn entry_str(prev: &Value, key: &str) -> Option<String> {
    match prev.get(key)? {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

async fn should_skip_file(
    client: &mut MoodleClient,
    url: &str,
    target: &Path,
    manifest_files: &JsonMap<String, Value>,
    force: bool,
    check_remote: bool,
) -> bool {
    if force || !target.exists() {
        return false;
    }
    let Some(prev) = manifest_files.get(url) else {
        return false;
    };
    if !prev.is_object() {
        return false;
    }
    if !check_remote {
        return true;
    }

    let remote = client.head_file(url).await;
    if remote_is_empty(&remote) {
        return true;
    }

    let prev_etag = entry_str(prev, "etag");
    let remote_etag = remote.etag.clone().filter(|s| !s.is_empty());
    if let (Some(prev_etag), Some(remote_etag)) = (&prev_etag, &remote_etag) {
        if prev_etag == remote_etag {
            return true;
        }
    }

    let prev_lm = entry_str(prev, "last_modified");
    let remote_lm = remote.last_modified.clone().filter(|s| !s.is_empty());
    if let (Some(prev_lm), Some(remote_lm)) = (&prev_lm, &remote_lm) {
        if prev_lm == remote_lm {
            let remote_len = remote
                .content_length
                .clone()
                .filter(|s| !s.is_empty());
            if remote_len.is_none() {
                return true;
            }
            let prev_len = entry_str(prev, "content_length");
            if prev_len.is_some() && prev_len == remote_len {
                return true;
            }
        }
    }

    if remote_etag.is_none() && remote_lm.is_none() {
        let prev_len = entry_str(prev, "content_length");
        let remote_len = remote
            .content_length
            .clone()
            .filter(|s| !s.is_empty());
        if prev_len.is_some() && prev_len == remote_len {
            return true;
        }
    }

    false
}

fn manifest_entry(path: &Path, meta: &RemoteFileMeta, nbytes: u64) -> Value {
    let content_length = meta
        .content_length
        .clone()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| nbytes.to_string());
    json!({
        "path": path.to_string_lossy().to_string(),
        "etag": meta.etag.clone(),
        "last_modified": meta.last_modified.clone(),
        "content_length": content_length,
        "synced_at": Utc::now().to_rfc3339(),
    })
}

async fn sync_file(
    client: &mut MoodleClient,
    att: &FileAttachment,
    target_dir: &Path,
    manifest_files: &mut JsonMap<String, Value>,
    opts: SyncOptions,
    kind: &str,
) -> SyncAction {
    let mut sub = target_dir.to_path_buf();
    if let Some(subfolder) = &att.subfolder {
        for part in Path::new(subfolder).components() {
            if let Component::Normal(name) = part {
                if let Some(name_str) = name.to_str() {
                    sub = sub.join(sanitize_name(name_str, 100, "sub"));
                }
            }
        }
    }
    let fname = sanitize_name(&att.name, 100, "file");
    let target = sub.join(fname);

    if should_skip_file(
        client,
        &att.url,
        &target,
        manifest_files,
        opts.force,
        opts.check_remote,
    )
    .await
    {
        return SyncAction {
            status: SyncStatus::Skipped,
            kind: kind.to_string(),
            path: target.to_string_lossy().to_string(),
            source_url: Some(att.url.clone()),
            bytes: None,
            detail: Some("up to date".to_string()),
        };
    }

    if opts.dry_run {
        return SyncAction {
            status: SyncStatus::DryRun,
            kind: kind.to_string(),
            path: target.to_string_lossy().to_string(),
            source_url: Some(att.url.clone()),
            bytes: None,
            detail: Some("would download".to_string()),
        };
    }

    match client.download_file(&att.url, &target).await {
        Ok((saved_path, nbytes, meta)) => {
            manifest_files.insert(att.url.clone(), manifest_entry(&saved_path, &meta, nbytes));
            SyncAction {
                status: SyncStatus::Downloaded,
                kind: kind.to_string(),
                path: saved_path.to_string_lossy().to_string(),
                source_url: Some(att.url.clone()),
                bytes: Some(nbytes),
                detail: None,
            }
        }
        Err(err) => SyncAction {
            status: SyncStatus::Failed,
            kind: kind.to_string(),
            path: target.to_string_lossy().to_string(),
            source_url: Some(att.url.clone()),
            bytes: None,
            detail: Some(err.to_string()),
        },
    }
}

pub async fn sync_course(
    client: &mut MoodleClient,
    course_id: u64,
    dest_root: &Path,
    opts: SyncOptions,
) -> Result<SyncReport> {
    let course = client.get_course(course_id).await?;
    let course_slug = format!(
        "{}-{}",
        course.id,
        sanitize_name(
            &course.fullname,
            70,
            &format!("course-{}", course.id)
        )
    );
    let course_dir = dest_root.join(&course_slug);

    let mut manifest = load_manifest(&course_dir);
    if !manifest.is_object() {
        manifest = json!({"version": 1, "files": {}});
    }
    let mut manifest_files: JsonMap<String, Value> = manifest
        .get("files")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    let mut actions: Vec<SyncAction> = Vec::new();

    for sec in &course.sections {
        let sec_slug = format!(
            "{:02}-{}",
            sec.section_num,
            sanitize_name(
                &sec.name,
                60,
                &format!("section-{}", sec.section_num)
            )
        );
        let sec_dir = course_dir.join(&sec_slug);

        for att in &sec.files {
            actions.push(
                sync_file(
                    client,
                    att,
                    &sec_dir,
                    &mut manifest_files,
                    opts,
                    "section_file",
                )
                .await,
            );
        }

        for module in &sec.modules {
            match module.modname.as_str() {
                "resource" => match client.resolve_resource(module.cmid).await {
                    Err(err) => {
                        actions.push(SyncAction {
                            status: SyncStatus::Failed,
                            kind: "resource".to_string(),
                            path: sec_dir
                                .join(sanitize_name(&module.name, 100, "item"))
                                .to_string_lossy()
                                .to_string(),
                            source_url: Some(module.url.clone()),
                            bytes: None,
                            detail: Some(err.to_string()),
                        });
                    }
                    Ok(None) => {}
                    Ok(Some(att)) => {
                        actions.push(
                            sync_file(
                                client,
                                &att,
                                &sec_dir,
                                &mut manifest_files,
                                opts,
                                "resource",
                            )
                            .await,
                        );
                    }
                },
                "folder" => match client.get_folder(module.cmid).await {
                    Err(err) => {
                        actions.push(SyncAction {
                            status: SyncStatus::Failed,
                            kind: "folder".to_string(),
                            path: sec_dir
                                .join(sanitize_name(&module.name, 100, "item"))
                                .to_string_lossy()
                                .to_string(),
                            source_url: Some(module.url.clone()),
                            bytes: None,
                            detail: Some(err.to_string()),
                        });
                    }
                    Ok(folder) => {
                        let folder_title = if folder.title.trim().is_empty() {
                            module.name.as_str()
                        } else {
                            folder.title.as_str()
                        };
                        let folder_dir = sec_dir.join(sanitize_name(
                            folder_title,
                            60,
                            &format!("folder-{}", module.cmid),
                        ));
                        for att in &folder.files {
                            actions.push(
                                sync_file(
                                    client,
                                    att,
                                    &folder_dir,
                                    &mut manifest_files,
                                    opts,
                                    "folder_file",
                                )
                                .await,
                            );
                        }
                    }
                },
                "assign" => match client.get_assignment(module.cmid).await {
                    Err(err) => {
                        actions.push(SyncAction {
                            status: SyncStatus::Failed,
                            kind: "assignment".to_string(),
                            path: sec_dir
                                .join(sanitize_name(&module.name, 100, "item"))
                                .to_string_lossy()
                                .to_string(),
                            source_url: Some(module.url.clone()),
                            bytes: None,
                            detail: Some(err.to_string()),
                        });
                    }
                    Ok(assign) => {
                        let assign_title = if assign.title.trim().is_empty() {
                            module.name.as_str()
                        } else {
                            assign.title.as_str()
                        };
                        let assign_dir = sec_dir.join(sanitize_name(
                            assign_title,
                            60,
                            &format!("assign-{}", module.cmid),
                        ));
                        let mut lines = vec![
                            format!("# {}", assign.title),
                            String::new(),
                            format!("- URL: {}", assign.url),
                        ];
                        if let Some(due) = assign.due_date.as_deref().filter(|s| !s.is_empty()) {
                            lines.push(format!("- Due: {due}"));
                        }
                        if let Some(status) = assign
                            .submission_status
                            .as_deref()
                            .filter(|s| !s.is_empty())
                        {
                            lines.push(format!("- Submission status: {status}"));
                        }
                        if let Some(status) = assign
                            .grading_status
                            .as_deref()
                            .filter(|s| !s.is_empty())
                        {
                            lines.push(format!("- Grading status: {status}"));
                        }
                        if !assign.description.is_empty() {
                            lines.push(String::new());
                            lines.push("## Description".to_string());
                            lines.push(String::new());
                            lines.push(assign.description.clone());
                        }
                        lines.push(String::new());
                        let content = lines.join("\n");
                        actions.push(write_text_if_changed(
                            &assign_dir.join("assignment.md"),
                            &content,
                            opts.dry_run,
                        ));
                        for att in &assign.attachments {
                            actions.push(
                                sync_file(
                                    client,
                                    att,
                                    &assign_dir,
                                    &mut manifest_files,
                                    opts,
                                    "assignment_file",
                                )
                                .await,
                            );
                        }
                    }
                },
                "page" => match client.get_page(module.cmid).await {
                    Err(err) => {
                        actions.push(SyncAction {
                            status: SyncStatus::Failed,
                            kind: "page".to_string(),
                            path: sec_dir
                                .join(format!(
                                    "{}.md",
                                    sanitize_name(&module.name, 100, "item")
                                ))
                                .to_string_lossy()
                                .to_string(),
                            source_url: Some(module.url.clone()),
                            bytes: None,
                            detail: Some(err.to_string()),
                        });
                    }
                    Ok(page) => {
                        let md = format!(
                            "# {}\n\nSource: {}\n\n{}\n",
                            page.title, page.url, page.content_markdown
                        );
                        let page_title = if page.title.trim().is_empty() {
                            module.name.as_str()
                        } else {
                            page.title.as_str()
                        };
                        actions.push(write_text_if_changed(
                            &sec_dir.join(format!(
                                "{}.md",
                                sanitize_name(page_title, 60, "item")
                            )),
                            &md,
                            opts.dry_run,
                        ));
                        for att in &page.attachments {
                            actions.push(
                                sync_file(
                                    client,
                                    att,
                                    &sec_dir,
                                    &mut manifest_files,
                                    opts,
                                    "page_file",
                                )
                                .await,
                            );
                        }
                    }
                },
                "url" => match client.resolve_url_module(module.cmid).await {
                    Err(err) => {
                        actions.push(SyncAction {
                            status: SyncStatus::Failed,
                            kind: "url".to_string(),
                            path: sec_dir
                                .join(format!(
                                    "{}.url.md",
                                    sanitize_name(&module.name, 100, "item")
                                ))
                                .to_string_lossy()
                                .to_string(),
                            source_url: Some(module.url.clone()),
                            bytes: None,
                            detail: Some(err.to_string()),
                        });
                    }
                    Ok(None) => {}
                    Ok(Some(target_url)) => {
                        let mut md = format!(
                            "# {}\n\n- Link: {}\n- Moodle: {}\n",
                            module.name, target_url, module.url
                        );
                        if let Some(desc) =
                            module.description.as_deref().filter(|s| !s.is_empty())
                        {
                            md.push_str(&format!("\n{desc}\n"));
                        }
                        actions.push(write_text_if_changed(
                            &sec_dir.join(format!(
                                "{}.url.md",
                                sanitize_name(&module.name, 60, "item")
                            )),
                            &md,
                            opts.dry_run,
                        ));
                    }
                },
                "forum" if opts.include_forums => {
                    match client
                        .list_discussions(
                            module.cmid,
                            Some(course.id),
                            Some(course.fullname.clone()),
                            30,
                        )
                        .await
                    {
                        Err(err) => {
                            actions.push(SyncAction {
                                status: SyncStatus::Failed,
                                kind: "forum".to_string(),
                                path: course_dir
                                    .join("forums")
                                    .join(sanitize_name(&module.name, 100, "item"))
                                    .to_string_lossy()
                                    .to_string(),
                                source_url: Some(module.url.clone()),
                                bytes: None,
                                detail: Some(err.to_string()),
                            });
                        }
                        Ok(discussions) => {
                            let forum_dir = course_dir.join("forums").join(sanitize_name(
                                &module.name,
                                60,
                                &format!("forum-{}", module.cmid),
                            ));
                            for discussion in discussions {
                                let Ok(detail) = client.get_discussion(discussion.id).await
                                else {
                                    continue;
                                };
                                let mut blocks = vec![
                                    format!("# {}", detail.subject),
                                    String::new(),
                                    format!("URL: {}", detail.url),
                                    String::new(),
                                ];
                                for post in &detail.posts {
                                    let post_subject = if post.subject.trim().is_empty() {
                                        detail.subject.as_str()
                                    } else {
                                        post.subject.as_str()
                                    };
                                    blocks.push(format!("## {post_subject}"));
                                    let meta_parts: Vec<&str> = [
                                        post.author.as_deref(),
                                        post.created.as_deref(),
                                    ]
                                    .into_iter()
                                    .flatten()
                                    .filter(|s| !s.is_empty())
                                    .collect();
                                    let meta = meta_parts.join(" — ");
                                    if !meta.is_empty() {
                                        blocks.push(format!("*{meta}*"));
                                    }
                                    blocks.push(String::new());
                                    blocks.push(post.body_markdown.clone());
                                    blocks.push(String::new());
                                }
                                let fname = format!(
                                    "{}-{}.md",
                                    discussion.id,
                                    sanitize_name(
                                        &discussion.subject,
                                        55,
                                        "post"
                                    )
                                );
                                actions.push(write_text_if_changed(
                                    &forum_dir.join(fname),
                                    &blocks.join("\n"),
                                    opts.dry_run,
                                ));
                            }
                        }
                    }
                }
                _ => {
                    for att in &module.files {
                        actions.push(
                            sync_file(
                                client,
                                att,
                                &sec_dir,
                                &mut manifest_files,
                                opts,
                                "inline_file",
                            )
                            .await,
                        );
                    }
                }
            }
        }
    }

    if !opts.dry_run {
        if let Some(obj) = manifest.as_object_mut() {
            obj.insert("course_id".to_string(), json!(course.id));
            obj.insert("course_name".to_string(), json!(course.fullname));
            obj.insert("last_sync".to_string(), json!(Utc::now().to_rfc3339()));
            obj.insert("files".to_string(), Value::Object(manifest_files));
        }
        save_manifest(&course_dir, &manifest)?;
    }

    let downloaded = actions
        .iter()
        .filter(|a| matches!(a.status, SyncStatus::Downloaded))
        .count();
    let written = actions
        .iter()
        .filter(|a| matches!(a.status, SyncStatus::Written))
        .count();
    let skipped = actions
        .iter()
        .filter(|a| matches!(a.status, SyncStatus::Skipped))
        .count();
    let failed = actions
        .iter()
        .filter(|a| matches!(a.status, SyncStatus::Failed))
        .count();

    Ok(SyncReport {
        course_id: course.id,
        course_name: course.fullname,
        output_dir: course_dir.to_string_lossy().to_string(),
        dry_run: opts.dry_run,
        downloaded,
        written,
        skipped,
        failed,
        actions,
    })
}
