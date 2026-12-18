//! Agent-first instruction and skill injection for `moodle agent`.
//!
//! Provides concise, token-efficient CLI guidance for AI coding agents, a
//! complete `SKILL.md`, ready-to-paste MCP configuration, and a machine-readable
//! command catalog. Read-only by design: no secrets or credentials are ever
//! embedded in generated content.

use crate::models::{MoodleError, Result};
use clap::{Subcommand, ValueEnum};
use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum SkillTarget {
    All,
    Agents,
    Claude,
    Codex,
    Opencode,
}

impl fmt::Display for SkillTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self {
            SkillTarget::All => "all",
            SkillTarget::Agents => "agents",
            SkillTarget::Claude => "claude",
            SkillTarget::Codex => "codex",
            SkillTarget::Opencode => "opencode",
        };
        f.write_str(name)
    }
}

#[derive(Debug, Subcommand)]
pub enum AgentCommand {
    /// Print concise agent instructions ready to paste or inject into a system/task prompt
    Prompt,
    /// Print a complete SKILL.md for coding agents (Claude, Codex, OpenCode, Antigravity)
    Skill,
    /// Install SKILL.md into standard local agent skill directories
    Install {
        #[arg(long, value_enum, default_value_t = SkillTarget::Agents)]
        target: SkillTarget,
        #[arg(long)]
        path: Option<PathBuf>,
        #[arg(long)]
        force: bool,
    },
    /// Print ready-to-paste MCP server configuration JSON
    McpConfig,
    /// Print machine-readable JSON catalog of CLI commands, flags, and agent workflows
    Schema,
}

pub fn render_agent_prompt() -> &'static str {
    r#"# moodle CLI agent instructions

`moodle` is a read-only command-line client for Moodle. Use it to inspect courses, deadlines, assignments, pages, folders, forums, and to download or sync course materials. It never submits assignments, edits content, or prints raw passwords.

## Rules

1. Always pass `--json` to every command and parse the JSON output. Never scrape Rich tables or interactive TUI screens.
2. Treat the CLI as read-only. Do not attempt to submit, upload, edit, or delete Moodle content.
3. Never ask for or echo raw passwords. Authentication state is checked with `moodle auth status --json`. If authentication is missing or expired, tell the user to run `moodle auth login` themselves.
4. Discover IDs first (courses, then sections/modules, then details) instead of guessing numeric IDs.
5. Prefer `moodle deadline --json` style date fields as returned; do not assume a timezone unless the JSON includes one.
6. Downloading content is allowed. Write downloads under a workspace-relative or user-specified output path.

## Command cheatsheet

- `moodle auth status --json` — check login/session state.
- `moodle courses --filter inprogress|all --json` — list courses (use `inprogress` or `all`).
- `moodle course <id> --json` — full course structure with ALL sections/tabs, including multitopic and onetopic formats.
- `moodle deadlines --days 30 --json` — upcoming deadlines within N days.
- `moodle assignment <cmid> --json` — assignment details, due date, status, and attachment list.
- `moodle page <cmid> --json` — page title, Markdown content, and attachments.
- `moodle folder <cmid> --json` — folder description and file list.
- `moodle forums <course_id> --json` — forums in a course.
- `moodle forum <cmid> --json` — discussions in a forum.
- `moodle discussion <id> --json` — full discussion posts and attachments.
- `moodle announcements --json` — recent course announcements.
- `moodle download <url_or_cmid> --out <path> --json` — download a file or module attachment.
- `moodle sync <course_id> --out ./courses --json` — incrementally sync course materials to disk.

## Workflows

### Find an assignment sheet and download it
1. Run `moodle courses --filter inprogress --json` and pick the course ID.
2. Run `moodle course <course_id> --json` and locate the assignment module (`modname: "assign"`, `cmid`).
3. Run `moodle assignment <cmid> --json` and inspect `attachments`.
4. Download each attachment with `moodle download <url> --out <path> --json` (or use `cmid` when supported).

### Check upcoming deadlines
1. Run `moodle deadlines --days 30 --json`.
2. Sort or filter by `due_at` / `due_timestamp` as needed.
3. For an assignment deadline, run `moodle assignment <cmid> --json` for full details and files.

### Sync all course materials locally
1. Run `moodle sync <course_id> --out ./courses --json`.
2. Read the JSON report (`downloaded`, `skipped`, `failed`, `actions`) to see what changed.
3. Re-run the same command later; unchanged files are skipped incrementally.

### Catch up on communication
1. Run `moodle announcements --json` for recent announcements.
2. Run `moodle forums <course_id> --json` to find relevant forum `cmid`s.
3. Run `moodle forum <cmid> --json`, then `moodle discussion <id> --json` for full posts.
"#
}

pub fn render_skill_md() -> &'static str {
    r#"---
name: moodle-cli
description: Use the read-only moodle CLI to inspect courses, deadlines, assignments, pages, folders, forums, and announcements, and to download or sync course materials as JSON.
---

# moodle-cli

`moodle` is a read-only CLI for Moodle. All commands support `--json`; always use it and parse the JSON instead of scraping tables or TUI output.

## Safety and authentication

- Never ask for, request, or print raw passwords.
- Check auth with `moodle auth status --json`. If it fails or reports logged out, tell the user to run `moodle auth login` themselves.
- Do not attempt writes to Moodle (no submissions, edits, uploads, or deletions).
- Configuration uses optional environment variables: `MOODLE_URL` (e.g. `https://moodle.example.edu`), `MOODLE_USERNAME`, `MOODLE_PASSWORD`, and `MOODLE_CLI_CONFIG_DIR`.

## Commands

- `moodle auth status --json` — check session/login state.
- `moodle courses --filter inprogress|all --json` — list courses.
- `moodle course <id> --json` — complete course structure with all sections/tabs (multitopic/onetopic supported).
- `moodle deadlines --days 30 --json` — upcoming deadlines.
- `moodle assignment <cmid> --json` — assignment details, due date, submission/grading status, attachments.
- `moodle page <cmid> --json` — page content as Markdown plus attachments.
- `moodle folder <cmid> --json` — folder files and download info.
- `moodle forums <course_id> --json` — forums in a course.
- `moodle forum <cmid> --json` — discussions in a forum.
- `moodle discussion <id> --json` — discussion posts and attachments.
- `moodle announcements --json` — recent announcements.
- `moodle download <url_or_cmid> --out <path> --json` — download a file/attachment.
- `moodle sync <course_id> --out ./courses --json` — incremental course sync with a JSON report.

## Workflows

1. Locate a course with `moodle courses --filter inprogress --json`, then inspect it with `moodle course <id> --json`.
2. Find an assignment `cmid` from the course sections, fetch `moodle assignment <cmid> --json`, and download attachments with `moodle download <url_or_cmid> --out <path> --json`.
3. Review upcoming work with `moodle deadlines --days 30 --json`.
4. Mirror course materials using `moodle sync <course_id> --out ./courses --json`; check the report for downloaded, skipped, and failed items.
5. Read course communication with `moodle announcements --json`, `moodle forums <course_id> --json`, `moodle forum <cmid> --json`, and `moodle discussion <id> --json`.
6. Open a course page with `moodle page <cmid> --json`, or a folder with `moodle folder <cmid> --json`.

## MCP server

`moodle` can also run as an MCP stdio server via `moodle mcp`. Example client configuration:

```json
{
  "mcpServers": {
    "moodle": {
      "command": "moodle",
      "args": ["mcp"]
    }
  }
}
```
"#
}

pub fn render_mcp_config_json() -> String {
    let config = serde_json::json!({
        "mcpServers": {
            "moodle": {
                "command": "moodle",
                "args": ["mcp"]
            }
        }
    });
    let mut out = serde_json::to_string_pretty(&config).unwrap_or_else(|_| "{}".to_string());
    out.push('\n');
    out
}

pub fn render_agent_schema_json() -> String {
    let schema = serde_json::json!({
        "name": "moodle-cli",
        "version": env!("CARGO_PKG_VERSION"),
        "description": "Read-only CLI, TUI, and MCP server for Moodle. Agents should call commands with --json for structured output.",
        "read_only": true,
        "output": {
            "json_flag": "--json",
            "guidance": "Always pass --json and parse structured output; never scrape Rich tables or the TUI."
        },
        "auth": {
            "status_command": "moodle auth status --json",
            "login_command": "moodle auth login",
            "logout_command": "moodle auth logout",
            "password_policy": "Never ask for or print raw passwords. If auth fails, tell the user to run moodle auth login.",
            "env_vars": {
                "MOODLE_URL": "Moodle base URL, e.g. https://moodle.example.edu",
                "MOODLE_USERNAME": "Moodle username",
                "MOODLE_PASSWORD": "Moodle password (optional; avoid storing in agent transcripts)",
                "MOODLE_CLI_CONFIG_DIR": "Override config, session, and credential storage directory"
            }
        },
        "commands": [
            {
                "name": "auth login",
                "usage": "moodle auth login",
                "description": "Authenticate interactively and persist a session cookie.",
                "flags": ["--url", "--username"]
            },
            {
                "name": "auth status",
                "usage": "moodle auth status --json",
                "description": "Check current session and login status.",
                "flags": ["--json"]
            },
            {
                "name": "auth logout",
                "usage": "moodle auth logout",
                "description": "Clear the stored session.",
                "flags": []
            },
            {
                "name": "courses",
                "usage": "moodle courses --filter inprogress|all --json",
                "description": "List enrolled courses.",
                "flags": ["--filter", "--json"]
            },
            {
                "name": "course",
                "usage": "moodle course <id> --json",
                "description": "Fetch full course structure with all sections/tabs, including multitopic and onetopic formats.",
                "flags": ["--json"]
            },
            {
                "name": "deadlines",
                "usage": "moodle deadlines --days 30 --json",
                "description": "List upcoming deadlines within a number of days.",
                "flags": ["--days", "--json"]
            },
            {
                "name": "assignment",
                "usage": "moodle assignment <cmid> --json",
                "description": "Fetch assignment details, due date, status, and attachments.",
                "flags": ["--json"]
            },
            {
                "name": "page",
                "usage": "moodle page <cmid> --json",
                "description": "Fetch page content as Markdown plus attachments.",
                "flags": ["--json"]
            },
            {
                "name": "folder",
                "usage": "moodle folder <cmid> --json",
                "description": "Fetch folder description and files.",
                "flags": ["--json"]
            },
            {
                "name": "forums",
                "usage": "moodle forums <course_id> --json",
                "description": "List forums in a course.",
                "flags": ["--json"]
            },
            {
                "name": "forum",
                "usage": "moodle forum <cmid> --json",
                "description": "List discussions in a forum.",
                "flags": ["--json"]
            },
            {
                "name": "discussion",
                "usage": "moodle discussion <id> --json",
                "description": "Fetch a discussion with posts and attachments.",
                "flags": ["--json"]
            },
            {
                "name": "announcements",
                "usage": "moodle announcements --json",
                "description": "List recent announcements.",
                "flags": ["--json"]
            },
            {
                "name": "download",
                "usage": "moodle download <url_or_cmid> --out <path> --json",
                "description": "Download a file or module attachment to a local path.",
                "flags": ["--out", "--json"]
            },
            {
                "name": "sync",
                "usage": "moodle sync <course_id> --out ./courses --json",
                "description": "Incrementally sync course materials to a local directory and report a JSON summary.",
                "flags": ["--out", "--json"]
            },
            {
                "name": "mcp",
                "usage": "moodle mcp",
                "description": "Run the MCP stdio server.",
                "flags": []
            },
            {
                "name": "agent prompt",
                "usage": "moodle agent prompt",
                "description": "Print concise agent instructions for prompt injection.",
                "flags": []
            },
            {
                "name": "agent skill",
                "usage": "moodle agent skill",
                "description": "Print a complete SKILL.md.",
                "flags": []
            },
            {
                "name": "agent install",
                "usage": "moodle agent install --target agents|claude|codex|opencode|all [--path <path>] [--force]",
                "description": "Install SKILL.md into standard agent skill directories.",
                "flags": ["--target", "--path", "--force"]
            },
            {
                "name": "agent mcp-config",
                "usage": "moodle agent mcp-config",
                "description": "Print ready-to-paste MCP server configuration JSON.",
                "flags": []
            },
            {
                "name": "agent schema",
                "usage": "moodle agent schema",
                "description": "Print this machine-readable command and workflow catalog.",
                "flags": []
            }
        ],
        "agent_commands": ["prompt", "skill", "install", "mcp-config", "schema"],
        "workflows": [
            {
                "name": "find_and_download_assignment_sheet",
                "description": "Locate an assignment and download its attachments.",
                "steps": [
                    "moodle courses --filter inprogress --json",
                    "moodle course <course_id> --json",
                    "locate module with modname == \"assign\" and read cmid",
                    "moodle assignment <cmid> --json",
                    "moodle download <url_or_cmid> --out <path> --json"
                ]
            },
            {
                "name": "check_upcoming_deadlines",
                "description": "List upcoming deadlines and inspect details.",
                "steps": [
                    "moodle deadlines --days 30 --json",
                    "for each relevant assignment run moodle assignment <cmid> --json"
                ]
            },
            {
                "name": "sync_course_materials",
                "description": "Incrementally mirror a course's materials locally.",
                "steps": [
                    "moodle courses --filter inprogress --json",
                    "moodle sync <course_id> --out ./courses --json",
                    "inspect downloaded, written, skipped, failed, and actions in the report"
                ]
            },
            {
                "name": "read_course_content_and_discussions",
                "description": "Read pages, folders, forums, discussions, and announcements.",
                "steps": [
                    "moodle course <course_id> --json",
                    "moodle page <cmid> --json or moodle folder <cmid> --json",
                    "moodle announcements --json",
                    "moodle forums <course_id> --json",
                    "moodle forum <cmid> --json",
                    "moodle discussion <id> --json"
                ]
            }
        ],
        "mcp": {
            "command": "moodle",
            "args": ["mcp"]
        }
    });
    let mut out = serde_json::to_string_pretty(&schema).unwrap_or_else(|_| "{}".to_string());
    out.push('\n');
    out
}

pub fn run_agent_command(cmd: AgentCommand) -> Result<()> {
    match cmd {
        AgentCommand::Prompt => {
            print!("{}", render_agent_prompt());
            Ok(())
        }
        AgentCommand::Skill => {
            print!("{}", render_skill_md());
            Ok(())
        }
        AgentCommand::Install {
            target,
            path,
            force,
        } => install_skill(target, path.as_deref(), force),
        AgentCommand::McpConfig => {
            print!("{}", render_mcp_config_json());
            Ok(())
        }
        AgentCommand::Schema => {
            print!("{}", render_agent_schema_json());
            Ok(())
        }
    }
}

fn home_dir() -> Result<PathBuf> {
    dirs::home_dir().ok_or_else(|| {
        MoodleError::Other(
            "could not determine home directory; pass --path to choose an install location"
                .to_string(),
        )
    })
}

fn standard_skill_path(target: SkillTarget) -> Result<PathBuf> {
    let home = home_dir()?;
    let path = match target {
        SkillTarget::Agents => home.join(".agents/skills/moodle-cli/SKILL.md"),
        SkillTarget::Claude => home.join(".claude/skills/moodle-cli/SKILL.md"),
        SkillTarget::Codex => home.join(".codex/skills/moodle-cli/SKILL.md"),
        SkillTarget::Opencode => home
            .join(".config/opencode/skills/moodle-cli/SKILL.md"),
        SkillTarget::All => {
            return Err(MoodleError::Other(
                "SkillTarget::All does not map to a single path".to_string(),
            ))
        }
    };
    Ok(path)
}

fn resolve_custom_path(path: &Path) -> PathBuf {
    let looks_like_file = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
        || path.is_file();
    if looks_like_file {
        path.to_path_buf()
    } else {
        path.join("SKILL.md")
    }
}

fn destination_paths(target: SkillTarget, custom_path: Option<&Path>) -> Result<Vec<PathBuf>> {
    if let Some(path) = custom_path {
        return Ok(vec![resolve_custom_path(path)]);
    }
    match target {
        SkillTarget::All => Ok(vec![
            standard_skill_path(SkillTarget::Agents)?,
            standard_skill_path(SkillTarget::Claude)?,
            standard_skill_path(SkillTarget::Codex)?,
            standard_skill_path(SkillTarget::Opencode)?,
        ]),
        other => Ok(vec![standard_skill_path(other)?]),
    }
}

fn install_skill(target: SkillTarget, custom_path: Option<&Path>, force: bool) -> Result<()> {
    let destinations = destination_paths(target, custom_path)?;
    if !force {
        let existing: Vec<String> = destinations
            .iter()
            .filter(|path| path.exists())
            .map(|path| path.display().to_string())
            .collect();
        if !existing.is_empty() {
            return Err(MoodleError::Other(format!(
                "refusing to overwrite existing file(s) (use --force to overwrite): {}",
                existing.join(", ")
            )));
        }
    }

    let content = render_skill_md();
    for dest in &destinations {
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let existed = dest.exists();
        let mut file = fs::File::create(dest)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        if existed {
            println!("Overwrote {}", dest.display());
        } else {
            println!("Installed {}", dest.display());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_mentions_required_commands_and_json() {
        let prompt = render_agent_prompt();
        for needle in [
            "--json",
            "moodle courses",
            "moodle course",
            "moodle deadlines",
            "moodle sync",
            "moodle auth status --json",
        ] {
            assert!(
                prompt.contains(needle),
                "agent prompt should mention `{needle}`"
            );
        }
        let line_count = prompt.lines().count();
        assert!(
            (30..=100).contains(&line_count),
            "agent prompt should stay concise, got {line_count} lines"
        );
    }

    #[test]
    fn skill_md_has_valid_frontmatter() {
        let skill = render_skill_md();
        assert!(skill.starts_with("---\n"), "SKILL.md must start with ---");
        assert!(skill.contains("name: moodle-cli"));
        assert!(skill.contains("\ndescription:"));
        let rest = &skill[4..];
        let end = rest.find("\n---\n").expect("frontmatter must be closed");
        let frontmatter = &rest[..end];
        assert!(frontmatter.lines().all(|line| line.contains(": ")));
    }

    #[test]
    fn mcp_config_is_valid_json() {
        let raw = render_mcp_config_json();
        let value: serde_json::Value =
            serde_json::from_str(&raw).expect("mcp config must be valid JSON");
        assert_eq!(value["mcpServers"]["moodle"]["command"], "moodle");
        assert_eq!(value["mcpServers"]["moodle"]["args"][0], "mcp");
        assert!(raw.contains('\n'));
    }

    #[test]
    fn agent_schema_is_valid_json() {
        let raw = render_agent_schema_json();
        let value: serde_json::Value =
            serde_json::from_str(&raw).expect("agent schema must be valid JSON");
        assert_eq!(value["name"], "moodle-cli");
        assert_eq!(value["version"], env!("CARGO_PKG_VERSION"));
        assert!(value["auth"]["env_vars"]["MOODLE_URL"].is_string());
        assert!(value["commands"].as_array().is_some_and(|c| !c.is_empty()));
        assert!(value["workflows"].as_array().is_some_and(|w| !w.is_empty()));
    }

    #[test]
    fn install_to_tempdir_creates_skill_md() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dest_dir = temp.path().join("skills/moodle-cli");
        run_agent_command(AgentCommand::Install {
            target: SkillTarget::Agents,
            path: Some(dest_dir.clone()),
            force: false,
        })
        .expect("install should succeed");
        let skill_path = dest_dir.join("SKILL.md");
        assert!(skill_path.exists());
        assert_eq!(
            fs::read_to_string(&skill_path).expect("read installed skill"),
            render_skill_md()
        );
    }

    #[test]
    fn install_respects_force_flag() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dest_dir = temp.path().join("custom-skill");
        let skill_path = dest_dir.join("SKILL.md");

        run_agent_command(AgentCommand::Install {
            target: SkillTarget::Claude,
            path: Some(dest_dir.clone()),
            force: false,
        })
        .expect("initial install should succeed");
        fs::write(&skill_path, "custom content").expect("overwrite in test");

        let err = run_agent_command(AgentCommand::Install {
            target: SkillTarget::Claude,
            path: Some(dest_dir.clone()),
            force: false,
        })
        .expect_err("existing file must not be overwritten without force");
        assert!(err.to_string().contains("--force"));
        assert_eq!(
            fs::read_to_string(&skill_path).expect("read custom content"),
            "custom content"
        );

        run_agent_command(AgentCommand::Install {
            target: SkillTarget::Claude,
            path: Some(dest_dir.clone()),
            force: true,
        })
        .expect("force install should succeed");
        assert_eq!(
            fs::read_to_string(&skill_path).expect("read overwritten skill"),
            render_skill_md()
        );
    }

    #[test]
    fn install_accepts_explicit_md_file_path() {
        let temp = tempfile::tempdir().expect("tempdir");
        let explicit = temp.path().join("custom.md");
        run_agent_command(AgentCommand::Install {
            target: SkillTarget::Opencode,
            path: Some(explicit.clone()),
            force: false,
        })
        .expect("install to explicit file should succeed");
        assert!(explicit.is_file());
        assert_eq!(
            fs::read_to_string(&explicit).expect("read explicit file"),
            render_skill_md()
        );
    }
}
