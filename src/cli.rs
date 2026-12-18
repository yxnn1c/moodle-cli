//! Command-line interface for moodle-cli (human-readable tables, JSON output, TUI, and MCP).

use crate::agent_cmd::{run_agent_command, AgentCommand};
use crate::client::MoodleClient;
use crate::config;
use crate::models::{
    AssignmentDetail, Course, CourseDetail, DeadlineEvent, FolderDetail, ForumDiscussionDetail,
    ForumDiscussionSummary, ForumSummary, MoodleError, PageDetail, Result, SyncStatus,
};
use crate::sync::{sync_course, SyncOptions};
use chrono::{DateTime, Datelike, Local, NaiveDateTime, TimeZone, Utc};
use chrono_tz::{OffsetName, Tz};
use clap::{Parser, Subcommand, ValueEnum};
use comfy_table::{
    modifiers::UTF8_ROUND_CORNERS, presets::UTF8_FULL, Attribute, Cell, CellAlignment, Color,
    ContentArrangement, Table,
};
use crossterm::style::Stylize;
use serde::Serialize;
use serde_json::json;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};

/// Top-level CLI definition for `moodle`.
#[derive(Debug, Parser)]
#[command(
    name = "moodle",
    version,
    about = "Read-only CLI, TUI, and MCP server for Moodle courses, deadlines, forums, and course sync"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// Available CLI subcommands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Launch the interactive terminal UI
    Tui,
    /// Authenticate with Moodle and manage stored sessions
    Auth {
        #[command(subcommand)]
        command: AuthCommand,
    },
    /// List enrolled courses
    Courses {
        /// Course classification filter
        #[arg(long, short, value_enum, default_value = "inprogress")]
        filter: CourseFilter,
        /// Output JSON
        #[arg(long)]
        json: bool,
    },
    /// Show all sections, activities, files, and tabs of a course
    Course {
        /// Moodle course ID
        course_id: u64,
        /// Output JSON
        #[arg(long)]
        json: bool,
    },
    /// List upcoming deadlines, assignments, and calendar events
    Deadlines {
        /// Lookahead window in days
        #[arg(long, short = 'd', default_value_t = 30)]
        days: i64,
        /// Filter by course ID
        #[arg(long, short = 'c')]
        course: Option<u64>,
        /// Maximum number of events
        #[arg(long, short = 'n', default_value_t = 50)]
        limit: usize,
        /// Exclude overdue items
        #[arg(long)]
        no_overdue: bool,
        /// Override timezone (IANA name, e.g. Europe/Berlin). Defaults to system timezone.
        #[arg(long)]
        tz: Option<String>,
        /// Output JSON
        #[arg(long)]
        json: bool,
    },
    /// Inspect an assignment's description, due date, status, and attachments
    Assignment {
        /// Assignment course-module ID (cmid)
        cmid: u64,
        /// Output JSON
        #[arg(long)]
        json: bool,
    },
    /// Read a Moodle Page module as Markdown
    Page {
        /// Page course-module ID (cmid)
        cmid: u64,
        /// Output JSON
        #[arg(long)]
        json: bool,
    },
    /// List files inside a Moodle Folder module
    Folder {
        /// Folder course-module ID (cmid)
        cmid: u64,
        /// Output JSON
        #[arg(long)]
        json: bool,
    },
    /// List all forums in a course
    Forums {
        /// Moodle course ID
        course_id: u64,
        /// Output JSON
        #[arg(long)]
        json: bool,
    },
    /// List discussions inside a forum
    Forum {
        /// Forum course-module ID (cmid)
        forum_cmid: u64,
        /// Maximum number of discussions
        #[arg(long, short = 'n', default_value_t = 20)]
        limit: usize,
        /// Output JSON
        #[arg(long)]
        json: bool,
    },
    /// Read all posts in a forum discussion
    Discussion {
        /// Forum discussion ID (d=...)
        discussion_id: u64,
        /// Output JSON
        #[arg(long)]
        json: bool,
    },
    /// List recent announcements across enrolled courses
    Announcements {
        /// Filter by course ID
        #[arg(long, short = 'c')]
        course: Option<u64>,
        /// Maximum number of announcements
        #[arg(long, short = 'n', default_value_t = 15)]
        limit: usize,
        /// Output JSON
        #[arg(long)]
        json: bool,
    },
    /// Download a single Moodle file by URL or resource cmid
    Download {
        /// Direct Moodle URL or resource cmid
        target: String,
        /// Output file or directory (defaults to your OS Downloads folder or MOODLE_DOWNLOAD_DIR)
        #[arg(long, short = 'o')]
        out: Option<PathBuf>,
        /// Output JSON
        #[arg(long)]
        json: bool,
    },
    /// Incrementally sync course materials to local disk
    Sync {
        /// Course ID to sync (omit with --all)
        course_id: Option<u64>,
        /// Sync all in-progress courses
        #[arg(long)]
        all: bool,
        /// Destination directory for synced courses
        #[arg(long, short = 'o', default_value = "./courses")]
        out: PathBuf,
        /// Preview changes without downloading
        #[arg(long)]
        dry_run: bool,
        /// Re-download all files even if unchanged
        #[arg(long)]
        force: bool,
        /// Skip ETag/Last-Modified HEAD checks before skipping
        #[arg(long)]
        no_remote_check: bool,
        /// Also export forum discussions as Markdown
        #[arg(long)]
        include_forums: bool,
        /// Output JSON
        #[arg(long)]
        json: bool,
    },
    /// Print agent guidance, schema, skill files, and MCP configuration
    Agent {
        #[command(subcommand)]
        command: AgentCommand,
    },
    /// Run the read-only MCP server over stdio
    Mcp,
}

/// Authentication subcommands.
#[derive(Debug, Subcommand)]
pub enum AuthCommand {
    /// Log in with username and password and persist the session cookie
    Login {
        /// Moodle base URL
        #[arg(long)]
        url: Option<String>,
        /// Moodle username
        #[arg(long, short = 'u')]
        username: Option<String>,
        /// Store password locally for automatic session refresh
        #[arg(long)]
        save_password: bool,
        /// Output JSON
        #[arg(long)]
        json: bool,
    },
    /// Show current Moodle authentication status
    Status {
        /// Skip live verification against Moodle
        #[arg(long)]
        no_verify: bool,
        /// Output JSON
        #[arg(long)]
        json: bool,
    },
    /// Clear stored Moodle session cookies and saved credentials
    Logout,
}

/// Supported course list classifications.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CourseFilter {
    #[value(name = "inprogress")]
    InProgress,
    All,
    Past,
    Future,
    Favourites,
    Hidden,
}

impl CourseFilter {
    fn as_str(self) -> &'static str {
        match self {
            CourseFilter::InProgress => "inprogress",
            CourseFilter::All => "all",
            CourseFilter::Past => "past",
            CourseFilter::Future => "future",
            CourseFilter::Favourites => "favourites",
            CourseFilter::Hidden => "hidden",
        }
    }
}

/// Resolved timezone used for deadline formatting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResolvedTz {
    Local,
    Named(Tz),
}

/// Entry point invoked from `main`.
pub async fn run() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        None => {
            if io::stdin().is_terminal() && io::stdout().is_terminal() {
                crate::tui::run_tui().await
            } else {
                let mut cmd = <Cli as clap::CommandFactory>::command();
                let help = cmd.render_help();
                print!("{help}");
                Ok(())
            }
        }
        Some(command) => execute_command(command).await,
    }
}

async fn execute_command(command: Command) -> Result<()> {
    match command {
        Command::Tui => crate::tui::run_tui().await,
        Command::Auth { command } => run_auth_command(command).await,
        Command::Courses { filter, json: json_out } => {
            let mut client = new_client()?;
            let courses = client.list_courses(filter.as_str(), "fullname").await?;
            if json_out {
                emit_json(&courses)
            } else {
                print_courses(filter.as_str(), &courses);
                Ok(())
            }
        }
        Command::Course {
            course_id,
            json: json_out,
        } => {
            let mut client = new_client()?;
            let course = client.get_course(course_id).await?;
            if json_out {
                emit_json(&course)
            } else {
                print_course(&course);
                Ok(())
            }
        }
        Command::Deadlines {
            days,
            course,
            limit,
            no_overdue,
            tz,
            json: json_out,
        } => {
            let mut client = new_client()?;
            let events = client
                .get_deadlines(days, course, limit, !no_overdue)
                .await?;
            if json_out {
                emit_json(&events)
            } else {
                print_deadlines(days, tz.as_deref(), &events)
            }
        }
        Command::Assignment { cmid, json: json_out } => {
            let mut client = new_client()?;
            let detail = client.get_assignment(cmid).await?;
            if json_out {
                emit_json(&detail)
            } else {
                print_assignment(&detail);
                Ok(())
            }
        }
        Command::Page { cmid, json: json_out } => {
            let mut client = new_client()?;
            let page = client.get_page(cmid).await?;
            if json_out {
                emit_json(&page)
            } else {
                print_page(&page);
                Ok(())
            }
        }
        Command::Folder { cmid, json: json_out } => {
            let mut client = new_client()?;
            let folder = client.get_folder(cmid).await?;
            if json_out {
                emit_json(&folder)
            } else {
                print_folder(&folder);
                Ok(())
            }
        }
        Command::Forums {
            course_id,
            json: json_out,
        } => {
            let mut client = new_client()?;
            let forums = client.list_forums(course_id).await?;
            if json_out {
                emit_json(&forums)
            } else {
                print_forums(course_id, &forums);
                Ok(())
            }
        }
        Command::Forum {
            forum_cmid,
            limit,
            json: json_out,
        } => {
            let mut client = new_client()?;
            let discussions = client
                .list_discussions(forum_cmid, None, None, limit)
                .await?;
            if json_out {
                emit_json(&discussions)
            } else {
                print_forum_discussions(forum_cmid, &discussions);
                Ok(())
            }
        }
        Command::Discussion {
            discussion_id,
            json: json_out,
        } => {
            let mut client = new_client()?;
            let detail = client.get_discussion(discussion_id).await?;
            if json_out {
                emit_json(&detail)
            } else {
                print_discussion(&detail);
                Ok(())
            }
        }
        Command::Announcements {
            course,
            limit,
            json: json_out,
        } => {
            let mut client = new_client()?;
            let items = client.get_announcements(course, limit).await?;
            if json_out {
                emit_json(&items)
            } else {
                print_announcements(&items);
                Ok(())
            }
        }
        Command::Download {
            target,
            out,
            json: json_out,
        } => run_download(&target, out.as_deref(), json_out).await,
        Command::Sync {
            course_id,
            all,
            out,
            dry_run,
            force,
            no_remote_check,
            include_forums,
            json: json_out,
        } => {
            run_sync(
                course_id,
                all,
                &out,
                dry_run,
                force,
                !no_remote_check,
                include_forums,
                json_out,
            )
            .await
        }
        Command::Agent { command } => run_agent_command(command),
        Command::Mcp => crate::mcp::run_mcp_server().await,
    }
}

fn new_client() -> Result<MoodleClient> {
    MoodleClient::new(None, true, true)
}

fn emit_json<T: Serialize>(value: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

fn prompt_line(prompt: &str) -> Result<String> {
    eprint!("{prompt}");
    io::stderr().flush()?;
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    Ok(line.trim().to_string())
}

async fn run_auth_command(command: AuthCommand) -> Result<()> {
    match command {
        AuthCommand::Login {
            url,
            username,
            save_password,
            json: json_out,
        } => auth_login(url, username, save_password, json_out).await,
        AuthCommand::Status {
            no_verify,
            json: json_out,
        } => auth_status(no_verify, json_out).await,
        AuthCommand::Logout => {
            config::clear_session()?;
            println!("Cleared stored Moodle session and credentials.");
            Ok(())
        }
    }
}

async fn auth_login(
    url: Option<String>,
    username: Option<String>,
    save_password: bool,
    json_out: bool,
) -> Result<()> {
    let cfg = config::load_config();
    let mut target_url = url.clone().or_else(|| {
        if cfg.base_url.trim().is_empty() {
            None
        } else {
            Some(cfg.base_url.clone())
        }
    });

    if url.is_none() && !json_out {
        if let Some(existing) = target_url.clone() {
            let answer = prompt_line(&format!("Moodle URL [{existing}]: "))?;
            if !answer.is_empty() {
                target_url = Some(answer);
            }
        } else {
            let answer = prompt_line("Moodle URL: ")?;
            if !answer.is_empty() {
                target_url = Some(answer);
            }
        }
    }
    let Some(target_url) = target_url.filter(|u| !u.trim().is_empty()) else {
        return Err(MoodleError::Other(
            "Moodle URL is required. Pass --url or set MOODLE_URL.".to_string(),
        ));
    };

    let mut user = username.or_else(|| cfg.username.clone());
    if user
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .is_empty()
    {
        let answer = prompt_line("Username: ")?;
        if !answer.is_empty() {
            user = Some(answer);
        }
    }
    let Some(user) = user.filter(|u| !u.trim().is_empty()) else {
        return Err(MoodleError::Other("Username is required.".to_string()));
    };

    let password = rpassword::prompt_password("Password: ")
        .map_err(|err| MoodleError::Other(format!("Failed to read password: {err}")))?;
    if password.is_empty() {
        return Err(MoodleError::Other("Password is required.".to_string()));
    }

    let mut client = MoodleClient::new(Some(target_url), false, true)?;
    let info = client.login(&user, &password, save_password).await?;

    if json_out {
        emit_json(&info)?;
        return Ok(());
    }

    let name_part = info
        .fullname
        .as_deref()
        .filter(|n| !n.trim().is_empty())
        .map(|n| format!(" ({n})"))
        .unwrap_or_default();
    let site_part = info
        .site_name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(|s| format!(" - {s}"))
        .unwrap_or_default();
    println!(
        "Logged in as {}{}{}",
        info.username.as_deref().unwrap_or(&user),
        name_part,
        site_part
    );
    println!(
        "Session stored in {}",
        config::get_config_dir().join("session.json").display()
    );
    if save_password {
        println!("Auto-relogin enabled (credentials stored with mode 0600).");
    }
    Ok(())
}

async fn auth_status(no_verify: bool, json_out: bool) -> Result<()> {
    let mut client = new_client()?;
    let info = match client.whoami(!no_verify).await {
        Ok(info) => info,
        Err(MoodleError::Auth(message)) => {
            if json_out {
                let _ = emit_json(&json!({"logged_in": false, "error": message}));
            }
            return Err(MoodleError::Auth(message));
        }
        Err(err) => return Err(err),
    };

    if json_out {
        emit_json(&info)?;
        return Ok(());
    }

    let status = if info.logged_in {
        style_green("Active")
    } else {
        style_yellow("Not logged in")
    };
    let mut lines = vec![
        format!("{} {}", style_bold("Status:  "), status),
        format!(
            "{} {} {}",
            style_bold("Site:    "),
            info.site_name.as_deref().unwrap_or("-"),
            style_dim(&format!("({})", info.base_url))
        ),
        format!(
            "{} {} {}",
            style_bold("User:    "),
            info.fullname.as_deref().unwrap_or("-"),
            style_dim(&format!("({})", info.username.as_deref().unwrap_or("-")))
        ),
    ];
    if let Some(user_id) = info.user_id {
        lines.push(format!("{} {}", style_bold("User ID: "), style_cyan(&user_id.to_string())));
    }
    print_panel("Moodle Auth", &lines);
    Ok(())
}

async fn run_download(target: &str, out: Option<&Path>, json_out: bool) -> Result<()> {
    let mut client = new_client()?;
    let download_url = if let Ok(cmid) = target.parse::<u64>() {
        match client.resolve_resource(cmid).await? {
            Some(att) => att.url,
            None => {
                return Err(MoodleError::Other(format!(
                    "Could not resolve a downloadable file for resource cmid={cmid}."
                )));
            }
        }
    } else {
        target.to_string()
    };

    let dest = match out {
        Some(path) => {
            let raw_out = path.to_string_lossy().to_string();
            let resolved = resolve_output_path(&raw_out);
            if raw_out.ends_with('/') || raw_out.ends_with('\\') {
                std::fs::create_dir_all(&resolved)?;
            }
            resolved
        }
        None => {
            let dir = config::default_download_dir();
            std::fs::create_dir_all(&dir)?;
            dir
        }
    };
    let (saved, nbytes, meta) = client.download_file(&download_url, &dest).await?;

    if json_out {
        emit_json(&json!({
            "path": saved.to_string_lossy(),
            "bytes": nbytes,
            "url": download_url,
            "meta": meta,
        }))?;
        return Ok(());
    }
    println!(
        "{} {} {}",
        style_green("Saved"),
        saved.display(),
        style_dim(&format!("({nbytes} bytes)"))
    );
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn run_sync(
    course_id: Option<u64>,
    sync_all: bool,
    out: &Path,
    dry_run: bool,
    force: bool,
    check_remote: bool,
    include_forums: bool,
    json_out: bool,
) -> Result<()> {
    if course_id.is_none() && !sync_all {
        return Err(MoodleError::Other(
            "Provide a <course_id> or pass --all to sync all in-progress courses.".to_string(),
        ));
    }

    let dest_root = resolve_output_path(&out.to_string_lossy());
    let mut client = new_client()?;
    let ids: Vec<u64> = if let Some(cid) = course_id {
        vec![cid]
    } else {
        client
            .list_courses("inprogress", "fullname")
            .await?
            .into_iter()
            .map(|c| c.id)
            .collect()
    };

    let mut reports = Vec::new();
    for cid in ids {
        let report = sync_course(
            &mut client,
            cid,
            &dest_root,
            SyncOptions {
                dry_run,
                force,
                check_remote,
                include_forums,
            },
        )
        .await?;
        reports.push(report);
    }

    if json_out {
        if sync_all {
            emit_json(&reports)?;
        } else if let Some(report) = reports.first() {
            emit_json(report)?;
        } else {
            emit_json(&Vec::<serde_json::Value>::new())?;
        }
        return Ok(());
    }

    if reports.is_empty() {
        println!("No courses to sync.");
        return Ok(());
    }

    for report in &reports {
        let mode = if report.dry_run {
            format!(" {}", style_yellow("(dry-run)"))
        } else {
            String::new()
        };
        println!(
            "{}{} {} {}  {} {} {} {}",
            style_bold(&report.course_name),
            mode,
            style_dim("->"),
            style_dim(&report.output_dir),
            style_green(&format!("downloaded={}", report.downloaded)),
            style_cyan(&format!("written={}", report.written)),
            style_dim(&format!("skipped={}", report.skipped)),
            if report.failed > 0 {
                style_red(&format!("failed={}", report.failed))
            } else {
                style_dim("failed=0")
            },
        );
        for action in &report.actions {
            if matches!(action.status, SyncStatus::Skipped) {
                continue;
            }
            let status_raw = match action.status {
                SyncStatus::Downloaded => format!("{:<10}", "downloaded"),
                SyncStatus::Skipped => format!("{:<10}", "skipped"),
                SyncStatus::Written => format!("{:<10}", "written"),
                SyncStatus::Failed => format!("{:<10}", "failed"),
                SyncStatus::DryRun => format!("{:<10}", "dry_run"),
            };
            let status = match action.status {
                SyncStatus::Downloaded => style_green(&status_raw),
                SyncStatus::Written => style_cyan(&status_raw),
                SyncStatus::DryRun => style_yellow(&status_raw),
                SyncStatus::Failed => style_red(&status_raw),
                SyncStatus::Skipped => style_dim(&status_raw),
            };
            let detail = action
                .detail
                .as_deref()
                .map(|d| style_dim(&format!(" ({d})")))
                .unwrap_or_default();
            let bytes = action
                .bytes
                .map(|b| style_dim(&format!(" [{b} bytes]")))
                .unwrap_or_default();
            println!(
                "  {} {} {}{}{}",
                status,
                style_magenta(&format!("{:<12}", action.kind)),
                action.path,
                detail,
                bytes
            );
        }
    }
    Ok(())
}

/// Resolve an output path, expanding a leading `~` and making relative paths absolute.
pub(crate) fn resolve_output_path(raw: &str) -> PathBuf {
    let expanded: PathBuf = if raw == "~" {
        dirs::home_dir().unwrap_or_else(|| PathBuf::from("~"))
    } else if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        dirs::home_dir()
            .map(|home| home.join(rest))
            .unwrap_or_else(|| PathBuf::from(raw))
    } else {
        PathBuf::from(raw)
    };
    if expanded.is_absolute() {
        expanded
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(&expanded))
            .unwrap_or(expanded)
    }
}

/// Resolve an explicit IANA timezone or select the local system timezone.
pub(crate) fn resolve_timezone(tz_name: Option<&str>) -> Result<ResolvedTz> {
    match tz_name {
        Some(name) if !name.trim().is_empty() => {
            let trimmed = name.trim();
            trimmed.parse::<Tz>().map(ResolvedTz::Named).map_err(|_| {
                MoodleError::Other(format!(
                    "Unknown timezone '{trimmed}'. Use an IANA name like 'Europe/Berlin' or 'UTC'."
                ))
            })
        }
        _ => Ok(ResolvedTz::Local),
    }
}

fn local_named_zone() -> Option<Tz> {
    if let Ok(tz_env) = std::env::var("TZ") {
        let trimmed = tz_env.trim().trim_start_matches(':');
        if let Ok(zone) = trimmed.parse::<Tz>() {
            return Some(zone);
        }
    }
    if let Ok(contents) = std::fs::read_to_string("/etc/timezone") {
        if let Ok(zone) = contents.trim().parse::<Tz>() {
            return Some(zone);
        }
    }
    if let Ok(target) = std::fs::read_link("/etc/localtime") {
        let target = target.to_string_lossy();
        if let Some(index) = target.find("zoneinfo/") {
            let name = &target[index + "zoneinfo/".len()..];
            if let Ok(zone) = name.trim().parse::<Tz>() {
                return Some(zone);
            }
        }
    }
    None
}

fn tz_abbreviation(tz: ResolvedTz, now_utc: DateTime<Utc>) -> String {
    match tz {
        ResolvedTz::Named(zone) => {
            let dt = now_utc.with_timezone(&zone);
            dt.offset()
                .abbreviation()
                .map(str::to_string)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| zone.name().to_string())
        }
        ResolvedTz::Local => {
            if let Some(zone) = local_named_zone() {
                let dt = now_utc.with_timezone(&zone);
                if let Some(abbr) = dt.offset().abbreviation().filter(|s| !s.is_empty()) {
                    return abbr.to_string();
                }
            }
            let dt = now_utc.with_timezone(&Local);
            let label = dt.format("%Z").to_string();
            if label.trim().is_empty() {
                "local".to_string()
            } else {
                label
            }
        }
    }
}

fn parse_due_utc(due_timestamp: Option<i64>, due_at: Option<&str>) -> Option<DateTime<Utc>> {
    if let Some(ts) = due_timestamp {
        if let Some(dt) = Utc.timestamp_opt(ts, 0).single() {
            return Some(dt);
        }
    }
    let raw = due_at?.trim();
    if raw.is_empty() {
        return None;
    }
    if let Ok(parsed) = DateTime::parse_from_rfc3339(raw) {
        return Some(parsed.with_timezone(&Utc));
    }
    for format in [
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M",
    ] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(raw, format) {
            return Some(Utc.from_utc_datetime(&naive));
        }
    }
    None
}

fn format_relative(delta_secs: i64) -> (String, bool) {
    let is_past = delta_secs < 0;
    let secs = delta_secs.unsigned_abs();
    let label = if secs < 60 {
        if is_past {
            "just now".to_string()
        } else {
            "<1m".to_string()
        }
    } else if secs < 3600 {
        let mins = secs / 60;
        if is_past {
            format!("{mins}m ago")
        } else {
            format!("in {mins}m")
        }
    } else if secs < 86_400 {
        let hours = secs / 3600;
        let mins = (secs % 3600) / 60;
        let span = if hours < 6 && mins > 0 {
            format!("{hours}h {mins}m")
        } else {
            format!("{hours}h")
        };
        if is_past {
            format!("{span} ago")
        } else {
            format!("in {span}")
        }
    } else {
        let days = secs / 86_400;
        let hours = (secs % 86_400) / 3600;
        let span = if days < 7 && hours > 0 {
            format!("{days}d {hours}h")
        } else {
            format!("{days}d")
        };
        if is_past {
            format!("{span} ago")
        } else {
            format!("in {span}")
        }
    };
    (label, is_past)
}

/// Format a deadline into its target timezone and relative countdown.
///
/// Returns `(formatted_date, relative_text, is_overdue, is_soon)`.
pub(crate) fn format_due_datetime(
    due_timestamp: Option<i64>,
    due_at: Option<&str>,
    tz: ResolvedTz,
    now_utc: DateTime<Utc>,
) -> (String, String, bool, bool) {
    let Some(due_utc) = parse_due_utc(due_timestamp, due_at) else {
        if let Some(raw) = due_at.filter(|s| !s.trim().is_empty()) {
            return (raw.to_string(), "-".to_string(), false, false);
        }
        return (
            "-".to_string(),
            "-".to_string(),
            false,
            false,
        );
    };

    let (formatted_base, abbr) = match tz {
        ResolvedTz::Named(zone) => {
            let due_local = due_utc.with_timezone(&zone);
            let now_local = now_utc.with_timezone(&zone);
            let base = if due_local.year() == now_local.year() {
                due_local.format("%a, %d %b, %H:%M").to_string()
            } else {
                due_local.format("%a, %d %b %Y, %H:%M").to_string()
            };
            let abbr = due_local
                .offset()
                .abbreviation()
                .unwrap_or("")
                .to_string();
            (base, abbr)
        }
        ResolvedTz::Local => {
            let due_local = due_utc.with_timezone(&Local);
            let now_local = now_utc.with_timezone(&Local);
            let base = if due_local.year() == now_local.year() {
                due_local.format("%a, %d %b, %H:%M").to_string()
            } else {
                due_local.format("%a, %d %b %Y, %H:%M").to_string()
            };
            let abbr = local_named_zone()
                .map(|zone| {
                    let due_named = due_utc.with_timezone(&zone);
                    due_named
                        .offset()
                        .abbreviation()
                        .unwrap_or("")
                        .to_string()
                })
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| due_local.format("%Z").to_string());
            (base, abbr)
        }
    };

    let formatted = if abbr.trim().is_empty() {
        formatted_base
    } else {
        format!("{formatted_base} {abbr}")
    };
    let delta_secs = due_utc.timestamp() - now_utc.timestamp();
    let (relative, is_past) = format_relative(delta_secs);
    let is_soon = !is_past && delta_secs <= 48 * 3600;
    (formatted, relative, is_past, is_soon)
}

fn colors_enabled() -> bool {
    io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none()
}

fn style_bold(s: &str) -> String {
    if colors_enabled() { s.bold().to_string() } else { s.to_string() }
}

fn style_dim(s: &str) -> String {
    if colors_enabled() { s.dark_grey().to_string() } else { s.to_string() }
}

fn style_cyan(s: &str) -> String {
    if colors_enabled() { s.cyan().to_string() } else { s.to_string() }
}

fn style_green(s: &str) -> String {
    if colors_enabled() { s.green().to_string() } else { s.to_string() }
}

fn style_yellow(s: &str) -> String {
    if colors_enabled() { s.yellow().to_string() } else { s.to_string() }
}

fn style_red(s: &str) -> String {
    if colors_enabled() { s.red().bold().to_string() } else { s.to_string() }
}

fn style_magenta(s: &str) -> String {
    if colors_enabled() { s.magenta().to_string() } else { s.to_string() }
}

fn new_rich_table(headers: &[&str]) -> Table {
    let mut table = Table::new();
    table
        .load_preset(UTF8_FULL)
        .apply_modifier(UTF8_ROUND_CORNERS)
        .set_content_arrangement(ContentArrangement::Dynamic);
    let color = colors_enabled();
    let header_cells: Vec<Cell> = headers
        .iter()
        .map(|h| {
            let mut c = Cell::new(*h);
            if color {
                c = c.add_attribute(Attribute::Bold).fg(Color::White);
            }
            c
        })
        .collect();
    table.set_header(header_cells);
    table
}

fn cell(text: impl Into<String>, fg: Option<Color>, bold: bool, align: Option<CellAlignment>) -> Cell {
    let mut c = Cell::new(text.into());
    if let Some(a) = align {
        c = c.set_alignment(a);
    }
    if colors_enabled() {
        if let Some(color) = fg {
            c = c.fg(color);
        }
        if bold {
            c = c.add_attribute(Attribute::Bold);
        }
    }
    c
}

fn print_panel(title: &str, lines: &[String]) {
    let mut table = Table::new();
    table
        .load_preset(UTF8_FULL)
        .apply_modifier(UTF8_ROUND_CORNERS)
        .set_content_arrangement(ContentArrangement::Dynamic);
    let mut hdr = Cell::new(title);
    if colors_enabled() {
        hdr = hdr.fg(Color::Cyan).add_attribute(Attribute::Bold);
    }
    table.set_header(vec![hdr]);
    table.add_row(vec![Cell::new(lines.join("\n"))]);
    println!("{table}");
}

fn print_table_title(title: &str) {
    println!("{}", style_bold(&style_cyan(title)));
}

fn print_deadlines(days: i64, tz_name: Option<&str>, events: &[DeadlineEvent]) -> Result<()> {
    let target_tz = resolve_timezone(tz_name)?;
    if events.is_empty() {
        println!(
            "{}",
            style_green(&format!("No upcoming deadlines in the next {days} days."))
        );
        return Ok(());
    }

    let now_utc = Utc::now();
    let tz_label = tz_abbreviation(target_tz, now_utc);
    let mut table = new_rich_table(&["Due", "In", "Course", "Activity", "Type", "CMID"]);

    for event in events {
        let (due_str, rel_str, is_past, is_soon) = format_due_datetime(
            event.due_timestamp,
            event.due_at.as_deref(),
            target_tz,
            now_utc,
        );
        let is_overdue = event.overdue || is_past;
        let (due_cell, rel_cell) = if is_overdue {
            (
                cell(due_str, Some(Color::Red), true, None),
                cell(format!("OVERDUE ({rel_str})"), Some(Color::Red), true, None),
            )
        } else if is_soon {
            (
                cell(due_str, Some(Color::Yellow), false, None),
                cell(rel_str, Some(Color::Yellow), true, None),
            )
        } else {
            (
                cell(due_str, Some(Color::Cyan), false, None),
                cell(rel_str, Some(Color::DarkGrey), false, None),
            )
        };
        let course = event
            .course_name
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(one_line)
            .or_else(|| event.course_id.map(|id| id.to_string()))
            .unwrap_or_else(|| "-".to_string());
        table.add_row(vec![
            due_cell,
            rel_cell,
            cell(course, None, false, None),
            cell(one_line(&event.name), None, true, None),
            cell(
                event.modname.clone().unwrap_or_else(|| "-".to_string()),
                Some(Color::Magenta),
                false,
                None,
            ),
            cell(
                event
                    .cmid
                    .map(|id| id.to_string())
                    .unwrap_or_else(|| "-".to_string()),
                Some(Color::DarkGrey),
                false,
                Some(CellAlignment::Right),
            ),
        ]);
    }

    print_table_title(&format!("Upcoming Deadlines (next {days} days · {tz_label})"));
    println!("{table}");
    Ok(())
}

fn print_courses(classification: &str, courses: &[Course]) {
    if courses.is_empty() {
        println!(
            "{}",
            style_yellow(&format!(
                "No courses found for filter '{classification}'. Try --filter all."
            ))
        );
        return;
    }
    let mut table = new_rich_table(&["ID", "Course", "Category", "Progress"]);
    for course in courses {
        let star = if course.is_favourite { "★ " } else { "" };
        let progress = course
            .progress
            .map(|p| format!("{p:.0}%"))
            .unwrap_or_else(|| "-".to_string());
        let hidden = if course.hidden { " (hidden)" } else { "" };
        let category = course
            .category
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(one_line)
            .unwrap_or_else(|| "-".to_string());
        table.add_row(vec![
            cell(
                course.id.to_string(),
                Some(Color::Cyan),
                false,
                Some(CellAlignment::Right),
            ),
            cell(
                format!("{star}{}{hidden}", one_line(&course.fullname)),
                if course.is_favourite {
                    Some(Color::Yellow)
                } else {
                    None
                },
                true,
                None,
            ),
            cell(category, Some(Color::DarkGrey), false, None),
            cell(
                progress,
                Some(Color::Green),
                false,
                Some(CellAlignment::Right),
            ),
        ]);
    }
    print_table_title(&format!("Moodle Courses ({classification})"));
    println!("{table}");
}

fn print_course(course: &CourseDetail) {
    let mut header_lines = vec![style_bold(&one_line(&course.fullname))];
    if let Some(shortname) = course
        .shortname
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        header_lines.push(style_dim(&one_line(shortname)));
    }
    header_lines.push(style_dim(&course.url));
    print_panel(&format!("Course #{}", course.id), &header_lines);

    if course.sections.is_empty() {
        println!("{}", style_yellow("No sections found."));
        return;
    }
    for section in &course.sections {
        println!();
        let sec_header = format!("{:02}. {}", section.section_num, one_line(&section.name));
        let sec_id_hint = section
            .id
            .map(|id| style_dim(&format!(" (section {id})")))
            .unwrap_or_default();
        println!("{}{}", style_bold(&style_cyan(&sec_header)), sec_id_hint);
        if let Some(summary) = section
            .summary
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            println!("  {}", style_dim(&one_line(summary)));
        }
        for file in &section.files {
            println!(
                "  {}  {}  {}",
                style_green("file"),
                one_line(&file.name),
                style_dim(&file.url)
            );
        }
        for module in &section.modules {
            let hidden = if module.visible {
                String::new()
            } else {
                format!(" {}", style_dim("(hidden)"))
            };
            let badge = style_magenta(&format!("{:<10}", module.modname));
            let cmid = style_dim(&format!("cmid={:<6}", module.cmid));
            println!("  {badge} {cmid} {}{hidden}", one_line(&module.name));
            for file in &module.files {
                println!(
                    "    {} {}  {}",
                    style_green("attachment:"),
                    one_line(&file.name),
                    style_dim(&file.url)
                );
            }
        }
        if section.files.is_empty() && section.modules.is_empty() {
            println!("  {}", style_dim("(empty)"));
        }
    }
}

fn print_assignment(detail: &AssignmentDetail) {
    let mut meta = vec![style_dim(&detail.url)];
    if let Some(course_id) = detail.course_id {
        meta.push(format!("{} {}", style_bold("Course ID:"), course_id));
    }
    if let Some(due) = detail
        .due_date
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        meta.push(format!("{} {}", style_bold("Due:"), style_cyan(due)));
    }
    if let Some(remaining) = detail
        .time_remaining
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        meta.push(format!("{} {}", style_bold("Remaining:"), remaining));
    }
    if let Some(status) = detail
        .submission_status
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        meta.push(format!("{} {}", style_bold("Submission:"), status));
    }
    if let Some(status) = detail
        .grading_status
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        meta.push(format!("{} {}", style_bold("Grading:"), status));
    }
    if let Some(modified) = detail
        .last_modified
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        meta.push(format!("{} {}", style_bold("Last modified:"), modified));
    }
    print_panel(&format!("{} (cmid={})", one_line(&detail.title), detail.cmid), &meta);

    if !detail.status_rows.is_empty() {
        let mut table = new_rich_table(&["Field", "Value"]);
        for (key, value) in &detail.status_rows {
            table.add_row(vec![
                cell(key, Some(Color::Cyan), true, None),
                cell(value, None, false, None),
            ]);
        }
        println!();
        println!("{table}");
    }
    if !detail.description.trim().is_empty() {
        println!();
        println!("{}", detail.description);
    }
    if !detail.attachments.is_empty() {
        println!();
        println!("{}", style_bold("Attachments:"));
        for att in &detail.attachments {
            println!("  - {}  {}", style_green(&att.name), style_dim(&att.url));
        }
    }
}

fn print_page(page: &PageDetail) {
    print_panel(
        &format!("{} (cmid={})", one_line(&page.title), page.cmid),
        &[style_dim(&page.url)],
    );
    if !page.content_markdown.trim().is_empty() {
        println!();
        println!("{}", page.content_markdown);
    }
    if !page.attachments.is_empty() {
        println!();
        println!("{}", style_bold("Attachments:"));
        for att in &page.attachments {
            println!("  - {}  {}", style_green(&att.name), style_dim(&att.url));
        }
    }
}

fn print_folder(folder: &FolderDetail) {
    let mut header = vec![style_dim(&folder.url)];
    if let Some(desc) = folder
        .description
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        header.push(one_line(desc));
    }
    if let Some(zip) = folder
        .download_zip_url
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        header.push(format!("{} {}", style_bold("Download ZIP:"), style_dim(zip)));
    }
    print_panel(&format!("{} (cmid={})", one_line(&folder.title), folder.cmid), &header);

    if folder.files.is_empty() {
        println!("{}", style_yellow("No files found."));
        return;
    }
    let mut table = new_rich_table(&["Subfolder", "File", "Size", "URL"]);
    for file in &folder.files {
        table.add_row(vec![
            cell(
                file.subfolder
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(one_line)
                    .unwrap_or_else(|| ".".to_string()),
                Some(Color::DarkGrey),
                false,
                None,
            ),
            cell(one_line(&file.name), None, true, None),
            cell(
                file.size
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "-".to_string()),
                Some(Color::Cyan),
                false,
                Some(CellAlignment::Right),
            ),
            cell(file.url.clone(), Some(Color::DarkGrey), false, None),
        ]);
    }
    println!("{table}");
}

fn print_forums(course_id: u64, forums: &[ForumSummary]) {
    if forums.is_empty() {
        println!("{}", style_yellow("No forums found in this course."));
        return;
    }
    let mut table = new_rich_table(&["CMID", "Name", "Announcements"]);
    for forum in forums {
        table.add_row(vec![
            cell(
                forum.cmid.to_string(),
                Some(Color::Cyan),
                false,
                Some(CellAlignment::Right),
            ),
            cell(one_line(&forum.name), None, true, None),
            if forum.is_announcements {
                cell("yes", Some(Color::Green), true, None)
            } else {
                cell("-", Some(Color::DarkGrey), false, None)
            },
        ]);
    }
    print_table_title(&format!("Forums (Course #{course_id})"));
    println!("{table}");
}

fn print_forum_discussions(forum_cmid: u64, discussions: &[ForumDiscussionSummary]) {
    if discussions.is_empty() {
        println!("{}", style_yellow("No discussions found."));
        return;
    }
    let mut table = new_rich_table(&["ID", "Subject", "Author", "Last Post", "Replies"]);
    for discussion in discussions {
        let pin = if discussion.pinned { "📌 " } else { "" };
        table.add_row(vec![
            cell(
                discussion.id.to_string(),
                Some(Color::Cyan),
                false,
                Some(CellAlignment::Right),
            ),
            cell(
                format!("{pin}{}", one_line(&discussion.subject)),
                None,
                true,
                None,
            ),
            cell(
                discussion
                    .author
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(one_line)
                    .unwrap_or_else(|| "-".to_string()),
                None,
                false,
                None,
            ),
            cell(
                discussion
                    .last_post
                    .as_deref()
                    .or(discussion.created.as_deref())
                    .filter(|s| !s.trim().is_empty())
                    .map(one_line)
                    .unwrap_or_else(|| "-".to_string()),
                Some(Color::DarkGrey),
                false,
                None,
            ),
            cell(
                discussion
                    .replies
                    .map(|r| r.to_string())
                    .unwrap_or_else(|| "-".to_string()),
                Some(Color::Cyan),
                false,
                Some(CellAlignment::Right),
            ),
        ]);
    }
    print_table_title(&format!("Forum Discussions (cmid={forum_cmid})"));
    println!("{table}");
}

fn print_discussion(detail: &ForumDiscussionDetail) {
    print_panel(
        &format!("Discussion #{}", detail.id),
        &[style_bold(&one_line(&detail.subject)), style_dim(&detail.url)],
    );
    for post in &detail.posts {
        println!();
        let subject = if post.subject.trim().is_empty() {
            detail.subject.as_str()
        } else {
            post.subject.as_str()
        };
        let meta = [post.author.as_deref(), post.created.as_deref()]
            .into_iter()
            .flatten()
            .filter(|s| !s.trim().is_empty())
            .collect::<Vec<_>>()
            .join(" — ");
        if meta.is_empty() {
            println!("{}", style_bold(&style_cyan(&one_line(subject))));
        } else {
            println!(
                "{}  {}",
                style_bold(&style_cyan(&one_line(subject))),
                style_dim(&meta)
            );
        }
        if !post.body_markdown.trim().is_empty() {
            println!("{}", post.body_markdown);
        }
        for att in &post.attachments {
            println!(
                "  {} {}  {}",
                style_green("attachment:"),
                att.name,
                style_dim(&att.url)
            );
        }
    }
}

fn print_announcements(items: &[ForumDiscussionSummary]) {
    if items.is_empty() {
        println!("{}", style_yellow("No announcements found."));
        return;
    }
    let mut table = new_rich_table(&["ID", "Course", "Subject", "Author", "Date"]);
    for item in items {
        table.add_row(vec![
            cell(
                item.id.to_string(),
                Some(Color::Cyan),
                false,
                Some(CellAlignment::Right),
            ),
            cell(
                item.course_name
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(one_line)
                    .unwrap_or_else(|| "-".to_string()),
                None,
                false,
                None,
            ),
            cell(one_line(&item.subject), None, true, None),
            cell(
                item.author
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(one_line)
                    .unwrap_or_else(|| "-".to_string()),
                None,
                false,
                None,
            ),
            cell(
                item.last_post
                    .as_deref()
                    .or(item.created.as_deref())
                    .filter(|s| !s.trim().is_empty())
                    .map(one_line)
                    .unwrap_or_else(|| "-".to_string()),
                Some(Color::DarkGrey),
                false,
                None,
            ),
        ]);
    }
    print_table_title("Recent Announcements");
    println!("{table}");
}

fn one_line(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_cmd::AgentCommand;

    fn utc(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, m, d, h, min, 0)
            .single()
            .expect("valid test datetime")
    }

    #[test]
    fn deadline_date_formatting_and_timezones() {
        let berlin = resolve_timezone(Some("Europe/Berlin")).expect("valid berlin tz");
        let ny = resolve_timezone(Some("America/New_York")).expect("valid ny tz");
        let now_utc = utc(2026, 12, 13, 17, 50);

        // 2026-12-17 11:40 UTC == 12:40 CET (Berlin) == 06:40 EST (New York)
        let due_ts = utc(2026, 12, 17, 11, 40).timestamp();

        let (formatted_de, rel_de, is_past_de, is_soon_de) =
            format_due_datetime(Some(due_ts), None, berlin, now_utc);
        assert_eq!(formatted_de, "Thu, 17 Dec, 12:40 CET");
        assert_eq!(rel_de, "in 3d 17h");
        assert!(!is_past_de);
        assert!(!is_soon_de);

        let (formatted_ny, _, _, _) =
            format_due_datetime(Some(due_ts), None, ny, now_utc);
        assert_eq!(formatted_ny, "Thu, 17 Dec, 06:40 EST");

        // Next year includes the year explicitly.
        let next_year_ts = utc(2027, 1, 15, 8, 0).timestamp();
        let (formatted_next, rel_next, _, _) =
            format_due_datetime(Some(next_year_ts), None, berlin, now_utc);
        assert_eq!(formatted_next, "Fri, 15 Jan 2027, 09:00 CET");
        assert_eq!(rel_next, "in 32d");

        // Overdue detection.
        let past_ts = utc(2026, 12, 13, 15, 50).timestamp();
        let (_, rel_past, is_past, is_soon) =
            format_due_datetime(Some(past_ts), None, berlin, now_utc);
        assert_eq!(rel_past, "2h ago");
        assert!(is_past);
        assert!(!is_soon);

        // Soon (<48h) detection.
        let soon_ts = utc(2026, 12, 14, 17, 50).timestamp();
        let (_, rel_soon, is_past_s, is_soon_s) =
            format_due_datetime(Some(soon_ts), None, berlin, now_utc);
        assert_eq!(rel_soon, "in 1d");
        assert!(!is_past_s);
        assert!(is_soon_s);
    }

    #[test]
    fn local_timezone_resolves_and_formats() {
        let tz = resolve_timezone(None).expect("local timezone resolves");
        assert_eq!(tz, ResolvedTz::Local);
        let now = utc(2026, 12, 13, 17, 50);
        let due = utc(2026, 12, 17, 11, 40).timestamp();
        let (formatted, rel, is_past, _) = format_due_datetime(Some(due), None, tz, now);
        assert!(!formatted.is_empty());
        assert!(formatted.contains("17 Dec"));
        assert_eq!(rel, "in 3d 17h");
        assert!(!is_past);
    }

    #[test]
    fn unknown_timezone_is_rejected() {
        let err = resolve_timezone(Some("Not/A_Real_Zone")).expect_err("invalid tz");
        assert!(err.to_string().contains("Unknown timezone"));
    }

    #[test]
    fn due_at_iso_fallback_formats() {
        let tz = resolve_timezone(Some("UTC")).expect("utc");
        let now = utc(2026, 12, 13, 17, 50);
        let (formatted, rel, _, _) =
            format_due_datetime(None, Some("2026-12-17T11:40:00+00:00"), tz, now);
        assert_eq!(formatted, "Thu, 17 Dec, 11:40 UTC");
        assert_eq!(rel, "in 3d 17h");
    }

    #[test]
    fn parses_agent_subcommands() {
        let cli = Cli::try_parse_from(["moodle", "agent", "prompt"]).expect("agent prompt");
        assert!(matches!(
            cli.command,
            Some(Command::Agent {
                command: AgentCommand::Prompt
            })
        ));

        let cli = Cli::try_parse_from([
            "moodle", "agent", "install", "--target", "claude", "--force",
        ])
        .expect("agent install");
        match cli.command {
            Some(Command::Agent {
                command: AgentCommand::Install { force, .. },
            }) => assert!(force),
            other => panic!("unexpected command: {other:?}"),
        }

        let cli = Cli::try_parse_from(["moodle", "agent", "mcp-config"]).expect("mcp-config");
        assert!(matches!(
            cli.command,
            Some(Command::Agent {
                command: AgentCommand::McpConfig
            })
        ));
    }

    #[test]
    fn parses_deadlines_with_timezone_and_flags() {
        let cli = Cli::try_parse_from([
            "moodle",
            "deadlines",
            "--days",
            "7",
            "--course",
            "42",
            "--limit",
            "10",
            "--no-overdue",
            "--tz",
            "Europe/Berlin",
            "--json",
        ])
        .expect("deadlines parse");
        match cli.command {
            Some(Command::Deadlines {
                days,
                course,
                limit,
                no_overdue,
                tz,
                json,
            }) => {
                assert_eq!(days, 7);
                assert_eq!(course, Some(42));
                assert_eq!(limit, 10);
                assert!(no_overdue);
                assert_eq!(tz.as_deref(), Some("Europe/Berlin"));
                assert!(json);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }

    #[test]
    fn parses_sync_all_tui_and_mcp() {
        let cli = Cli::try_parse_from(["moodle", "sync", "--all", "--out", "./courses"])
            .expect("sync --all");
        match cli.command {
            Some(Command::Sync {
                course_id,
                all,
                out,
                dry_run,
                force,
                no_remote_check,
                include_forums,
                json,
            }) => {
                assert_eq!(course_id, None);
                assert!(all);
                assert_eq!(out, PathBuf::from("./courses"));
                assert!(!dry_run);
                assert!(!force);
                assert!(!no_remote_check);
                assert!(!include_forums);
                assert!(!json);
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let cli = Cli::try_parse_from(["moodle", "tui"]).expect("tui parse");
        assert!(matches!(cli.command, Some(Command::Tui)));

        let cli = Cli::try_parse_from(["moodle", "mcp"]).expect("mcp parse");
        assert!(matches!(cli.command, Some(Command::Mcp)));
    }

    #[test]
    fn parses_auth_status_and_courses_filter() {
        let cli = Cli::try_parse_from(["moodle", "auth", "status", "--no-verify", "--json"])
            .expect("auth status parse");
        match cli.command {
            Some(Command::Auth {
                command: AuthCommand::Status { no_verify, json },
            }) => {
                assert!(no_verify);
                assert!(json);
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let cli = Cli::try_parse_from(["moodle", "courses", "--filter", "all", "--json"])
            .expect("courses parse");
        match cli.command {
            Some(Command::Courses { filter, json }) => {
                assert_eq!(filter, CourseFilter::All);
                assert!(json);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }
}
