//! Core Moodle client using authenticated MoodleSession cookies, AJAX RPC, and HTML parsers.

use crate::config::{self, AppConfig, StoredSession};
use crate::models::{
    AssignmentDetail, Course, CourseDetail, DeadlineEvent, FileAttachment, FolderDetail,
    ForumDiscussionDetail, ForumDiscussionSummary, ForumSummary, MoodleError, PageDetail,
    RemoteFileMeta, Result, UserInfo,
};
use crate::parsers::{
    extract_login_error, extract_logintoken, extract_moodle_cfg, extract_user_fullname,
    html_to_markdown, is_login_page, merge_course_details, parse_assignment_page,
    parse_course_page, parse_courseformat_state, parse_courses_fallback_html,
    parse_discussion_posts, parse_folder_module, parse_forum_discussions, parse_page_module,
    parse_resource_file_url, parse_url_module_target,
};
use chrono::{Local, SecondsFormat, TimeZone, Utc};
use futures_util::StreamExt;
use percent_encoding::percent_decode_str;
use regex::Regex;
use reqwest::cookie::{CookieStore, Jar};
use reqwest::header::HeaderMap;
use reqwest::redirect::Policy;
use serde_json::{json, Map as JsonMap, Value};
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use url::Url;

const DEFAULT_USER_AGENT: &str = "moodle-cli/0.2 (+https://github.com/yxnn1c/moodle-cli)";

const ANNOUNCEMENT_KEYWORDS: &[&str] = &[
    "ankündig",
    "ankuendig",
    "announcement",
    "nachrichten",
    "news forum",
    "neuigkeiten",
];

fn build_clients(jar: &Arc<Jar>) -> Result<(reqwest::Client, reqwest::Client)> {
    let http = reqwest::Client::builder()
        .user_agent(DEFAULT_USER_AGENT)
        .timeout(Duration::from_secs(30))
        .cookie_provider(jar.clone())
        .redirect(Policy::limited(10))
        .build()?;
    let http_no_redirect = reqwest::Client::builder()
        .user_agent(DEFAULT_USER_AGENT)
        .timeout(Duration::from_secs(30))
        .cookie_provider(jar.clone())
        .redirect(Policy::none())
        .build()?;
    Ok((http, http_no_redirect))
}

fn value_truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|v| v != 0.0).unwrap_or(false),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(arr)) => !arr.is_empty(),
        Some(Value::Object(map)) => !map.is_empty(),
    }
}

fn value_to_u64(value: Option<&Value>) -> Option<u64> {
    match value? {
        Value::Number(n) => n
            .as_u64()
            .or_else(|| n.as_i64().filter(|v| *v >= 0).map(|v| v as u64))
            .or_else(|| n.as_f64().filter(|v| *v >= 0.0).map(|v| v as u64)),
        Value::String(s) => s.trim().parse::<u64>().ok(),
        _ => None,
    }
}

fn value_to_i64(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_u64().and_then(|v| i64::try_from(v).ok()))
            .or_else(|| n.as_f64().map(|v| v as i64)),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn value_to_f64(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn value_to_bool(value: Option<&Value>) -> Option<bool> {
    match value? {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => n.as_i64().map(|v| v != 0),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => Some(true),
            "0" | "false" | "no" | "off" | "" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

fn nonempty_string(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(s) => {
            if s.is_empty() {
                None
            } else {
                Some(s.clone())
            }
        }
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn ts_to_iso(ts: i64) -> Option<String> {
    if ts == 0 {
        return None;
    }
    Local
        .timestamp_opt(ts, 0)
        .single()
        .map(|dt| dt.to_rfc3339_opts(SecondsFormat::Secs, false))
}

fn join_url(base_url: &str, href: &str) -> String {
    if base_url.trim().is_empty() {
        return href.to_string();
    }
    if href.starts_with("http://") || href.starts_with("https://") {
        return href.to_string();
    }
    match Url::parse(base_url).and_then(|base| base.join(href)) {
        Ok(url) => url.to_string(),
        Err(_) => href.to_string(),
    }
}

fn path_basename(raw: &str) -> Option<String> {
    let normalized = raw.replace('\\', "/");
    normalized
        .rsplit('/')
        .next()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && s != "." && s != "..")
}

fn filename_from_headers_or_url(headers: &HeaderMap, url: &str) -> String {
    if let Some(cd) = headers.get("content-disposition").and_then(|v| v.to_str().ok()) {
        if let Ok(re) = Regex::new(r#"(?i)filename\*\s*=\s*(?:UTF-8''|utf-8'')([^;\r\n]+)"#) {
            if let Some(caps) = re.captures(cd) {
                let raw = caps[1].trim().trim_matches('"');
                let decoded = percent_decode_str(raw).decode_utf8_lossy().to_string();
                if let Some(name) = path_basename(&decoded) {
                    return name;
                }
            }
        }
        if let Ok(re) = Regex::new(r#"(?i)filename\s*=\s*(?:"([^"]*)"|([^;\r\n]*))"#) {
            if let Some(caps) = re.captures(cd) {
                let raw = caps
                    .get(1)
                    .or_else(|| caps.get(2))
                    .map(|m| m.as_str().trim())
                    .unwrap_or("");
                let decoded = percent_decode_str(raw).decode_utf8_lossy().to_string();
                if let Some(name) = path_basename(&decoded) {
                    return name;
                }
            }
        }
    }

    let path = Url::parse(url)
        .map(|u| u.path().to_string())
        .unwrap_or_else(|_| {
            url.split('#')
                .next()
                .unwrap_or(url)
                .split('?')
                .next()
                .unwrap_or(url)
                .to_string()
        });
    let raw_segment = path.rsplit('/').next().unwrap_or("").trim();
    let decoded = percent_decode_str(raw_segment)
        .decode_utf8_lossy()
        .to_string();
    let segment = decoded.trim();
    if !segment.is_empty() && segment != "pluginfile.php" && segment != "view.php" {
        if let Some(name) = path_basename(segment) {
            return name;
        }
    }
    "download.bin".to_string()
}

fn header_string(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    haystack.windows(needle.len()).any(|window| window == needle)
}

fn is_auth_error_code(code: &str) -> bool {
    matches!(
        code,
        "servicerequireslogin" | "invalidsesskey" | "requireloginerror"
    )
}

pub struct MoodleClient {
    config: AppConfig,
    base_url: String,
    auto_relogin: bool,
    persist_session: bool,
    http: reqwest::Client,
    http_no_redirect: reqwest::Client,
    jar: Arc<Jar>,
    session: Option<StoredSession>,
}

impl MoodleClient {
    pub fn new(
        base_url: Option<String>,
        auto_relogin: bool,
        persist_session: bool,
    ) -> Result<Self> {
        let config = config::load_config();
        let selected = base_url
            .filter(|u| !u.trim().is_empty())
            .map(|u| config::normalize_base_url(&u))
            .unwrap_or_else(|| config::normalize_base_url(&config.base_url));
        let jar = Arc::new(Jar::default());
        let (http, http_no_redirect) = build_clients(&jar)?;
        let mut client = Self {
            config,
            base_url: selected,
            auto_relogin,
            persist_session,
            http,
            http_no_redirect,
            jar,
            session: None,
        };
        client.load_existing_session();
        Ok(client)
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    fn load_existing_session(&mut self) {
        let Some(stored) = config::load_session() else {
            return;
        };
        if self.base_url.is_empty()
            || config::normalize_base_url(&stored.base_url) != self.base_url
        {
            return;
        }
        if let Ok(url) = Url::parse(&format!("{}/", self.base_url.trim_end_matches('/'))) {
            for (name, value) in &stored.cookies {
                self.jar
                    .add_cookie_str(&format!("{name}={value}; Path=/"), &url);
            }
        }
        self.session = Some(stored);
    }

    fn cookie_map(&self) -> BTreeMap<String, String> {
        let mut map = BTreeMap::new();
        if self.base_url.is_empty() {
            return map;
        }
        let Ok(url) = Url::parse(&format!("{}/", self.base_url.trim_end_matches('/'))) else {
            return map;
        };
        if let Some(header) = CookieStore::cookies(self.jar.as_ref(), &url) {
            if let Ok(text) = header.to_str() {
                for part in text.split(';') {
                    let part = part.trim();
                    if let Some((name, value)) = part.split_once('=') {
                        let name = name.trim();
                        if !name.is_empty() {
                            map.insert(name.to_string(), value.trim().to_string());
                        }
                    }
                }
            }
        }
        map
    }

    fn save_current_session(&mut self) {
        let cookies = self.cookie_map();
        if let Some(session) = self.session.as_mut() {
            session.cookies = cookies;
        }
        if !self.persist_session {
            return;
        }
        if let Some(session) = self.session.as_ref() {
            let _ = config::save_session(session);
        }
    }

    fn require_base_url(&self) -> Result<String> {
        if self.base_url.trim().is_empty() {
            return Err(MoodleError::Auth(
                "No Moodle URL configured. Run 'moodle auth login --url https://moodle.example.edu' or set MOODLE_URL."
                    .to_string(),
            ));
        }
        Ok(self.base_url.clone())
    }

    async fn public_site_name(&self) -> Option<String> {
        if self.base_url.trim().is_empty() {
            return None;
        }
        let url = format!(
            "{}/lib/ajax/service.php?sesskey=&info=tool_mobile_get_public_config",
            self.base_url.trim_end_matches('/')
        );
        let payload = json!([{
            "index": 0,
            "methodname": "tool_mobile_get_public_config",
            "args": {}
        }]);
        let response = self
            .http
            .post(&url)
            .timeout(Duration::from_secs(10))
            .json(&payload)
            .send()
            .await
            .ok()?;
        let data: Value = response.json().await.ok()?;
        let first = data.as_array()?.first()?;
        if value_truthy(first.get("error")) {
            return None;
        }
        first
            .get("data")
            .and_then(|d| d.get("sitename"))
            .and_then(Value::as_str)
            .map(str::to_string)
    }

    pub async fn login(
        &mut self,
        username: &str,
        password: &str,
        save_pw: bool,
    ) -> Result<UserInfo> {
        let base = self.require_base_url()?;
        let jar = Arc::new(Jar::default());
        let (http, http_no_redirect) = build_clients(&jar)?;
        self.jar = jar;
        self.http = http;
        self.http_no_redirect = http_no_redirect;
        self.session = None;

        let origin = base.trim_end_matches('/');
        let login_url = format!("{origin}/login/index.php");
        let get_resp = self
            .http
            .get(&login_url)
            .send()
            .await?
            .error_for_status()?;
        let get_text = get_resp.text().await?;
        let logintoken = extract_logintoken(&get_text);

        let mut form: Vec<(&str, &str)> = vec![
            ("anchor", ""),
            ("username", username),
            ("password", password),
        ];
        if let Some(token) = logintoken.as_deref() {
            form.push(("logintoken", token));
        }
        let post_resp = self
            .http
            .post(&login_url)
            .form(&form)
            .send()
            .await?
            .error_for_status()?;
        let final_url = post_resp.url().to_string();
        let mut html = post_resp.text().await?;

        if is_login_page(&html, &final_url) {
            let err = extract_login_error(&html)
                .unwrap_or_else(|| "Invalid username or password.".to_string());
            return Err(MoodleError::Auth(format!("Login failed: {err}")));
        }

        let mut cfg = extract_moodle_cfg(&html);
        let has_sesskey = cfg
            .get("sesskey")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty());
        if !has_sesskey {
            let my_url = format!("{origin}/my/");
            let my_resp = self
                .http
                .get(&my_url)
                .send()
                .await?
                .error_for_status()?;
            let my_final = my_resp.url().to_string();
            html = my_resp.text().await?;
            if is_login_page(&html, &my_final) {
                return Err(MoodleError::Auth(
                    "Login succeeded initially, but /my/ redirected back to login.".to_string(),
                ));
            }
            cfg = extract_moodle_cfg(&html);
        }

        let Some(sesskey) = cfg
            .get("sesskey")
            .and_then(Value::as_str)
            .map(str::to_string)
            .filter(|s| !s.is_empty())
        else {
            return Err(MoodleError::Auth(
                "Could not extract Moodle sesskey after login.".to_string(),
            ));
        };

        let user_id = value_to_u64(cfg.get("userId"));
        let fullname = extract_user_fullname(&html);
        let site_name = self.public_site_name().await;
        let cookies = self.cookie_map();
        let mut session = StoredSession {
            base_url: base.clone(),
            username: Some(username.to_string()),
            sesskey: Some(sesskey),
            user_id,
            fullname: fullname.clone(),
            site_name: site_name.clone(),
            cookies,
            updated_at: Utc::now().to_rfc3339(),
        };

        if self.persist_session {
            session.cookies = self.cookie_map();
            config::save_session(&session)?;
            self.config.base_url = base.clone();
            self.config.username = Some(username.to_string());
            self.config.save_password = save_pw || self.config.save_password;
            config::save_config(&self.config)?;
            if save_pw {
                config::save_password(password)?;
            }
        }

        self.session = Some(session);
        Ok(UserInfo {
            base_url: base,
            site_name,
            logged_in: true,
            user_id,
            username: Some(username.to_string()),
            fullname,
        })
    }

    async fn relogin_from_saved(&mut self) -> Result<bool> {
        if !self.auto_relogin {
            return Ok(false);
        }
        let username = self
            .session
            .as_ref()
            .and_then(|s| s.username.clone())
            .or_else(|| self.config.username.clone())
            .filter(|s| !s.trim().is_empty());
        let password = config::load_password();
        let (Some(username), Some(password)) = (username, password) else {
            return Ok(false);
        };
        self.login(&username, &password, false).await?;
        Ok(true)
    }

    async fn ensure_session(&mut self) -> Result<()> {
        self.require_base_url()?;
        let has_session = self
            .session
            .as_ref()
            .is_some_and(|s| s.sesskey.as_deref().is_some_and(|k| !k.is_empty()));
        let has_cookies = !self.cookie_map().is_empty();
        if has_session && has_cookies {
            return Ok(());
        }
        if self.relogin_from_saved().await? {
            return Ok(());
        }
        Err(MoodleError::Auth(
            "Not logged in. Run 'moodle auth login' or set MOODLE_USERNAME and MOODLE_PASSWORD."
                .to_string(),
        ))
    }

    async fn fetch_page(&mut self, path_or_url: &str) -> Result<(String, String)> {
        let mut retried = false;
        loop {
            self.ensure_session().await?;
            let url = if path_or_url.starts_with("http://")
                || path_or_url.starts_with("https://")
            {
                path_or_url.to_string()
            } else {
                format!(
                    "{}/{}",
                    self.base_url.trim_end_matches('/'),
                    path_or_url.trim_start_matches('/')
                )
            };
            let resp = self.http.get(&url).send().await?.error_for_status()?;
            let final_url = resp.url().to_string();
            let html = resp.text().await?;

            if is_login_page(&html, &final_url) {
                if !retried && self.relogin_from_saved().await? {
                    retried = true;
                    continue;
                }
                return Err(MoodleError::Auth(
                    "Moodle session expired. Run 'moodle auth login'.".to_string(),
                ));
            }

            let cfg = extract_moodle_cfg(&html);
            if let Some(new_sesskey) = cfg
                .get("sesskey")
                .and_then(Value::as_str)
                .map(str::to_string)
                .filter(|s| !s.is_empty())
            {
                let changed = self
                    .session
                    .as_ref()
                    .and_then(|s| s.sesskey.as_deref())
                    != Some(new_sesskey.as_str());
                if changed {
                    if let Some(session) = self.session.as_mut() {
                        session.sesskey = Some(new_sesskey);
                    }
                    self.save_current_session();
                }
            }
            return Ok((html, final_url));
        }
    }

    pub async fn ajax_call(
        &mut self,
        methodname: &str,
        args: Value,
    ) -> Result<Value> {
        let normalized_args = if args.is_null() {
            Value::Object(JsonMap::new())
        } else {
            args
        };
        let mut retried = false;
        loop {
            self.ensure_session().await?;
            let sesskey = self
                .session
                .as_ref()
                .and_then(|s| s.sesskey.clone())
                .unwrap_or_default();
            let url = format!(
                "{}/lib/ajax/service.php?sesskey={}&info={}",
                self.base_url.trim_end_matches('/'),
                sesskey,
                methodname
            );
            let payload = json!([{
                "index": 0,
                "methodname": methodname,
                "args": normalized_args
            }]);
            let resp = self
                .http
                .post(&url)
                .json(&payload)
                .send()
                .await?
                .error_for_status()?;
            let text = resp.text().await?;
            let body: Value = match serde_json::from_str(&text) {
                Ok(value) => value,
                Err(_) => {
                    if !retried && self.relogin_from_saved().await? {
                        retried = true;
                        continue;
                    }
                    return Err(MoodleError::Ajax {
                        code: "invalidresponse".to_string(),
                        message: format!(
                            "Non-JSON response from Moodle AJAX for {methodname}"
                        ),
                    });
                }
            };

            if let Some(err_value) = body.get("error") {
                if value_truthy(Some(err_value)) {
                    let code = body
                        .get("errorcode")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if is_auth_error_code(&code) {
                        if !retried && self.relogin_from_saved().await? {
                            retried = true;
                            continue;
                        }
                        return Err(MoodleError::Auth(format!(
                            "Moodle session expired ({code}). Run 'moodle auth login'."
                        )));
                    }
                    let message = body
                        .get("message")
                        .and_then(Value::as_str)
                        .or_else(|| err_value.as_str())
                        .unwrap_or("AJAX error")
                        .to_string();
                    return Err(MoodleError::Ajax { code, message });
                }
            }

            let Some(items) = body.as_array() else {
                return Err(MoodleError::Ajax {
                    code: "unexpectedresponse".to_string(),
                    message: format!(
                        "Unexpected AJAX response shape for {methodname}"
                    ),
                });
            };
            if items.is_empty() {
                return Err(MoodleError::Ajax {
                    code: "unexpectedresponse".to_string(),
                    message: format!(
                        "Unexpected AJAX response shape for {methodname}"
                    ),
                });
            }

            let item = &items[0];
            if value_truthy(item.get("error")) {
                let exception = item.get("exception");
                let code = exception
                    .and_then(|e| e.get("errorcode"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let message = exception
                    .and_then(|e| e.get("message"))
                    .and_then(Value::as_str)
                    .or_else(|| item.get("error").and_then(Value::as_str))
                    .unwrap_or("Unknown AJAX error")
                    .to_string();
                if is_auth_error_code(&code) {
                    if !retried && self.relogin_from_saved().await? {
                        retried = true;
                        continue;
                    }
                    return Err(MoodleError::Auth(format!(
                        "Moodle session expired ({code}). Run 'moodle auth login'."
                    )));
                }
                return Err(MoodleError::Ajax {
                    code,
                    message,
                });
            }

            return Ok(item.get("data").cloned().unwrap_or(Value::Null));
        }
    }

    pub async fn whoami(&mut self, verify: bool) -> Result<UserInfo> {
        if !verify {
            let Some(session) = self.session.as_ref() else {
                return Ok(UserInfo {
                    base_url: self.base_url.clone(),
                    ..UserInfo::default()
                });
            };
            let logged_in = session
                .sesskey
                .as_deref()
                .is_some_and(|k| !k.is_empty())
                && !session.cookies.is_empty();
            return Ok(UserInfo {
                base_url: self.base_url.clone(),
                site_name: session.site_name.clone(),
                logged_in,
                user_id: session.user_id,
                username: session.username.clone(),
                fullname: session.fullname.clone(),
            });
        }

        let (html, _) = self.fetch_page("/my/").await?;
        let cfg = extract_moodle_cfg(&html);
        let fullname = extract_user_fullname(&html)
            .or_else(|| self.session.as_ref().and_then(|s| s.fullname.clone()));
        let user_id = value_to_u64(cfg.get("userId"))
            .or_else(|| self.session.as_ref().and_then(|s| s.user_id));
        let needs_site = self
            .session
            .as_ref()
            .is_some_and(|s| s.site_name.is_none());
        let fetched_site = if needs_site {
            self.public_site_name().await
        } else {
            None
        };
        if let Some(session) = self.session.as_mut() {
            session.fullname = fullname.clone();
            session.user_id = user_id;
            if session.site_name.is_none() {
                session.site_name = fetched_site;
            }
        }
        self.save_current_session();
        let session = self.session.as_ref();
        Ok(UserInfo {
            base_url: self.base_url.clone(),
            site_name: session.and_then(|s| s.site_name.clone()),
            logged_in: true,
            user_id,
            username: session
                .and_then(|s| s.username.clone())
                .or_else(|| self.config.username.clone()),
            fullname,
        })
    }

    pub async fn list_courses(
        &mut self,
        classification: &str,
        sort: &str,
    ) -> Result<Vec<Course>> {
        let args = json!({
            "offset": 0,
            "limit": 0,
            "classification": classification,
            "sort": sort
        });
        match self
            .ajax_call(
                "core_course_get_enrolled_courses_by_timeline_classification",
                args,
            )
            .await
        {
            Ok(data) => {
                let raw_courses: &[Value] = data
                    .get("courses")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let mut courses = Vec::new();
                for c in raw_courses {
                    let Some(id) = value_to_u64(c.get("id")) else {
                        continue;
                    };
                    let fullname = c
                        .get("fullname")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let shortname = c
                        .get("shortname")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let category = c
                        .get("coursecategory")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .filter(|s| !s.is_empty());
                    let view_url = c
                        .get("viewurl")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| {
                            format!(
                                "{}/course/view.php?id={id}",
                                self.base_url.trim_end_matches('/')
                            )
                        });
                    let start_date =
                        value_to_i64(c.get("startdate")).and_then(ts_to_iso);
                    let end_date = value_to_i64(c.get("enddate")).and_then(ts_to_iso);
                    let progress = value_to_f64(c.get("progress"));
                    let is_favourite =
                        value_to_bool(c.get("isfavourite")).unwrap_or(false);
                    let hidden = value_to_bool(c.get("hidden")).unwrap_or(false);
                    courses.push(Course {
                        id,
                        fullname,
                        shortname,
                        category,
                        view_url,
                        start_date,
                        end_date,
                        progress,
                        is_favourite,
                        hidden,
                        classification: Some(classification.to_string()),
                    });
                }
                Ok(courses)
            }
            Err(MoodleError::Ajax { .. }) => {
                let (html, _) = self.fetch_page("/my/courses.php").await?;
                let mut raw = parse_courses_fallback_html(&html, &self.base_url);
                for course in &mut raw {
                    course.classification = Some(classification.to_string());
                }
                Ok(raw)
            }
            Err(other) => Err(other),
        }
    }

    pub async fn get_course(&mut self, course_id: u64) -> Result<CourseDetail> {
        let path = format!("/course/view.php?id={course_id}");
        let (html, _) = self.fetch_page(&path).await?;
        let html_course = parse_course_page(&html, course_id, &self.base_url);
        match self
            .ajax_call(
                "core_courseformat_get_state",
                json!({ "courseid": course_id }),
            )
            .await
        {
            Ok(state_val) => {
                let ajax_course = parse_courseformat_state(
                    &state_val,
                    course_id,
                    &html_course.fullname,
                    &self.base_url,
                );
                Ok(merge_course_details(ajax_course, html_course))
            }
            Err(_) => Ok(html_course),
        }
    }

    fn parse_calendar_event(&self, ev: &Value, now: i64) -> Option<DeadlineEvent> {
        let id = value_to_u64(ev.get("id"))?;
        let empty = Value::Object(JsonMap::new());
        let course = ev.get("course").unwrap_or(&empty);
        let action = ev.get("action").unwrap_or(&empty);

        let timesort = ev.get("timesort");
        let ts_raw = if value_truthy(timesort) {
            timesort
        } else {
            ev.get("timestart")
        };
        let ts_int = value_to_i64(ts_raw);

        let desc_raw = ev
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("");
        let desc = if desc_raw.trim().is_empty() {
            None
        } else {
            let md = html_to_markdown(desc_raw, &self.base_url);
            if md.is_empty() {
                None
            } else {
                Some(md)
            }
        };

        let mut cmid = value_to_u64(ev.get("instance"));
        let ev_url = ev
            .get("url")
            .and_then(Value::as_str)
            .map(str::to_string)
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                action
                    .get("url")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .filter(|s| !s.trim().is_empty())
            });
        if let Some(url) = &ev_url {
            if let Some(parsed) = Regex::new(r"[?&]id=(\d+)")
                .ok()
                .and_then(|re| re.captures(url))
                .and_then(|c| c[1].parse::<u64>().ok())
            {
                cmid = Some(parsed);
            }
        }

        let course_id = course
            .get("id")
            .filter(|v| value_truthy(Some(v)))
            .and_then(|v| value_to_u64(Some(v)));
        let course_name = nonempty_string(course.get("fullname"))
            .or_else(|| nonempty_string(course.get("shortname")));
        let modname = nonempty_string(ev.get("modulename"));
        let overdue = value_to_bool(ev.get("overdue")).unwrap_or(false)
            || ts_int.is_some_and(|ts| ts < now);
        let action_name = nonempty_string(action.get("name"));
        let action_url = nonempty_string(action.get("url"));

        Some(DeadlineEvent {
            id,
            name: ev
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            course_id,
            course_name,
            modname,
            cmid,
            due_at: ts_int.and_then(ts_to_iso),
            due_timestamp: ts_int,
            overdue,
            description: desc,
            url: ev_url,
            action_name,
            action_url,
        })
    }

    pub async fn get_deadlines(
        &mut self,
        days: i64,
        course_id: Option<u64>,
        limit: usize,
        include_overdue: bool,
    ) -> Result<Vec<DeadlineEvent>> {
        let now = Utc::now().timestamp();
        let timesort_from = if include_overdue {
            now - 14 * 86400
        } else {
            now
        };
        let timesort_to = now + days.max(1) * 86400;
        let mut events_by_id: HashMap<u64, DeadlineEvent> = HashMap::new();

        let action_args = json!({
            "timesortfrom": timesort_from,
            "timesortto": timesort_to,
            "limitnum": limit,
            "limittononsuspendedevents": true
        });
        match self
            .ajax_call("core_calendar_get_action_events_by_timesort", action_args)
            .await
        {
            Ok(data) => {
                if let Some(events) = data.get("events").and_then(Value::as_array) {
                    for ev in events {
                        if let Some(parsed) = self.parse_calendar_event(ev, now) {
                            events_by_id.insert(parsed.id, parsed);
                        }
                    }
                }
            }
            Err(MoodleError::Ajax { .. }) => {}
            Err(other) => return Err(other),
        }

        let mut upcoming_args = JsonMap::new();
        if let Some(cid) = course_id {
            upcoming_args.insert("courseid".to_string(), json!(cid));
        }
        match self
            .ajax_call(
                "core_calendar_get_calendar_upcoming_view",
                Value::Object(upcoming_args),
            )
            .await
        {
            Ok(data) => {
                if let Some(events) = data.get("events").and_then(Value::as_array) {
                    for ev in events {
                        let Some(parsed) = self.parse_calendar_event(ev, now) else {
                            continue;
                        };
                        if let Some(ts) = parsed.due_timestamp {
                            if ts > timesort_to {
                                continue;
                            }
                        }
                        events_by_id.entry(parsed.id).or_insert(parsed);
                    }
                }
            }
            Err(MoodleError::Ajax { .. }) => {}
            Err(other) => return Err(other),
        }

        let mut result: Vec<DeadlineEvent> = events_by_id.into_values().collect();
        if let Some(cid) = course_id {
            result.retain(|e| e.course_id == Some(cid));
        }
        result.sort_by_key(|e| (e.due_timestamp.unwrap_or(1_000_000_000_000), e.id));
        result.truncate(limit);
        Ok(result)
    }

    pub async fn get_assignment(&mut self, cmid: u64) -> Result<AssignmentDetail> {
        let path = format!("/mod/assign/view.php?id={cmid}");
        let (html, _) = self.fetch_page(&path).await?;
        Ok(parse_assignment_page(&html, cmid, &self.base_url))
    }

    pub async fn get_page(&mut self, cmid: u64) -> Result<PageDetail> {
        let path = format!("/mod/page/view.php?id={cmid}");
        let (html, _) = self.fetch_page(&path).await?;
        Ok(parse_page_module(&html, cmid, &self.base_url))
    }

    pub async fn get_folder(&mut self, cmid: u64) -> Result<FolderDetail> {
        let path = format!("/mod/folder/view.php?id={cmid}");
        let (html, _) = self.fetch_page(&path).await?;
        Ok(parse_folder_module(&html, cmid, &self.base_url))
    }

    pub async fn resolve_resource(
        &mut self,
        cmid: u64,
    ) -> Result<Option<FileAttachment>> {
        let mut retried = false;
        loop {
            self.ensure_session().await?;
            let url = format!(
                "{}/mod/resource/view.php?id={cmid}&redirect=1",
                self.base_url.trim_end_matches('/')
            );
            let resp = self.http_no_redirect.get(&url).send().await?;
            if resp.status().is_redirection() {
                let location = resp
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                let loc = join_url(&self.base_url, location);
                if loc.contains("/login/index.php") {
                    if !retried && self.relogin_from_saved().await? {
                        retried = true;
                        continue;
                    }
                    return Err(MoodleError::Auth(
                        "Moodle session expired. Run 'moodle auth login'.".to_string(),
                    ));
                }
                let fname = filename_from_headers_or_url(resp.headers(), &loc);
                return Ok(Some(FileAttachment {
                    name: fname,
                    url: loc,
                    mime_type: None,
                    size: None,
                    subfolder: None,
                }));
            }

            let resp = resp.error_for_status()?;
            let final_url = resp.url().to_string();
            let headers = resp.headers().clone();
            let html = resp.text().await?;
            if is_login_page(&html, &final_url) {
                if !retried && self.relogin_from_saved().await? {
                    retried = true;
                    continue;
                }
                return Err(MoodleError::Auth(
                    "Moodle session expired. Run 'moodle auth login'.".to_string(),
                ));
            }

            let content_type = header_string(&headers, "content-type").unwrap_or_default();
            if !content_type.to_ascii_lowercase().contains("text/html") {
                let fname = filename_from_headers_or_url(&headers, &final_url);
                let mime = content_type
                    .split(';')
                    .next()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                return Ok(Some(FileAttachment {
                    name: fname,
                    url: final_url,
                    mime_type: mime,
                    size: None,
                    subfolder: None,
                }));
            }

            let Some(file_url) = parse_resource_file_url(&html, &self.base_url) else {
                return Ok(None);
            };
            let empty_headers = HeaderMap::new();
            let fname = filename_from_headers_or_url(&empty_headers, &file_url);
            return Ok(Some(FileAttachment {
                name: fname,
                url: file_url,
                mime_type: None,
                size: None,
                subfolder: None,
            }));
        }
    }

    pub async fn resolve_url_module(&mut self, cmid: u64) -> Result<Option<String>> {
        let mut retried = false;
        loop {
            self.ensure_session().await?;
            let url = format!(
                "{}/mod/url/view.php?id={cmid}&redirect=1",
                self.base_url.trim_end_matches('/')
            );
            let resp = self.http_no_redirect.get(&url).send().await?;
            if resp.status().is_redirection() {
                let location = resp
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                let loc = join_url(&self.base_url, location);
                if loc.contains("/login/index.php") {
                    if !retried && self.relogin_from_saved().await? {
                        retried = true;
                        continue;
                    }
                    return Err(MoodleError::Auth(
                        "Moodle session expired. Run 'moodle auth login'.".to_string(),
                    ));
                }
                return Ok(Some(loc));
            }

            let resp = resp.error_for_status()?;
            let final_url = resp.url().to_string();
            let html = resp.text().await?;
            if is_login_page(&html, &final_url) {
                if !retried && self.relogin_from_saved().await? {
                    retried = true;
                    continue;
                }
                return Err(MoodleError::Auth(
                    "Moodle session expired. Run 'moodle auth login'.".to_string(),
                ));
            }
            return Ok(parse_url_module_target(&html, &self.base_url));
        }
    }

    pub async fn list_forums(&mut self, course_id: u64) -> Result<Vec<ForumSummary>> {
        let course = self.get_course(course_id).await?;
        let mut forums = Vec::new();
        for section in &course.sections {
            for module in &section.modules {
                if module.modname != "forum" {
                    continue;
                }
                let lower = module.name.to_lowercase();
                let is_announcements =
                    ANNOUNCEMENT_KEYWORDS.iter().any(|kw| lower.contains(kw));
                forums.push(ForumSummary {
                    cmid: module.cmid,
                    course_id: course.id,
                    course_name: Some(course.fullname.clone()),
                    name: module.name.clone(),
                    url: if module.url.trim().is_empty() {
                        format!(
                            "{}/mod/forum/view.php?id={}",
                            self.base_url.trim_end_matches('/'),
                            module.cmid
                        )
                    } else {
                        module.url.clone()
                    },
                    is_announcements,
                });
            }
        }
        Ok(forums)
    }

    pub async fn list_discussions(
        &mut self,
        forum_cmid: u64,
        course_id: Option<u64>,
        course_name: Option<String>,
        limit: usize,
    ) -> Result<Vec<ForumDiscussionSummary>> {
        let path = format!("/mod/forum/view.php?id={forum_cmid}");
        let (html, _) = self.fetch_page(&path).await?;
        let mut discussions = parse_forum_discussions(
            &html,
            Some(forum_cmid),
            course_id,
            course_name,
            &self.base_url,
        );
        discussions.truncate(limit);
        Ok(discussions)
    }

    pub async fn get_discussion(
        &mut self,
        discussion_id: u64,
    ) -> Result<ForumDiscussionDetail> {
        let path = format!("/mod/forum/discuss.php?d={discussion_id}");
        let (html, _) = self.fetch_page(&path).await?;
        Ok(parse_discussion_posts(
            &html,
            discussion_id,
            &self.base_url,
        ))
    }

    pub async fn get_announcements(
        &mut self,
        course_id: Option<u64>,
        limit: usize,
    ) -> Result<Vec<ForumDiscussionSummary>> {
        let course_ids: Vec<u64> = if let Some(cid) = course_id {
            vec![cid]
        } else {
            self.list_courses("inprogress", "fullname")
                .await?
                .into_iter()
                .map(|c| c.id)
                .collect()
        };

        let mut all_items: Vec<ForumDiscussionSummary> = Vec::new();
        for cid in course_ids {
            let Ok(forums) = self.list_forums(cid).await else {
                continue;
            };
            let ann_forums: Vec<ForumSummary> = {
                let filtered: Vec<ForumSummary> = forums
                    .iter()
                    .filter(|f| f.is_announcements)
                    .cloned()
                    .collect();
                if filtered.is_empty() {
                    forums.into_iter().take(1).collect()
                } else {
                    filtered
                }
            };
            for forum in ann_forums {
                if let Ok(items) = self
                    .list_discussions(
                        forum.cmid,
                        Some(forum.course_id),
                        forum.course_name.clone(),
                        limit,
                    )
                    .await
                {
                    all_items.extend(items);
                }
            }
        }
        all_items.sort_by(|a, b| b.id.cmp(&a.id));
        all_items.truncate(limit);
        Ok(all_items)
    }

    pub async fn head_file(&mut self, url: &str) -> RemoteFileMeta {
        if self.ensure_session().await.is_err() {
            return RemoteFileMeta::default();
        }
        let full_url = join_url(&self.base_url, url);
        let Ok(resp) = self.http.head(&full_url).send().await else {
            return RemoteFileMeta::default();
        };
        let final_url = resp.url().to_string();
        if resp.status().as_u16() >= 400 || final_url.contains("/login/index.php") {
            return RemoteFileMeta::default();
        }
        RemoteFileMeta {
            etag: header_string(resp.headers(), "etag"),
            last_modified: header_string(resp.headers(), "last-modified"),
            content_length: header_string(resp.headers(), "content-length"),
            content_type: header_string(resp.headers(), "content-type"),
        }
    }

    pub async fn download_file(
        &mut self,
        url: &str,
        dest: &Path,
    ) -> Result<(PathBuf, u64, RemoteFileMeta)> {
        let mut retried = false;
        loop {
            self.ensure_session().await?;
            let full_url = join_url(&self.base_url, url);
            let resp = self
                .http
                .get(&full_url)
                .send()
                .await?
                .error_for_status()?;
            let final_url = resp.url().to_string();
            let headers = resp.headers().clone();
            if final_url.contains("/login/index.php") {
                if !retried && self.relogin_from_saved().await? {
                    retried = true;
                    continue;
                }
                return Err(MoodleError::Auth(
                    "Moodle session expired during download. Run 'moodle auth login'."
                        .to_string(),
                ));
            }

            let content_type = header_string(&headers, "content-type").unwrap_or_default();
            let content_type_lower = content_type.to_ascii_lowercase();
            let target = if dest.is_dir() {
                let fname = filename_from_headers_or_url(&headers, &final_url);
                dest.join(fname)
            } else {
                dest.to_path_buf()
            };
            if let Some(parent) = target.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent)?;
                }
            }
            let Some(file_name) = target.file_name() else {
                return Err(MoodleError::Other(format!(
                    "Invalid download destination: {}",
                    target.display()
                )));
            };
            let mut tmp_name = file_name.to_os_string();
            tmp_name.push(".part");
            let tmp = target.with_file_name(tmp_name);

            let mut file = match std::fs::File::create(&tmp) {
                Ok(file) => file,
                Err(err) => return Err(MoodleError::Io(err)),
            };
            let mut stream = resp.bytes_stream();
            let mut written: u64 = 0;
            let mut first_chunk: Vec<u8> = Vec::new();
            let mut failed: Option<MoodleError> = None;
            while let Some(chunk) = stream.next().await {
                let bytes = match chunk {
                    Ok(bytes) => bytes,
                    Err(err) => {
                        failed = Some(MoodleError::Http(err));
                        break;
                    }
                };
                if first_chunk.len() < 4096 {
                    let take = (4096 - first_chunk.len()).min(bytes.len());
                    first_chunk.extend_from_slice(&bytes[..take]);
                }
                if let Err(err) = file.write_all(&bytes) {
                    failed = Some(MoodleError::Io(err));
                    break;
                }
                written += bytes.len() as u64;
            }
            if failed.is_none() {
                if let Err(err) = file.flush() {
                    failed = Some(MoodleError::Io(err));
                }
            }
            drop(file);
            drop(stream);
            if let Some(err) = failed {
                let _ = std::fs::remove_file(&tmp);
                return Err(err);
            }

            if content_type_lower.contains("text/html")
                && contains_subslice(&first_chunk, b"id=\"login\"")
                && contains_subslice(&first_chunk, b"name=\"password\"")
            {
                let _ = std::fs::remove_file(&tmp);
                if !retried && self.relogin_from_saved().await? {
                    retried = true;
                    continue;
                }
                return Err(MoodleError::Auth(
                    "Download returned Moodle login page. Run 'moodle auth login'."
                        .to_string(),
                ));
            }

            if let Err(err) = std::fs::rename(&tmp, &target) {
                let _ = std::fs::remove_file(&tmp);
                return Err(MoodleError::Io(err));
            }
            let meta = RemoteFileMeta {
                etag: header_string(&headers, "etag"),
                last_modified: header_string(&headers, "last-modified"),
                content_length: header_string(&headers, "content-length")
                    .filter(|s| !s.is_empty())
                    .or_else(|| Some(written.to_string())),
                content_type: header_string(&headers, "content-type"),
            };
            return Ok((target, written, meta));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::{SyncOptions, sync_course};
    use serde_json::json;
    use std::sync::Mutex as StdMutex;
    use wiremock::matchers::{method, path, path_regex};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    static ENV_LOCK: StdMutex<()> = StdMutex::new(());

    #[derive(Default)]
    struct FakeState {
        base_url: String,
        login_count: usize,
        file_downloads: usize,
        expire_next_ajax: bool,
    }

    fn configure_test_env(root: &Path) {
        unsafe {
            std::env::set_var("MOODLE_CLI_CONFIG_DIR", root.join("cfg"));
            std::env::remove_var("MOODLE_PASSWORD");
            std::env::remove_var("MOODLE_URL");
            std::env::remove_var("MOODLE_USERNAME");
        }
    }

    fn file_response(req: &Request) -> ResponseTemplate {
        let path = req.url.path();
        let filename = path.rsplit('/').next().unwrap_or("file.pdf");
        let data = format!("%PDF-1.4 fake pdf bytes for {path}").into_bytes();
        let etag = format!("\"etag-{filename}\"");
        let length = data.len().to_string();
        ResponseTemplate::new(200)
            .insert_header("content-type", "application/pdf")
            .insert_header("etag", etag.as_str())
            .insert_header("content-length", length.as_str())
            .set_body_bytes(data)
    }

    fn ajax_response(methodname: &str, base: &str) -> ResponseTemplate {
        match methodname {
            "core_course_get_enrolled_courses_by_timeline_classification" => {
                ResponseTemplate::new(200).set_body_json(json!([{
                    "error": false,
                    "data": {
                        "courses": [{
                            "id": 77,
                            "fullname": "Datenbanken (WS 26/27)",
                            "shortname": "DB-WS26",
                            "coursecategory": "Informatik",
                            "viewurl": format!("{base}/course/view.php?id=77"),
                            "progress": 40,
                            "isfavourite": true
                        }]
                    }
                }]))
            }
            "core_calendar_get_action_events_by_timesort" => {
                let due = Utc::now().timestamp() + 3 * 86400;
                ResponseTemplate::new(200).set_body_json(json!([{
                    "error": false,
                    "data": {
                        "events": [{
                            "id": 8801,
                            "name": "Übungsblatt 1 ist fällig",
                            "modulename": "assign",
                            "timesort": due,
                            "url": format!("{base}/mod/assign/view.php?id=503"),
                            "course": {"id": 77, "fullname": "Datenbanken (WS 26/27)"}
                        }]
                    }
                }]))
            }
            "core_calendar_get_calendar_upcoming_view" => {
                ResponseTemplate::new(200)
                    .set_body_json(json!([{"error": false, "data": {"events": []}}]))
            }
            "core_courseformat_get_state" => {
                let state = json!({
                    "section": [
                        {"id": 1, "number": 1, "title": "Woche 1", "cmlist": [502, 503, 504]}
                    ],
                    "cm": [
                        {
                            "id": 502, "name": "Folien 01", "module": "resource", "modname": "Datei",
                            "url": format!("{base}/mod/resource/view.php?id=502"),
                            "visible": true, "uservisible": true, "sectionid": 1, "sectionnumber": 1
                        },
                        {
                            "id": 503, "name": "Übungsblatt 1", "module": "assign", "modname": "Aufgabe",
                            "url": format!("{base}/mod/assign/view.php?id=503"),
                            "visible": true, "uservisible": true, "sectionid": 1, "sectionnumber": 1
                        },
                        {
                            "id": 504, "name": "Infos", "module": "page", "modname": "Seite",
                            "url": format!("{base}/mod/page/view.php?id=504"),
                            "visible": true, "uservisible": true, "sectionid": 1, "sectionnumber": 1
                        }
                    ]
                });
                let state_string = serde_json::to_string(&state).unwrap();
                ResponseTemplate::new(200).set_body_json(json!([{
                    "error": false,
                    "data": state_string
                }]))
            }
            _ => ResponseTemplate::new(200).set_body_json(json!([{
                "error": true,
                "exception": {"errorcode": "invalidrecord", "message": format!("Unknown method {methodname}")}
            }])),
        }
    }

    async fn spawn_fake_moodle() -> (MockServer, Arc<StdMutex<FakeState>>) {
        let server = MockServer::start().await;
        let state = Arc::new(StdMutex::new(FakeState {
            base_url: server.uri(),
            ..FakeState::default()
        }));

        Mock::given(method("GET"))
            .and(path("/login/index.php"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string(
                        r#"<form id="login"><input name="logintoken" value="tok_123"><input name="username"><input type="password" name="password"></form>"#,
                    )
                    .insert_header("set-cookie", "MoodleSession=init_cookie; Path=/"),
            )
            .mount(&server)
            .await;

        let login_state = state.clone();
        Mock::given(method("POST"))
            .and(path("/login/index.php"))
            .respond_with(move |req: &Request| {
                let body = String::from_utf8_lossy(&req.body);
                if !body.contains("password=secret") || !body.contains("logintoken=tok_123") {
                    return ResponseTemplate::new(200)
                        .set_body_string(
                            r#"<form id="login"><input name="password"><div class="loginerrors"><div class="alert">Invalid login</div></div></form>"#,
                        )
                        .insert_header("content-type", "text/html");
                }
                let mut st = login_state.lock().unwrap_or_else(|e| e.into_inner());
                st.login_count += 1;
                let count = st.login_count;
                let base = st.base_url.clone();
                drop(st);
                ResponseTemplate::new(303)
                    .insert_header("location", format!("{base}/my/").as_str())
                    .insert_header(
                        "set-cookie",
                        format!("MoodleSession=auth_cookie_{count}; Path=/").as_str(),
                    )
            })
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/my/"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"<script>M.cfg = {"sesskey":"SESS_OK","userId":42};</script><div class="usermenu"><img class="userpicture" title="Alice Example"></div>"#,
            ))
            .mount(&server)
            .await;

        let ajax_state = state.clone();
        Mock::given(method("POST"))
            .and(path("/lib/ajax/service.php"))
            .respond_with(move |req: &Request| {
                let info = req
                    .url
                    .query_pairs()
                    .find(|(k, _)| k == "info")
                    .map(|(_, v)| v.to_string())
                    .unwrap_or_default();
                if info == "tool_mobile_get_public_config" {
                    return ResponseTemplate::new(200).set_body_json(json!([{
                        "error": false,
                        "data": {"sitename": "Example University LMS"}
                    }]));
                }
                let payload: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
                let methodname = payload
                    .get(0)
                    .and_then(|item| item.get("methodname"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let mut st = ajax_state.lock().unwrap_or_else(|e| e.into_inner());
                if st.expire_next_ajax {
                    st.expire_next_ajax = false;
                    return ResponseTemplate::new(200).set_body_json(json!([{
                        "error": true,
                        "exception": {
                            "errorcode": "servicerequireslogin",
                            "message": "Session expired"
                        }
                    }]));
                }
                let base = st.base_url.clone();
                drop(st);
                ajax_response(&methodname, &base)
            })
            .mount(&server)
            .await;

        let state_base = state.clone();
        Mock::given(method("GET"))
            .and(path("/course/view.php"))
            .respond_with(move |_req: &Request| {
                let base = state_base
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .base_url
                    .clone();
                ResponseTemplate::new(200).set_body_string(format!(
                    r#"
                    <div class="page-header-headings"><h1>Datenbanken (WS 26/27)</h1></div>
                    <ul>
                      <li class="section course-section" data-sectionid="1" data-number="1">
                        <h3 class="sectionname">Woche 1</h3>
                        <ul>
                          <li id="module-502" class="activity resource modtype_resource" data-id="502">
                            <a class="aalink" href="{base}/mod/resource/view.php?id=502"><span class="instancename">Folien 01</span></a>
                          </li>
                          <li id="module-503" class="activity assign modtype_assign" data-id="503">
                            <a class="aalink" href="{base}/mod/assign/view.php?id=503"><span class="instancename">Übungsblatt 1</span></a>
                          </li>
                          <li id="module-504" class="activity page modtype_page" data-id="504">
                            <a class="aalink" href="{base}/mod/page/view.php?id=504"><span class="instancename">Infos</span></a>
                          </li>
                        </ul>
                      </li>
                    </ul>
                    "#
                ))
            })
            .mount(&server)
            .await;

        let resource_base = state.clone();
        Mock::given(method("GET"))
            .and(path("/mod/resource/view.php"))
            .respond_with(move |_req: &Request| {
                let base = resource_base
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .base_url
                    .clone();
                ResponseTemplate::new(303).insert_header(
                    "location",
                    format!("{base}/pluginfile.php/10/mod_resource/content/1/folien01.pdf")
                        .as_str(),
                )
            })
            .mount(&server)
            .await;

        let assign_base = state.clone();
        Mock::given(method("GET"))
            .and(path("/mod/assign/view.php"))
            .respond_with(move |_req: &Request| {
                let base = assign_base
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .base_url
                    .clone();
                ResponseTemplate::new(200).set_body_string(format!(
                    r#"
                    <div class="page-header-headings"><h1>Übungsblatt 1</h1></div>
                    <div role="main">
                      <div class="activity-description">
                        <p>Löse Aufgabe 1.</p>
                        <a href="{base}/pluginfile.php/10/mod_assign/intro/blatt1.pdf">blatt1.pdf</a>
                      </div>
                    </div>
                    "#
                ))
            })
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/mod/page/view.php"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"<div class="page-header-headings"><h1>Infos</h1></div><div role="main"><div class="box generalbox"><p>Raum 201</p></div></div>"#,
            ))
            .mount(&server)
            .await;

        let head_download_state = state.clone();
        Mock::given(method("GET"))
            .and(path_regex(r"^/pluginfile\.php/"))
            .respond_with(move |req: &Request| {
                head_download_state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .file_downloads += 1;
                file_response(req)
            })
            .mount(&server)
            .await;

        Mock::given(method("HEAD"))
            .and(path_regex(r"^/pluginfile\.php/"))
            .respond_with(|req: &Request| file_response(req))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/protected/login-guard.bin"))
            .respond_with(ResponseTemplate::new(200).set_body_raw(
                r#"<form id="login"><input name="password"><input name="username"></form>"#,
                "text/html; charset=utf-8",
            ))
            .mount(&server)
            .await;

        (server, state)
    }

    #[tokio::test]
    async fn wiremock_login_courses_deadlines_and_relogin() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempfile::tempdir().unwrap();
        configure_test_env(temp.path());
        let (server, state) = spawn_fake_moodle().await;
        let base = server.uri();

        let mut client = MoodleClient::new(Some(base.clone()), true, true).unwrap();
        assert_eq!(client.base_url(), base);

        let wrong = client.login("alice", "wrong", false).await;
        assert!(matches!(wrong, Err(MoodleError::Auth(_))), "expected auth error, got {wrong:?}");

        let info = client.login("alice", "secret", true).await.unwrap();
        assert!(info.logged_in);
        assert_eq!(info.fullname.as_deref(), Some("Alice Example"));
        assert_eq!(info.site_name.as_deref(), Some("Example University LMS"));
        assert_eq!(info.user_id, Some(42));
        assert_eq!(info.username.as_deref(), Some("alice"));

        let who = client.whoami(false).await.unwrap();
        assert!(who.logged_in);
        assert_eq!(who.fullname.as_deref(), Some("Alice Example"));

        let courses = client.list_courses("inprogress", "fullname").await.unwrap();
        assert_eq!(courses.len(), 1);
        assert_eq!(courses[0].id, 77);
        assert!(courses[0].is_favourite);
        assert_eq!(courses[0].progress, Some(40.0));
        assert_eq!(courses[0].classification.as_deref(), Some("inprogress"));

        state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .expire_next_ajax = true;
        let deadlines = client.get_deadlines(14, None, 50, true).await.unwrap();
        assert_eq!(
            state.lock().unwrap_or_else(|e| e.into_inner()).login_count,
            2
        );
        assert_eq!(deadlines.len(), 1);
        assert_eq!(deadlines[0].cmid, Some(503));
        assert_eq!(deadlines[0].course_id, Some(77));
        assert!(!deadlines[0].overdue);
        assert_eq!(deadlines[0].name, "Übungsblatt 1 ist fällig");

        let detail = client.get_course(77).await.unwrap();
        assert_eq!(detail.fullname, "Datenbanken (WS 26/27)");
        assert_eq!(detail.sections.len(), 1);
        assert_eq!(detail.sections[0].modules.len(), 3);
        assert_eq!(detail.sections[0].modules[0].cmid, 502);
    }

    #[tokio::test]
    async fn wiremock_incremental_sync_and_dry_run() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempfile::tempdir().unwrap();
        configure_test_env(temp.path());
        let (server, state) = spawn_fake_moodle().await;
        let base = server.uri();

        let mut client = MoodleClient::new(Some(base), true, true).unwrap();
        client.login("alice", "secret", false).await.unwrap();

        let courses_root = temp.path().join("courses");
        let dry = sync_course(
            &mut client,
            77,
            &courses_root,
            SyncOptions {
                dry_run: true,
                ..SyncOptions::default()
            },
        )
        .await
        .unwrap();
        assert!(dry.dry_run);
        assert_eq!(dry.downloaded, 0);
        assert_eq!(dry.written, 0);
        assert_eq!(dry.failed, 0);
        assert!(!courses_root.exists());
        assert_eq!(
            state.lock().unwrap_or_else(|e| e.into_inner()).file_downloads,
            0
        );

        let rep1 = sync_course(&mut client, 77, &courses_root, SyncOptions::default())
            .await
            .unwrap();
        assert_eq!(rep1.downloaded, 2);
        assert_eq!(rep1.written, 2);
        assert_eq!(rep1.failed, 0);
        assert_eq!(rep1.skipped, 0);
        assert_eq!(
            state.lock().unwrap_or_else(|e| e.into_inner()).file_downloads,
            2
        );

        let course_dir = PathBuf::from(&rep1.output_dir);
        let week_dir = course_dir.join("01-Woche 1");
        assert!(week_dir.join("folien01.pdf").exists());
        assert!(week_dir.join("Übungsblatt 1").join("assignment.md").exists());
        assert!(week_dir.join("Übungsblatt 1").join("blatt1.pdf").exists());
        assert!(week_dir.join("Infos.md").exists());
        assert!(course_dir.join(".moodle-sync.json").exists());

        let rep2 = sync_course(&mut client, 77, &courses_root, SyncOptions::default())
            .await
            .unwrap();
        assert_eq!(rep2.downloaded, 0);
        assert_eq!(rep2.written, 0);
        assert_eq!(rep2.skipped, 4);
        assert_eq!(rep2.failed, 0);
        assert_eq!(
            state.lock().unwrap_or_else(|e| e.into_inner()).file_downloads,
            2
        );
    }

    #[tokio::test]
    async fn wiremock_download_guard_rejects_login_html() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = tempfile::tempdir().unwrap();
        configure_test_env(temp.path());
        let (server, _state) = spawn_fake_moodle().await;
        let base = server.uri();

        let mut client = MoodleClient::new(Some(base.clone()), false, true).unwrap();
        client.login("alice", "secret", false).await.unwrap();

        let dest = temp.path().join("downloads").join("guard.bin");
        let result = client
            .download_file(&format!("{base}/protected/login-guard.bin"), &dest)
            .await;
        assert!(
            matches!(result, Err(MoodleError::Auth(_))),
            "expected login guard auth error, got {result:?}"
        );
        assert!(!dest.exists());
        assert!(!dest.with_file_name("guard.bin.part").exists());
    }
}
