//! Read-only MCP (Model Context Protocol) server over stdio for moodle-cli.
//!
//! Implements line-delimited JSON-RPC 2.0 on stdin/stdout and exposes the core
//! MoodleClient operations as read-only tools. Diagnostics never go to stdout.

use crate::cli::resolve_output_path;
use crate::client::MoodleClient;
use crate::models::Result;
use crate::sync::{sync_course, SyncOptions};
use serde::Serialize;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const INSTRUCTIONS: &str = "Read-only Moodle assistant for courses, deadlines, assignments, pages, folders, forums, announcements, and incremental local course sync. If authentication fails, tell the user to run 'moodle auth login' in their terminal.";

const TOOL_NAMES: &[&str] = &[
    "moodle_whoami",
    "moodle_list_courses",
    "moodle_get_course",
    "moodle_get_deadlines",
    "moodle_get_assignment",
    "moodle_get_page",
    "moodle_get_folder",
    "moodle_list_forums",
    "moodle_list_discussions",
    "moodle_get_discussion",
    "moodle_get_announcements",
    "moodle_sync_course",
];

/// Run the MCP stdio server until stdin closes.
pub async fn run_mcp_server() -> Result<()> {
    let stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let mut reader = BufReader::new(stdin).lines();

    while let Some(line) = reader.next_line().await? {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<Value>(trimmed) {
            Ok(request) => handle_rpc_request(request).await,
            Err(_) => Some(rpc_error(Value::Null, -32700, "Parse error")),
        };
        if let Some(response) = response {
            let mut encoded = serde_json::to_string(&response)?;
            encoded.push('\n');
            stdout.write_all(encoded.as_bytes()).await?;
            stdout.flush().await?;
        }
    }
    Ok(())
}

/// Handle a single JSON-RPC request and return an optional response.
///
/// Notifications (such as `notifications/initialized`) return `None`.
pub async fn handle_rpc_request(req: Value) -> Option<Value> {
    if !req.is_object() {
        return Some(rpc_error(Value::Null, -32600, "Invalid Request"));
    }
    let method = req.get("method").and_then(Value::as_str);
    if method == Some("notifications/initialized") {
        return None;
    }
    let Some(id) = req.get("id").cloned() else {
        // JSON-RPC notifications never receive a response.
        return None;
    };
    let Some(method) = method else {
        return Some(rpc_error(id, -32600, "Invalid Request"));
    };
    let params = req.get("params").cloned().unwrap_or(Value::Null);

    match method {
        "initialize" => Some(rpc_result(id, initialize_result())),
        "ping" => Some(rpc_result(id, json!({}))),
        "tools/list" => Some(rpc_result(id, json!({ "tools": tool_definitions() }))),
        "tools/call" => Some(rpc_result(id, call_tool(&params).await)),
        other => Some(rpc_error(
            id,
            -32601,
            &format!("Method not found: {other}"),
        )),
    }
}

fn initialize_result() -> Value {
    json!({
        "protocolVersion": "2024-11-05",
        "capabilities": {
            "tools": {}
        },
        "serverInfo": {
            "name": "moodle",
            "version": env!("CARGO_PKG_VERSION")
        },
        "instructions": INSTRUCTIONS
    })
}

fn rpc_result(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
}

fn tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "moodle_whoami",
            "description": "Return the currently authenticated Moodle user, site name, and session status.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "verify": {
                        "type": "boolean",
                        "description": "Verify the session live against Moodle.",
                        "default": true
                    }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "moodle_list_courses",
            "description": "List enrolled Moodle courses. classification is one of inprogress, all, past, future, favourites, or hidden.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "classification": {
                        "type": "string",
                        "description": "Course classification filter.",
                        "enum": ["inprogress", "all", "past", "future", "favourites", "hidden"],
                        "default": "inprogress"
                    }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "moodle_get_course",
            "description": "Fetch sections, activities, files, and descriptions for a Moodle course, including all tabs (multitopic/onetopic).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "course_id": {
                        "type": "integer",
                        "description": "Moodle course ID."
                    }
                },
                "required": ["course_id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "moodle_get_deadlines",
            "description": "Fetch upcoming deadlines, assignments, and calendar events across courses.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "days": {
                        "type": "integer",
                        "description": "Lookahead window in days.",
                        "default": 30
                    },
                    "course_id": {
                        "type": ["integer", "null"],
                        "description": "Optional course ID filter."
                    },
                    "limit": {
                        "type": "integer",
                        "description": "Maximum number of events.",
                        "default": 50
                    },
                    "include_overdue": {
                        "type": "boolean",
                        "description": "Include overdue items.",
                        "default": true
                    }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "moodle_get_assignment",
            "description": "Fetch a Moodle assignment's description, due date, submission/grading status, and attachment links.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "cmid": {
                        "type": "integer",
                        "description": "Assignment course-module ID (cmid)."
                    }
                },
                "required": ["cmid"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "moodle_get_page",
            "description": "Fetch a Moodle Page module rendered as Markdown with attachments.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "cmid": {
                        "type": "integer",
                        "description": "Page course-module ID (cmid)."
                    }
                },
                "required": ["cmid"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "moodle_get_folder",
            "description": "List all files and nested subfolders inside a Moodle Folder module.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "cmid": {
                        "type": "integer",
                        "description": "Folder course-module ID (cmid)."
                    }
                },
                "required": ["cmid"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "moodle_list_forums",
            "description": "List all forums in a Moodle course, tagging announcement forums.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "course_id": {
                        "type": "integer",
                        "description": "Moodle course ID."
                    }
                },
                "required": ["course_id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "moodle_list_discussions",
            "description": "List recent discussion threads in a Moodle forum.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "forum_cmid": {
                        "type": "integer",
                        "description": "Forum course-module ID (cmid)."
                    },
                    "limit": {
                        "type": "integer",
                        "description": "Maximum number of discussions.",
                        "default": 20
                    }
                },
                "required": ["forum_cmid"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "moodle_get_discussion",
            "description": "Read all posts and attachment links in a Moodle forum discussion.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "discussion_id": {
                        "type": "integer",
                        "description": "Forum discussion ID (d=...)."
                    }
                },
                "required": ["discussion_id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "moodle_get_announcements",
            "description": "Fetch recent course announcements across one or all in-progress courses.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "course_id": {
                        "type": ["integer", "null"],
                        "description": "Optional course ID filter."
                    },
                    "limit": {
                        "type": "integer",
                        "description": "Maximum number of announcements.",
                        "default": 15
                    }
                },
                "additionalProperties": false
            }
        }),
        json!({
            "name": "moodle_sync_course",
            "description": "Incrementally sync a course's files, folders, pages, and assignments to a local output directory.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "course_id": {
                        "type": "integer",
                        "description": "Moodle course ID."
                    },
                    "output_dir": {
                        "type": "string",
                        "description": "Destination directory for synced course materials.",
                        "default": "./courses"
                    },
                    "dry_run": {
                        "type": "boolean",
                        "description": "Preview changes without downloading.",
                        "default": false
                    },
                    "include_forums": {
                        "type": "boolean",
                        "description": "Also export forum discussions as Markdown.",
                        "default": false
                    }
                },
                "required": ["course_id"],
                "additionalProperties": false
            }
        }),
    ]
}

async fn call_tool(params: &Value) -> Value {
    let Some(name) = params
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    else {
        return tool_error_result("Missing tool name.".to_string());
    };
    let args = params
        .get("arguments")
        .filter(|value| !value.is_null())
        .cloned()
        .unwrap_or_else(|| json!({}));
    match dispatch_tool(name, &args).await {
        Ok(value) => tool_text_result(value),
        Err(message) => tool_error_result(message),
    }
}

fn tool_text_result(value: Value) -> Value {
    let text = match &value {
        Value::String(text) => text.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_else(|_| other.to_string()),
    };
    json!({
        "content": [{
            "type": "text",
            "text": text
        }]
    })
}

fn tool_error_result(message: String) -> Value {
    json!({
        "content": [{
            "type": "text",
            "text": message
        }],
        "isError": true
    })
}

fn to_value<T: Serialize>(value: T) -> std::result::Result<Value, String> {
    serde_json::to_value(value).map_err(|err| err.to_string())
}

async fn dispatch_tool(name: &str, args: &Value) -> std::result::Result<Value, String> {
    if !TOOL_NAMES.contains(&name) {
        return Err(format!("Unknown tool: {name}"));
    }
    let mut client = MoodleClient::new(None, true, true).map_err(|err| err.to_string())?;

    match name {
        "moodle_whoami" => {
            let verify = arg_bool(args, "verify", true)?;
            let info = client.whoami(verify).await.map_err(|err| err.to_string())?;
            to_value(info)
        }
        "moodle_list_courses" => {
            let classification = arg_string(args, "classification", "inprogress")?;
            let courses = client
                .list_courses(&classification, "fullname")
                .await
                .map_err(|err| err.to_string())?;
            to_value(courses)
        }
        "moodle_get_course" => {
            let course_id = required_u64(args, "course_id")?;
            let course = client
                .get_course(course_id)
                .await
                .map_err(|err| err.to_string())?;
            to_value(course)
        }
        "moodle_get_deadlines" => {
            let days = arg_i64(args, "days", 30)?;
            let course_id = optional_u64(args, "course_id")?;
            let limit = arg_usize(args, "limit", 50)?;
            let include_overdue = arg_bool(args, "include_overdue", true)?;
            let events = client
                .get_deadlines(days, course_id, limit, include_overdue)
                .await
                .map_err(|err| err.to_string())?;
            to_value(events)
        }
        "moodle_get_assignment" => {
            let cmid = required_u64(args, "cmid")?;
            let detail = client
                .get_assignment(cmid)
                .await
                .map_err(|err| err.to_string())?;
            to_value(detail)
        }
        "moodle_get_page" => {
            let cmid = required_u64(args, "cmid")?;
            let page = client
                .get_page(cmid)
                .await
                .map_err(|err| err.to_string())?;
            to_value(page)
        }
        "moodle_get_folder" => {
            let cmid = required_u64(args, "cmid")?;
            let folder = client
                .get_folder(cmid)
                .await
                .map_err(|err| err.to_string())?;
            to_value(folder)
        }
        "moodle_list_forums" => {
            let course_id = required_u64(args, "course_id")?;
            let forums = client
                .list_forums(course_id)
                .await
                .map_err(|err| err.to_string())?;
            to_value(forums)
        }
        "moodle_list_discussions" => {
            let forum_cmid = required_u64(args, "forum_cmid")?;
            let limit = arg_usize(args, "limit", 20)?;
            let discussions = client
                .list_discussions(forum_cmid, None, None, limit)
                .await
                .map_err(|err| err.to_string())?;
            to_value(discussions)
        }
        "moodle_get_discussion" => {
            let discussion_id = required_u64(args, "discussion_id")?;
            let detail = client
                .get_discussion(discussion_id)
                .await
                .map_err(|err| err.to_string())?;
            to_value(detail)
        }
        "moodle_get_announcements" => {
            let course_id = optional_u64(args, "course_id")?;
            let limit = arg_usize(args, "limit", 15)?;
            let items = client
                .get_announcements(course_id, limit)
                .await
                .map_err(|err| err.to_string())?;
            to_value(items)
        }
        "moodle_sync_course" => {
            let course_id = required_u64(args, "course_id")?;
            let output_dir = arg_string(args, "output_dir", "./courses")?;
            let dry_run = arg_bool(args, "dry_run", false)?;
            let include_forums = arg_bool(args, "include_forums", false)?;
            let dest = resolve_output_path(&output_dir);
            let report = sync_course(
                &mut client,
                course_id,
                &dest,
                SyncOptions {
                    dry_run,
                    force: false,
                    check_remote: true,
                    include_forums,
                },
            )
            .await
            .map_err(|err| err.to_string())?;
            to_value(report)
        }
        _ => Err(format!("Unknown tool: {name}")),
    }
}

fn value_to_u64(value: &Value) -> Option<u64> {
    match value {
        Value::Number(number) => number
            .as_u64()
            .or_else(|| number.as_i64().filter(|v| *v >= 0).map(|v| v as u64)),
        Value::String(text) => text.trim().parse::<u64>().ok(),
        _ => None,
    }
}

fn value_to_i64(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_u64().and_then(|v| i64::try_from(v).ok())),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn required_u64(args: &Value, key: &str) -> std::result::Result<u64, String> {
    let value = args
        .get(key)
        .ok_or_else(|| format!("Missing required argument: {key}"))?;
    value_to_u64(value).ok_or_else(|| format!("Invalid integer argument: {key}"))
}

fn optional_u64(args: &Value, key: &str) -> std::result::Result<Option<u64>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value_to_u64(value)
            .map(Some)
            .ok_or_else(|| format!("Invalid integer argument: {key}")),
    }
}

fn arg_i64(args: &Value, key: &str, default: i64) -> std::result::Result<i64, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(value) => value_to_i64(value).ok_or_else(|| format!("Invalid integer argument: {key}")),
    }
}

fn arg_usize(args: &Value, key: &str, default: usize) -> std::result::Result<usize, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(value) => {
            let parsed =
                value_to_u64(value).ok_or_else(|| format!("Invalid integer argument: {key}"))?;
            usize::try_from(parsed).map_err(|_| format!("Integer argument out of range: {key}"))
        }
    }
}

fn arg_bool(args: &Value, key: &str, default: bool) -> std::result::Result<bool, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(value)) => Ok(*value),
        Some(Value::String(text)) => match text.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => Ok(true),
            "0" | "false" | "no" | "off" => Ok(false),
            _ => Err(format!("Invalid boolean argument: {key}")),
        },
        Some(_) => Err(format!("Invalid boolean argument: {key}")),
    }
}

fn arg_string(
    args: &Value,
    key: &str,
    default: &str,
) -> std::result::Result<String, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default.to_string()),
        Some(Value::String(text)) => Ok(text.clone()),
        Some(_) => Err(format!("Invalid string argument: {key}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[tokio::test]
    async fn initialize_returns_protocol_capabilities_and_server_info() {
        let req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {}
        });
        let resp = handle_rpc_request(req).await.expect("initialize response");
        assert_eq!(resp["jsonrpc"], "2.0");
        assert_eq!(resp["id"], 1);
        let result = &resp["result"];
        assert_eq!(result["protocolVersion"], "2024-11-05");
        assert_eq!(result["capabilities"]["tools"], json!({}));
        assert_eq!(result["serverInfo"]["name"], "moodle");
        assert_eq!(result["serverInfo"]["version"], env!("CARGO_PKG_VERSION"));
        assert!(result["instructions"].as_str().is_some_and(|s| !s.is_empty()));
    }

    #[tokio::test]
    async fn tools_list_contains_all_twelve_tools() {
        let req = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list"
        });
        let resp = handle_rpc_request(req).await.expect("tools/list response");
        let tools = resp["result"]["tools"].as_array().expect("tools array");
        let names: BTreeSet<&str> = tools
            .iter()
            .filter_map(|tool| tool["name"].as_str())
            .collect();
        let expected: BTreeSet<&str> = TOOL_NAMES.iter().copied().collect();
        assert_eq!(names, expected);
        assert_eq!(tools.len(), 12);
        for tool in tools {
            assert!(tool["description"].as_str().is_some_and(|s| !s.is_empty()));
            assert_eq!(tool["inputSchema"]["type"], "object");
            assert!(tool["inputSchema"]["properties"].is_object());
        }
    }

    #[tokio::test]
    async fn ping_returns_empty_result() {
        let req = json!({
            "jsonrpc": "2.0",
            "id": "ping-1",
            "method": "ping"
        });
        let resp = handle_rpc_request(req).await.expect("ping response");
        assert_eq!(resp["jsonrpc"], "2.0");
        assert_eq!(resp["id"], "ping-1");
        assert_eq!(resp["result"], json!({}));
    }

    #[tokio::test]
    async fn initialized_notification_returns_no_response() {
        let req = json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        });
        assert!(handle_rpc_request(req).await.is_none());
    }

    #[tokio::test]
    async fn unknown_method_and_unknown_tool_errors() {
        let resp = handle_rpc_request(json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "does/not/exist"
        }))
        .await
        .expect("error response");
        assert_eq!(resp["error"]["code"], -32601);

        let resp = handle_rpc_request(json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {"name": "not_a_tool", "arguments": {}}
        }))
        .await
        .expect("tool error response");
        assert_eq!(resp["result"]["isError"], true);
        assert!(resp["result"]["content"][0]["text"]
            .as_str()
            .is_some_and(|s| s.contains("Unknown tool")));
    }
}
