//! Resilient HTML & Moodle 4.x (Boost / Boost Union) parsers.

use crate::models::{
    AssignmentDetail, Course, CourseDetail, CourseModule, CourseSection, FileAttachment,
    FolderDetail, ForumDiscussionDetail, ForumDiscussionSummary, ForumPost, PageDetail,
};
use percent_encoding::percent_decode_str;
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use serde_json::{Map, Number, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use url::Url;

fn sel(pattern: &str) -> Selector {
    Selector::parse(pattern).expect("valid css selector")
}

fn collapse_ws(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_ws = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !in_ws {
                out.push(' ');
                in_ws = true;
            }
        } else {
            out.push(ch);
            in_ws = false;
        }
    }
    out.trim().to_string()
}

fn collapse_space_runs(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_ws = false;
    for ch in text.chars() {
        if matches!(ch, ' ' | '\t' | '\r' | '\n') {
            if !in_ws {
                out.push(' ');
                in_ws = true;
            }
        } else {
            out.push(ch);
            in_ws = false;
        }
    }
    out
}

fn collapse_excess_newlines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut run = 0usize;
    for ch in text.chars() {
        if ch == '\n' {
            run += 1;
            if run <= 2 {
                out.push(ch);
            }
        } else {
            run = 0;
            out.push(ch);
        }
    }
    out
}

fn replace_double_newlines(text: &str, replacement: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut run = 0usize;
    for ch in text.chars() {
        if ch == '\n' {
            run += 1;
        } else {
            if run > 0 {
                if run >= 2 {
                    out.push_str(replacement);
                } else {
                    out.push('\n');
                }
                run = 0;
            }
            out.push(ch);
        }
    }
    if run >= 2 {
        out.push_str(replacement);
    } else if run == 1 {
        out.push('\n');
    }
    out
}

fn is_skip_element(el: ElementRef<'_>) -> bool {
    let name = el.value().name();
    if matches!(
        name,
        "script" | "style" | "noscript" | "svg" | "template"
    ) {
        return true;
    }
    let classes = el.attr("class").unwrap_or("");
    classes.split_whitespace().any(|c| {
        matches!(c, "accesshide" | "sr-only" | "visually-hidden")
    })
}

fn collect_text(el: ElementRef<'_>, out: &mut String) {
    for child in el.children() {
        match child.value() {
            Node::Text(t) => out.push_str(&t.text),
            Node::Element(_) => {
                if let Some(child_el) = ElementRef::wrap(child) {
                    if !is_skip_element(child_el) {
                        collect_text(child_el, out);
                    }
                }
            }
            _ => {}
        }
    }
}

fn element_text(el: ElementRef<'_>) -> String {
    if is_skip_element(el) {
        return String::new();
    }
    let mut out = String::new();
    collect_text(el, &mut out);
    out
}

fn clean_text(el: ElementRef<'_>) -> String {
    collapse_ws(&element_text(el))
}

fn is_comment_area_element(el: ElementRef<'_>) -> bool {
    let classes = el.attr("class").unwrap_or("");
    classes.split_whitespace().any(|c| {
        matches!(c, "comment-area" | "comment-ctrl" | "comment-list")
    })
}

fn collect_text_without_comment_areas(el: ElementRef<'_>, out: &mut String) {
    for child in el.children() {
        match child.value() {
            Node::Text(t) => out.push_str(&t.text),
            Node::Element(_) => {
                if let Some(child_el) = ElementRef::wrap(child) {
                    if !is_skip_element(child_el) && !is_comment_area_element(child_el) {
                        collect_text_without_comment_areas(child_el, out);
                    }
                }
            }
            _ => {}
        }
    }
}

fn clean_text_without_comment_areas(el: ElementRef<'_>) -> String {
    let mut out = String::new();
    if !is_skip_element(el) && !is_comment_area_element(el) {
        collect_text_without_comment_areas(el, &mut out);
    }
    collapse_ws(&out)
}

fn is_comment_template_noise(text: &str) -> bool {
    text.contains("___picture___")
        || text.contains("___name___")
        || text.contains("___time___")
        || text.contains("___content___")
        || text.contains("Kommentare anzeigen")
        || text.contains("Kommentar speichern")
        || text.contains("Show comments")
        || text.contains("Save comment")
}

fn text_node_lines(el: ElementRef<'_>, lines: &mut Vec<String>) {
    for child in el.children() {
        match child.value() {
            Node::Text(t) => {
                for line in t.text.split('\n') {
                    let cleaned = collapse_ws(line);
                    if !cleaned.is_empty() {
                        lines.push(cleaned);
                    }
                }
            }
            Node::Element(_) => {
                if let Some(child_el) = ElementRef::wrap(child) {
                    if !is_skip_element(child_el) {
                        text_node_lines(child_el, lines);
                    }
                }
            }
            _ => {}
        }
    }
}

fn element_text_lines(el: ElementRef<'_>) -> Vec<String> {
    let mut lines = Vec::new();
    if !is_skip_element(el) {
        text_node_lines(el, &mut lines);
    }
    lines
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

fn base_trimmed(base_url: &str) -> &str {
    base_url.trim_end_matches('/')
}

fn filename_from_url(url: &str, fallback: &str) -> String {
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
        segment.to_string()
    } else if fallback.trim().is_empty() {
        "file".to_string()
    } else {
        fallback.trim().to_string()
    }
}

fn first_clean_text(doc: &Html, selectors: &[&str]) -> Option<String> {
    for pattern in selectors {
        if let Ok(selector) = Selector::parse(pattern) {
            if let Some(el) = doc.select(&selector).next() {
                let text = clean_text(el);
                if !text.is_empty() {
                    return Some(text);
                }
            }
        }
    }
    None
}

pub fn extract_logintoken(html: &str) -> Option<String> {
    let doc = Html::parse_document(html);
    if let Some(el) = doc.select(&sel("input[name=\"logintoken\"]")).next() {
        if let Some(value) = el.attr("value") {
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    if let Ok(re) = Regex::new(r#"name=["']logintoken["'][^>]*value=["']([^"']+)["']"#) {
        if let Some(caps) = re.captures(html) {
            return Some(caps[1].to_string());
        }
    }
    if let Ok(re) = Regex::new(r#"value=["']([^"']+)["'][^>]*name=["']logintoken["']"#) {
        if let Some(caps) = re.captures(html) {
            return Some(caps[1].to_string());
        }
    }
    None
}

pub fn extract_login_error(html: &str) -> Option<String> {
    let doc = Html::parse_document(html);
    for pattern in [".loginerrors .alert", "#loginerrormessage", ".alert-danger"] {
        if let Some(el) = doc.select(&sel(pattern)).next() {
            let text = clean_text(el);
            if !text.is_empty() {
                return Some(text);
            }
        }
    }
    None
}

pub fn extract_moodle_cfg(html: &str) -> Map<String, Value> {
    let mut cfg = Map::new();
    if let Ok(re) = Regex::new(r"(?s)M\.cfg\s*=\s*(\{.*?\})\s*;") {
        if let Some(caps) = re.captures(html) {
            if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&caps[1]) {
                for (k, v) in map {
                    cfg.insert(k, v);
                }
            }
        }
    }

    let has_sesskey = cfg
        .get("sesskey")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.is_empty());
    if !has_sesskey {
        let extracted = Regex::new(r#""sesskey"\s*:\s*"([^"]+)""#)
            .ok()
            .and_then(|re| re.captures(html))
            .map(|c| c[1].to_string())
            .or_else(|| {
                Regex::new(r"logout\.php\?sesskey=([A-Za-z0-9]+)")
                    .ok()
                    .and_then(|re| re.captures(html))
                    .map(|c| c[1].to_string())
            });
        if let Some(sesskey) = extracted {
            cfg.insert("sesskey".to_string(), Value::String(sesskey));
        }
    }

    if !cfg.contains_key("userId") {
        if let Ok(re) = Regex::new(r#"data-userid=["'](\d+)["']"#) {
            if let Some(caps) = re.captures(html) {
                if let Ok(uid) = caps[1].parse::<u64>() {
                    cfg.insert("userId".to_string(), Value::Number(Number::from(uid)));
                }
            }
        }
    }

    if !cfg.contains_key("courseId") {
        if let Ok(re) = Regex::new(r#""courseId"\s*:\s*"?(\d+)"?"#) {
            if let Some(caps) = re.captures(html) {
                if let Ok(cid) = caps[1].parse::<u64>() {
                    cfg.insert("courseId".to_string(), Value::Number(Number::from(cid)));
                }
            }
        }
    }

    cfg
}

pub fn extract_user_fullname(html: &str) -> Option<String> {
    let doc = Html::parse_document(html);
    for pattern in [".usermenu .usertext", ".userbutton .usertext"] {
        if let Some(el) = doc.select(&sel(pattern)).next() {
            let text = clean_text(el);
            if text.chars().count() > 1 {
                return Some(text);
            }
        }
    }
    if let Some(el) = doc.select(&sel("#user-menu-toggle .userinitials")).next() {
        let attr_text = el
            .attr("title")
            .or_else(|| el.attr("aria-label"))
            .map(collapse_ws)
            .filter(|s| !s.is_empty());
        let text = attr_text.unwrap_or_else(|| clean_text(el));
        if text.chars().count() > 1 {
            return Some(text);
        }
    }
    if let Some(el) = doc.select(&sel(".page-header-headings h1")).next() {
        let text = clean_text(el);
        if text.chars().count() > 1 {
            return Some(text);
        }
    }
    if let Some(el) = doc
        .select(&sel(".usermenu img.userpicture"))
        .next()
        .or_else(|| doc.select(&sel("img.userpicture")).next())
    {
        for attr in ["title", "alt"] {
            if let Some(val) = el.attr(attr) {
                let cleaned = Regex::new(r"(?i)^(?:Picture of|Bild von)\s+")
                    .ok()
                    .map(|re| re.replace(val, "").to_string())
                    .unwrap_or_else(|| val.to_string());
                let cleaned = cleaned.trim().to_string();
                if !cleaned.is_empty() {
                    return Some(cleaned);
                }
            }
        }
    }
    None
}

pub fn is_login_page(html: &str, final_url: &str) -> bool {
    if final_url.contains("/login/index.php") {
        return true;
    }
    let doc = Html::parse_document(html);
    let has_form = doc.select(&sel("form#login")).next().is_some();
    let has_password = doc.select(&sel("input[name=\"password\"]")).next().is_some();
    has_form && has_password
}

fn render_children(el: ElementRef<'_>, base_url: &str, list_depth: usize) -> String {
    let mut out = String::new();
    for child in el.children() {
        match child.value() {
            Node::Text(t) => out.push_str(&collapse_space_runs(&t.text)),
            Node::Element(_) => {
                if let Some(child_el) = ElementRef::wrap(child) {
                    out.push_str(&render_element(child_el, base_url, list_depth));
                }
            }
            _ => {}
        }
    }
    out
}

fn render_element(el: ElementRef<'_>, base_url: &str, list_depth: usize) -> String {
    if is_skip_element(el) {
        return String::new();
    }
    let name = el.value().name().to_ascii_lowercase();
    match name.as_str() {
        "br" => "\n".to_string(),
        "hr" => "\n---\n".to_string(),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            let level = name[1..].parse::<usize>().unwrap_or(1);
            let inner = collapse_ws(&render_children(el, base_url, list_depth));
            if inner.is_empty() {
                String::new()
            } else {
                format!("\n{} {}\n\n", "#".repeat(level), inner)
            }
        }
        "strong" | "b" => {
            let inner = render_children(el, base_url, list_depth)
                .trim()
                .to_string();
            if inner.is_empty() {
                String::new()
            } else {
                format!("**{inner}**")
            }
        }
        "em" | "i" => {
            let inner = render_children(el, base_url, list_depth)
                .trim()
                .to_string();
            if inner.is_empty() {
                String::new()
            } else {
                format!("*{inner}*")
            }
        }
        "code" => {
            let inner: String = el.text().collect();
            if inner.is_empty() {
                String::new()
            } else {
                format!("`{inner}`")
            }
        }
        "pre" => {
            let inner = element_text(el);
            let inner = inner.trim_matches('\n');
            if inner.is_empty() {
                String::new()
            } else {
                format!("\n```\n{inner}\n```\n\n")
            }
        }
        "a" => {
            let inner = collapse_ws(&render_children(el, base_url, list_depth));
            let href = el.attr("href");
            let Some(href) = href else {
                return inner;
            };
            if href.is_empty() || href.starts_with('#') || href.starts_with("javascript:") {
                return inner;
            }
            let full_href = if base_url.is_empty() {
                href.to_string()
            } else {
                join_url(base_url, href)
            };
            if inner.is_empty() || inner == full_href {
                full_href
            } else {
                format!("[{inner}]({full_href})")
            }
        }
        "img" => {
            let alt = collapse_ws(el.attr("alt").unwrap_or(""));
            if alt.is_empty() {
                String::new()
            } else {
                format!("[image: {alt}]")
            }
        }
        "ul" | "ol" => {
            let ordered = name == "ol";
            let mut items = Vec::new();
            let indent = "  ".repeat(list_depth);
            let mut idx = 1usize;
            for child in el.children() {
                let Some(li) = ElementRef::wrap(child) else {
                    continue;
                };
                if li.value().name() != "li" {
                    continue;
                }
                let prefix = if ordered {
                    format!("{idx}. ")
                } else {
                    "- ".to_string()
                };
                let body = render_children(li, base_url, list_depth + 1)
                    .trim()
                    .to_string();
                if !body.is_empty() {
                    let body = replace_double_newlines(&body, &format!("\n{indent}  "));
                    items.push(format!("{indent}{prefix}{body}"));
                }
                idx += 1;
            }
            if items.is_empty() {
                String::new()
            } else {
                format!("\n{}\n\n", items.join("\n"))
            }
        }
        "blockquote" => {
            let inner = render_children(el, base_url, list_depth)
                .trim()
                .to_string();
            if inner.is_empty() {
                String::new()
            } else {
                let quoted = inner
                    .lines()
                    .map(|line| format!("> {line}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                format!("\n{quoted}\n\n")
            }
        }
        "table" => {
            let mut rows: Vec<Vec<String>> = Vec::new();
            for tr in el.select(&sel("tr")) {
                let cells: Vec<String> = tr
                    .select(&sel("th, td"))
                    .map(|cell| collapse_ws(&element_text(cell)))
                    .collect();
                if cells.iter().any(|c| !c.is_empty()) {
                    rows.push(cells);
                }
            }
            if rows.is_empty() {
                return String::new();
            }
            let col_count = rows.iter().map(Vec::len).max().unwrap_or(0);
            for row in &mut rows {
                row.resize(col_count, String::new());
            }
            let mut lines = Vec::new();
            lines.push(format!("| {} |", rows[0].join(" | ")));
            lines.push(format!(
                "| {} |",
                vec!["---"; col_count].join(" | ")
            ));
            for row in rows.iter().skip(1) {
                lines.push(format!("| {} |", row.join(" | ")));
            }
            format!("\n{}\n\n", lines.join("\n"))
        }
        "p" | "div" | "section" | "article" => {
            let inner = render_children(el, base_url, list_depth)
                .trim()
                .to_string();
            if inner.is_empty() {
                String::new()
            } else {
                format!("\n{inner}\n\n")
            }
        }
        _ => render_children(el, base_url, list_depth),
    }
}

pub fn html_to_markdown(html: &str, base_url: &str) -> String {
    if html.trim().is_empty() {
        return String::new();
    }
    let doc = Html::parse_document(html);
    let root = doc
        .select(&sel("body"))
        .next()
        .unwrap_or_else(|| doc.root_element());
    let raw = render_element(root, base_url, 0);
    let normalized = raw
        .split('\n')
        .map(|line| line.trim_end())
        .collect::<Vec<_>>()
        .join("\n");
    collapse_excess_newlines(&normalized).trim().to_string()
}

fn attachment_from_anchor(
    anchor: ElementRef<'_>,
    base_url: &str,
    seen: &mut HashSet<String>,
) -> Option<FileAttachment> {
    let href = anchor.attr("href")?;
    if !href.contains("pluginfile.php") {
        return None;
    }
    let full = join_url(base_url, href);
    let canon = full.split('#').next().unwrap_or(&full).to_string();
    if !seen.insert(canon.clone()) {
        return None;
    }
    let label = collapse_ws(&element_text(anchor));
    let fname = filename_from_url(&canon, if label.is_empty() { "file" } else { &label });
    Some(FileAttachment {
        name: fname,
        url: canon,
        mime_type: None,
        size: None,
        subfolder: None,
    })
}

fn pluginfile_links_from<'a>(
    anchors: impl Iterator<Item = ElementRef<'a>>,
    base_url: &str,
) -> Vec<FileAttachment> {
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    for a in anchors {
        if let Some(attachment) = attachment_from_anchor(a, base_url, &mut seen) {
            found.push(attachment);
        }
    }
    found
}

pub fn extract_pluginfile_links(html: &str, base_url: &str) -> Vec<FileAttachment> {
    let doc = Html::parse_document(html);
    pluginfile_links_from(doc.select(&sel("a[href]")), base_url)
}

fn pluginfile_links_in(el: ElementRef<'_>, base_url: &str) -> Vec<FileAttachment> {
    pluginfile_links_from(el.select(&sel("a[href]")), base_url)
}

fn extract_cmid_from_url(url: &str) -> Option<u64> {
    Regex::new(r"[?&]id=(\d+)")
        .ok()
        .and_then(|re| re.captures(url))
        .and_then(|c| c[1].parse::<u64>().ok())
}

fn extract_modname_from_url(url: &str) -> Option<String> {
    Regex::new(r"/mod/([a-z0-9_]+)/")
        .ok()
        .and_then(|re| re.captures(url))
        .map(|c| c[1].to_string())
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

fn str_field(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn normalized_state_value(value: &Value) -> Value {
    match value {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Value::Null;
            }
            match serde_json::from_str::<Value>(trimmed) {
                Ok(parsed) if parsed.is_string() => normalized_state_value(&parsed),
                Ok(parsed) => parsed,
                Err(_) => value.clone(),
            }
        }
        Value::Object(map) => {
            if map.contains_key("section") || map.contains_key("cm") {
                value.clone()
            } else if let Some(inner) = map.get("state") {
                normalized_state_value(inner)
            } else if let Some(inner) = map.get("data") {
                normalized_state_value(inner)
            } else {
                value.clone()
            }
        }
        _ => value.clone(),
    }
}

fn collect_values(value: Option<&Value>) -> Vec<&Value> {
    match value {
        Some(Value::Array(arr)) => arr.iter().collect(),
        Some(Value::Object(map)) => map.values().collect(),
        _ => Vec::new(),
    }
}

fn is_section_element(el: ElementRef<'_>) -> bool {
    if el.value().name() != "li" {
        return false;
    }
    let classes = el.attr("class").unwrap_or("");
    let mut has_section = false;
    let mut has_variant = false;
    for class in classes.split_whitespace() {
        if class == "section" {
            has_section = true;
        }
        if class == "course-section" || class == "main" {
            has_variant = true;
        }
    }
    has_section && has_variant
}

fn has_section_ancestor(el: ElementRef<'_>) -> bool {
    let mut current = el.parent();
    while let Some(parent) = current {
        if let Some(parent_el) = ElementRef::wrap(parent) {
            if is_section_element(parent_el) {
                return true;
            }
        }
        current = parent.parent();
    }
    false
}

pub fn parse_course_page(html: &str, course_id: u64, base_url: &str) -> CourseDetail {
    let doc = Html::parse_document(html);

    let mut fullname = first_clean_text(
        &doc,
        &[
            ".page-header-headings h1",
            "#page-header h1",
            "h1.h2",
            "title",
        ],
    )
    .unwrap_or_default();
    if let Ok(re) = Regex::new(r"(?i)^(?:Course:|Kurs:)\s*") {
        fullname = re.replace(&fullname, "").to_string();
    }
    fullname = fullname.trim().to_string();
    if fullname.is_empty() {
        fullname = format!("Course {course_id}");
    }

    let section_nodes: Vec<ElementRef<'_>> = doc
        .select(&sel("li.section.course-section, li.section.main"))
        .filter(|sec| !has_section_ancestor(*sec))
        .collect();

    let mut sections = Vec::new();
    for (idx, sec) in section_nodes.into_iter().enumerate() {
        let sec_id = sec
            .attr("data-sectionid")
            .or_else(|| sec.attr("data-id"))
            .and_then(|v| v.trim().parse::<u64>().ok());

        let sec_num = sec
            .attr("data-number")
            .or_else(|| sec.attr("data-section"))
            .and_then(|v| v.trim().parse::<u64>().ok())
            .or_else(|| {
                let id_attr = sec.attr("id").unwrap_or("");
                Regex::new(r"section-(\d+)")
                    .ok()
                    .and_then(|re| re.captures(id_attr))
                    .and_then(|c| c[1].parse::<u64>().ok())
            })
            .unwrap_or(idx as u64);

        let mut sec_name = String::new();
        for pattern in [
            ".sectionname",
            "h3.sectionname",
            "h2",
            "[data-for='section_title']",
        ] {
            if let Some(header) = sec.select(&sel(pattern)).next() {
                let text = clean_text(header);
                if !text.is_empty() {
                    sec_name = text;
                    break;
                }
            }
        }
        if sec_name.is_empty() {
            sec_name = format!("Section {sec_num}");
        }

        let summary_el = sec.select(&sel(".summary, .summarytext")).next();
        let summary = summary_el
            .map(|el| html_to_markdown(&el.inner_html(), base_url))
            .filter(|s| !s.is_empty());
        let sec_files = summary_el
            .map(|el| pluginfile_links_in(el, base_url))
            .unwrap_or_default();

        let mut modules = Vec::new();
        let mut seen_cmids = HashSet::new();
        for act in sec.select(&sel("li.activity")) {
            let mut cmid = act
                .attr("data-id")
                .and_then(|v| v.trim().parse::<u64>().ok());
            if cmid.is_none() {
                let id_attr = act.attr("id").unwrap_or("");
                cmid = Regex::new(r"module-(\d+)")
                    .ok()
                    .and_then(|re| re.captures(id_attr))
                    .and_then(|c| c[1].parse::<u64>().ok());
            }

            let classes: Vec<&str> = act
                .attr("class")
                .unwrap_or("")
                .split_whitespace()
                .collect();
            let mut modname = String::new();
            for class in &classes {
                if let Some(stripped) = class.strip_prefix("modtype_") {
                    modname = stripped.to_string();
                    break;
                }
            }

            let link_el = act
                .select(&sel("a.aalink, .activityname a, .activityinstance a"))
                .next();
            let mut mod_url = link_el
                .and_then(|el| el.attr("href"))
                .map(|href| join_url(base_url, href))
                .unwrap_or_default();

            if cmid.is_none() && !mod_url.is_empty() {
                cmid = extract_cmid_from_url(&mod_url);
            }
            if modname.is_empty() && !mod_url.is_empty() {
                modname = extract_modname_from_url(&mod_url).unwrap_or_else(|| "unknown".into());
            }
            if mod_url.is_empty() {
                mod_url = String::new();
            }

            let mut name = act
                .select(&sel(".instancename, .activityname a, a.aalink"))
                .next()
                .map(clean_text)
                .unwrap_or_default();

            let desc_el = act
                .select(&sel(".description, .contentafterlink, .activity-altcontent"))
                .next();
            let desc = desc_el
                .map(|el| html_to_markdown(&el.inner_html(), base_url))
                .filter(|s| !s.is_empty());
            let mod_files = pluginfile_links_in(act, base_url);

            if modname == "label" && name.is_empty() {
                name = desc
                    .as_deref()
                    .unwrap_or("Label")
                    .lines()
                    .next()
                    .unwrap_or("Label")
                    .chars()
                    .take(80)
                    .collect();
            }

            let Some(cmid) = cmid else {
                continue;
            };
            if !seen_cmids.insert(cmid) {
                continue;
            }

            let visible =
                !classes.contains(&"dimmed") && !classes.contains(&"hiddenactivity");
            let name = if name.is_empty() {
                format!("{modname} {cmid}")
            } else {
                name
            };
            let modname = if modname.is_empty() {
                "unknown".to_string()
            } else {
                modname
            };
            modules.push(CourseModule {
                cmid,
                name,
                modname,
                url: mod_url,
                description: desc,
                visible,
                files: mod_files,
            });
        }

        sections.push(CourseSection {
            id: sec_id,
            section_num: sec_num,
            name: sec_name,
            summary,
            modules,
            files: sec_files,
        });
    }

    CourseDetail {
        id: course_id,
        fullname,
        shortname: None,
        url: format!(
            "{}/course/view.php?id={}",
            base_trimmed(base_url),
            course_id
        ),
        sections,
    }
}

struct RawSection {
    id: Option<u64>,
    number: u64,
    title: String,
    cmlist: Vec<u64>,
    summary: Option<String>,
    original_index: usize,
}

struct RawCm {
    module: CourseModule,
    section_id: Option<u64>,
    section_number: Option<u64>,
}

pub fn parse_courseformat_state(
    state_val: &Value,
    course_id: u64,
    course_fullname: &str,
    base_url: &str,
) -> CourseDetail {
    let parsed = normalized_state_value(state_val);

    let mut fullname = course_fullname.trim().to_string();
    if fullname.is_empty() {
        if let Some(name) = parsed
            .get("course")
            .and_then(|c| c.get("fullname"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            fullname = name.to_string();
        } else {
            fullname = format!("Course {course_id}");
        }
    }

    let shortname = parsed
        .get("course")
        .and_then(|c| c.get("shortname"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let mut cm_map: HashMap<u64, RawCm> = HashMap::new();
    let mut cm_order: Vec<u64> = Vec::new();
    for cm in collect_values(parsed.get("cm")) {
        let Some(cmid) = value_to_u64(cm.get("id")) else {
            continue;
        };
        let module_field = str_field(cm, "module")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let modname_field = str_field(cm, "modname")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let url_raw = str_field(cm, "url")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let url_derived = url_raw
            .as_deref()
            .and_then(extract_modname_from_url);

        let canonical = module_field
            .or(url_derived)
            .or(modname_field)
            .unwrap_or_else(|| "unknown".to_string());

        let mut name = str_field(cm, "name")
            .map(|s| collapse_ws(&s))
            .unwrap_or_default();
        if name.is_empty() {
            name = format!("{canonical} {cmid}");
        }

        let url = match url_raw {
            Some(url) => join_url(base_url, &url),
            None if canonical != "unknown" => format!(
                "{}/mod/{}/view.php?id={}",
                base_trimmed(base_url),
                canonical,
                cmid
            ),
            None => String::new(),
        };

        let visible = value_to_bool(cm.get("visible")).unwrap_or(true)
            && value_to_bool(cm.get("uservisible")).unwrap_or(true);

        let module = CourseModule {
            cmid,
            name,
            modname: canonical,
            url,
            description: None,
            visible,
            files: Vec::new(),
        };

        cm_order.push(cmid);
        cm_map.insert(
            cmid,
            RawCm {
                module,
                section_id: value_to_u64(cm.get("sectionid")),
                section_number: value_to_u64(cm.get("sectionnumber")),
            },
        );
    }

    let mut raw_sections: Vec<RawSection> = Vec::new();
    for (idx, section) in collect_values(parsed.get("section")).into_iter().enumerate() {
        let id = value_to_u64(section.get("id"));
        let number = value_to_u64(section.get("number")).unwrap_or(idx as u64);
        let title = str_field(section, "title")
            .or_else(|| str_field(section, "name"))
            .map(|s| collapse_ws(&s))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("Section {number}"));
        let cmlist = section
            .get("cmlist")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| value_to_u64(Some(v)))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let summary = section
            .get("summary")
            .or_else(|| section.get("summarytext"))
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(|s| html_to_markdown(s, base_url))
            .filter(|s| !s.is_empty());

        raw_sections.push(RawSection {
            id,
            number,
            title,
            cmlist,
            summary,
            original_index: idx,
        });
    }
    raw_sections.sort_by_key(|s| (s.number, s.original_index));

    let mut sections = Vec::new();
    let mut placed: HashSet<u64> = HashSet::new();
    for raw in &raw_sections {
        let mut modules = Vec::new();
        for cmid in &raw.cmlist {
            if let Some(raw_cm) = cm_map.get(cmid) {
                if placed.insert(*cmid) {
                    modules.push(raw_cm.module.clone());
                }
            }
        }
        // Catch any modules missing from cmlist that explicitly belong to this section.
        for cmid in &cm_order {
            if placed.contains(cmid) {
                continue;
            }
            if let Some(raw_cm) = cm_map.get(cmid) {
                let same_id = raw.id.is_some() && raw_cm.section_id == raw.id;
                let same_number = raw_cm.section_number == Some(raw.number);
                if same_id || same_number {
                    placed.insert(*cmid);
                    modules.push(raw_cm.module.clone());
                }
            }
        }
        sections.push(CourseSection {
            id: raw.id,
            section_num: raw.number,
            name: raw.title.clone(),
            summary: raw.summary.clone(),
            modules,
            files: Vec::new(),
        });
    }

    CourseDetail {
        id: course_id,
        fullname,
        shortname,
        url: format!(
            "{}/course/view.php?id={}",
            base_trimmed(base_url),
            course_id
        ),
        sections,
    }
}

fn merge_files(base: &[FileAttachment], extra: &[FileAttachment]) -> Vec<FileAttachment> {
    let mut out = base.to_vec();
    let mut seen: HashSet<String> = out.iter().map(|f| f.url.clone()).collect();
    for file in extra {
        if seen.insert(file.url.clone()) {
            out.push(file.clone());
        }
    }
    out
}

pub fn merge_course_details(ajax_course: CourseDetail, html_course: CourseDetail) -> CourseDetail {
    let placeholder = format!("Course {}", ajax_course.id);
    let fullname = if !html_course.fullname.trim().is_empty() && html_course.fullname != placeholder
    {
        html_course.fullname.clone()
    } else if !ajax_course.fullname.trim().is_empty() {
        ajax_course.fullname.clone()
    } else if !html_course.fullname.trim().is_empty() {
        html_course.fullname.clone()
    } else {
        placeholder
    };

    let shortname = ajax_course.shortname.clone().or(html_course.shortname.clone());
    let url = if ajax_course.url.trim().is_empty() {
        html_course.url.clone()
    } else {
        ajax_course.url.clone()
    };

    if ajax_course.sections.is_empty() {
        return CourseDetail {
            id: ajax_course.id,
            fullname,
            shortname,
            url,
            sections: html_course.sections,
        };
    }

    let sections = ajax_course
        .sections
        .into_iter()
        .map(|sec| {
            let html_sec = html_course
                .sections
                .iter()
                .find(|h| h.section_num == sec.section_num)
                .or_else(|| {
                    sec.id.and_then(|id| {
                        html_course.sections.iter().find(|h| h.id == Some(id))
                    })
                });
            let Some(html_sec) = html_sec else {
                return sec;
            };

            let fallback_name = format!("Section {}", sec.section_num);
            let name = if sec.name.trim().is_empty() || sec.name == fallback_name {
                if !html_sec.name.trim().is_empty() {
                    html_sec.name.clone()
                } else {
                    sec.name
                }
            } else {
                sec.name
            };

            let summary = if sec
                .summary
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
            {
                html_sec.summary.clone()
            } else {
                sec.summary
            };

            let files = merge_files(&sec.files, &html_sec.files);

            let modules = sec
                .modules
                .into_iter()
                .map(|module| {
                    let Some(html_mod) =
                        html_sec.modules.iter().find(|hm| hm.cmid == module.cmid)
                    else {
                        return module;
                    };
                    let default_name = format!("{} {}", module.modname, module.cmid);
                    let name = if module.name.trim().is_empty() || module.name == default_name {
                        if !html_mod.name.trim().is_empty() {
                            html_mod.name.clone()
                        } else {
                            module.name
                        }
                    } else {
                        module.name
                    };
                    let modname = if module.modname.trim().is_empty()
                        || module.modname == "unknown"
                    {
                        if !html_mod.modname.trim().is_empty() {
                            html_mod.modname.clone()
                        } else {
                            module.modname
                        }
                    } else {
                        module.modname
                    };
                    let url = if module.url.trim().is_empty() {
                        html_mod.url.clone()
                    } else {
                        module.url
                    };
                    let description = if module
                        .description
                        .as_deref()
                        .map(str::trim)
                        .unwrap_or("")
                        .is_empty()
                    {
                        html_mod.description.clone()
                    } else {
                        module.description
                    };
                    let files = merge_files(&module.files, &html_mod.files);
                    CourseModule {
                        cmid: module.cmid,
                        name,
                        modname,
                        url,
                        description,
                        visible: module.visible,
                        files,
                    }
                })
                .collect();

            CourseSection {
                id: sec.id,
                section_num: sec.section_num,
                name,
                summary,
                modules,
                files,
            }
        })
        .collect();

    CourseDetail {
        id: ajax_course.id,
        fullname,
        shortname,
        url,
        sections,
    }
}

pub fn parse_assignment_page(html: &str, cmid: u64, base_url: &str) -> AssignmentDetail {
    let doc = Html::parse_document(html);
    let cfg = extract_moodle_cfg(html);
    let course_id = value_to_u64(cfg.get("courseId"));

    let title = first_clean_text(
        &doc,
        &[".page-header-headings h1", "[role='main'] h2", "h1"],
    )
    .unwrap_or_else(|| format!("Assignment {cmid}"));

    let description = doc
        .select(&sel(".activity-description, #intro, .assignintro"))
        .next()
        .map(|el| html_to_markdown(&el.inner_html(), base_url))
        .unwrap_or_default();

    let mut status_rows: BTreeMap<String, String> = BTreeMap::new();
    for date_row in doc.select(&sel(
        ".activity-dates div, [data-region='activity-dates'] div",
    )) {
        let text = clean_text(date_row);
        if let Some((key, value)) = text.split_once(':') {
            let key = key.trim();
            if !key.is_empty() {
                status_rows.insert(key.to_string(), value.trim().to_string());
            }
        }
    }

    for table in doc.select(&sel(".submissionstatustable table, table.generaltable")) {
        for tr in table.select(&sel("tr")) {
            let th = tr.select(&sel("th")).next();
            let td = tr.select(&sel("td")).next();
            if let (Some(th), Some(td)) = (th, td) {
                let key = clean_text_without_comment_areas(th);
                let value = clean_text_without_comment_areas(td);
                if key.is_empty() {
                    continue;
                }
                if is_comment_template_noise(&key) || is_comment_template_noise(&value) {
                    continue;
                }
                let lower_key = key.to_lowercase();
                if value.is_empty()
                    && (lower_key.contains("comment") || lower_key.contains("kommentar"))
                {
                    continue;
                }
                status_rows.insert(key, value);
            }
        }
    }
    status_rows
        .retain(|key, value| !is_comment_template_noise(key) && !is_comment_template_noise(value));

    let pick = |keywords: &[&str]| -> Option<String> {
        for (key, value) in &status_rows {
            let lower = key.to_lowercase();
            if keywords.iter().any(|kw| lower.contains(kw)) {
                return Some(value.clone());
            }
        }
        None
    };

    let mut attachments = Vec::new();
    let mut seen_attachment_urls = HashSet::new();
    let containers = [
        ".activity-description",
        "#intro",
        ".assignintro",
        ".fileuploadsubmission",
        "[role='main']",
    ];
    for container_selector in containers {
        for container in doc.select(&sel(container_selector)) {
            for anchor in container.select(&sel("a[href]")) {
                if let Some(attachment) =
                    attachment_from_anchor(anchor, base_url, &mut seen_attachment_urls)
                {
                    attachments.push(attachment);
                }
            }
        }
    }
    if attachments.is_empty() {
        for anchor in doc.select(&sel("a[href]")) {
            if let Some(attachment) =
                attachment_from_anchor(anchor, base_url, &mut seen_attachment_urls)
            {
                attachments.push(attachment);
            }
        }
    }

    AssignmentDetail {
        cmid,
        course_id,
        title,
        url: format!(
            "{}/mod/assign/view.php?id={}",
            base_trimmed(base_url),
            cmid
        ),
        description,
        submission_status: pick(&["submission status", "abgabestatus"]),
        grading_status: pick(&["grading status", "bewertungsstatus"]),
        due_date: pick(&["due", "fällig"]),
        time_remaining: pick(&["time remaining", "verbleibende zeit"]),
        last_modified: pick(&["last modified", "zuletzt geändert"]),
        status_rows,
        attachments,
    }
}

pub fn parse_page_module(html: &str, cmid: u64, base_url: &str) -> PageDetail {
    let doc = Html::parse_document(html);
    let title = first_clean_text(
        &doc,
        &[".page-header-headings h1", "[role='main'] h2", "h1"],
    )
    .unwrap_or_else(|| format!("Page {cmid}"));

    let content_el = doc
        .select(&sel("[role='main'] .box.generalbox"))
        .next()
        .or_else(|| doc.select(&sel("[role='main'] .no-overflow")).next())
        .or_else(|| doc.select(&sel("[role='main']")).next());
    let content_markdown = content_el
        .map(|el| html_to_markdown(&el.inner_html(), base_url))
        .unwrap_or_default();
    let attachments = if let Some(content) = content_el {
        pluginfile_links_in(content, base_url)
    } else {
        pluginfile_links_from(doc.select(&sel("a[href]")), base_url)
    };

    PageDetail {
        cmid,
        title,
        url: format!("{}/mod/page/view.php?id={}", base_trimmed(base_url), cmid),
        content_markdown,
        attachments,
    }
}

fn walk_folder_list(
    ul: ElementRef<'_>,
    prefix: &mut Vec<String>,
    files: &mut Vec<FileAttachment>,
    seen: &mut HashSet<String>,
    base_url: &str,
) {
    let children: Vec<ElementRef<'_>> = ul
        .children()
        .filter_map(ElementRef::wrap)
        .filter(|el| el.value().name() == "li")
        .collect();
    for li in children {
        let sub_ul = li
            .children()
            .filter_map(ElementRef::wrap)
            .find(|el| el.value().name() == "ul");
        if let Some(sub_ul) = sub_ul {
            let folder_name = li
                .select(&sel(".fp-filename"))
                .next()
                .map(clean_text)
                .unwrap_or_default();
            let pushed = !folder_name.is_empty();
            if pushed {
                prefix.push(folder_name);
            }
            walk_folder_list(sub_ul, prefix, files, seen, base_url);
            if pushed {
                prefix.pop();
            }
        } else if let Some(anchor) = li.select(&sel("a[href]")).next() {
            if let Some(href) = anchor.attr("href") {
                if href.contains("pluginfile.php") {
                    let full = join_url(base_url, href);
                    let canon = full.split('#').next().unwrap_or(&full).to_string();
                    if seen.insert(canon.clone()) {
                        let name = li
                            .select(&sel(".fp-filename"))
                            .next()
                            .map(clean_text)
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| filename_from_url(&canon, "file"));
                        let sub_parts = if prefix.len() > 1 {
                            &prefix[1..]
                        } else {
                            &[][..]
                        };
                        let subfolder = if sub_parts.is_empty() {
                            None
                        } else {
                            Some(sub_parts.join("/"))
                        };
                        files.push(FileAttachment {
                            name,
                            url: canon,
                            mime_type: None,
                            size: None,
                            subfolder,
                        });
                    }
                }
            }
        }
    }
}

pub fn parse_folder_module(html: &str, cmid: u64, base_url: &str) -> FolderDetail {
    let doc = Html::parse_document(html);
    let title = first_clean_text(
        &doc,
        &[".page-header-headings h1", "[role='main'] h2", "h1"],
    )
    .unwrap_or_else(|| format!("Folder {cmid}"));

    let description = doc
        .select(&sel(".activity-description, #intro"))
        .next()
        .map(|el| html_to_markdown(&el.inner_html(), base_url))
        .filter(|s| !s.is_empty());

    let mut files = Vec::new();
    let mut seen_urls = HashSet::new();
    let tree = doc.select(&sel(".foldertree, #folder_tree0")).next();
    if let Some(tree) = tree {
        if let Some(top_ul) = tree.select(&sel("ul")).next() {
            let mut prefix = Vec::new();
            walk_folder_list(top_ul, &mut prefix, &mut files, &mut seen_urls, base_url);
        }
    }

    if files.is_empty() {
        files = if let Some(main) = doc.select(&sel("[role='main']")).next() {
            pluginfile_links_in(main, base_url)
        } else {
            pluginfile_links_from(doc.select(&sel("a[href]")), base_url)
        };
    }

    let mut download_zip_url = None;
    for form in doc.select(&sel("form[action]")) {
        if let Some(action) = form.attr("action") {
            if action.contains("download_folder.php") {
                download_zip_url = Some(format!(
                    "{}?id={cmid}",
                    join_url(base_url, action)
                ));
                break;
            }
        }
    }

    FolderDetail {
        cmid,
        title,
        url: format!(
            "{}/mod/folder/view.php?id={}",
            base_trimmed(base_url),
            cmid
        ),
        description,
        files,
        download_zip_url,
    }
}

pub fn parse_resource_file_url(html: &str, base_url: &str) -> Option<String> {
    let doc = Html::parse_document(html);
    let candidates: [(&str, &str); 6] = [
        (".resourceworkaround a[href]", "href"),
        (".resourcelinkdetails a[href]", "href"),
        ("#resourceobject[data]", "data"),
        ("object[data*='pluginfile.php']", "data"),
        ("iframe[src*='pluginfile.php']", "src"),
        ("a[href*='pluginfile.php']", "href"),
    ];
    for (pattern, attr) in candidates {
        if let Some(el) = doc.select(&sel(pattern)).next() {
            if let Some(value) = el.attr(attr) {
                if !value.trim().is_empty() {
                    return Some(join_url(base_url, value));
                }
            }
        }
    }
    None
}

pub fn parse_url_module_target(html: &str, base_url: &str) -> Option<String> {
    let doc = Html::parse_document(html);
    for pattern in [".urlworkaround a[href]", "[role='main'] .urlworkaround a[href]"] {
        if let Some(el) = doc.select(&sel(pattern)).next() {
            if let Some(href) = el.attr("href") {
                if !href.trim().is_empty() {
                    return Some(join_url(base_url, href));
                }
            }
        }
    }
    None
}

pub fn parse_forum_discussions(
    html: &str,
    forum_cmid: Option<u64>,
    course_id: Option<u64>,
    course_name: Option<String>,
    base_url: &str,
) -> Vec<ForumDiscussionSummary> {
    let doc = Html::parse_document(html);
    let mut discussions = Vec::new();
    let mut seen_ids: HashSet<u64> = HashSet::new();

    for tr in doc.select(&sel("tr.discussion, table.discussion-list tbody tr")) {
        let Some(link) = tr.select(&sel("a[href*='discuss.php?d=']")).next() else {
            continue;
        };
        let Some(href_attr) = link.attr("href") else {
            continue;
        };
        let href = join_url(base_url, href_attr);
        let Some(did) = Regex::new(r"[?&]d=(\d+)")
            .ok()
            .and_then(|re| re.captures(&href))
            .and_then(|c| c[1].parse::<u64>().ok())
        else {
            continue;
        };
        if !seen_ids.insert(did) {
            continue;
        }

        let subject = link
            .attr("title")
            .map(collapse_ws)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| clean_text(link));
        let tr_classes: Vec<&str> = tr
            .attr("class")
            .unwrap_or("")
            .split_whitespace()
            .collect();
        let pinned = tr_classes.contains(&"pinned")
            || tr
                .select(&sel(".icon[title*='Pin'], .fa-map-pin"))
                .next()
                .is_some();

        let author = tr
            .select(&sel(".author-info .text-truncate, td.author .author-info, td.author"))
            .next()
            .and_then(|el| element_text_lines(el).into_iter().next());

        let times: Vec<String> = tr
            .select(&sel("time"))
            .map(clean_text)
            .filter(|t| !t.is_empty())
            .collect();
        let created = times.first().cloned();
        let last_post = if times.len() > 1 {
            times.last().cloned()
        } else {
            created.clone()
        };

        let replies = tr
            .select(&sel("td.replies, [data-region='replies-count']"))
            .next()
            .and_then(|el| {
                let text = element_text(el);
                Regex::new(r"(\d+)")
                    .ok()
                    .and_then(|re| re.captures(&text))
                    .and_then(|c| c[1].parse::<u64>().ok())
            });

        discussions.push(ForumDiscussionSummary {
            id: did,
            forum_cmid,
            course_id,
            course_name: course_name.clone(),
            subject,
            author,
            created,
            last_post,
            replies,
            pinned,
            url: href,
        });
    }

    if discussions.is_empty() {
        for link in doc.select(&sel("a[href*='discuss.php?d=']")) {
            let Some(href_attr) = link.attr("href") else {
                continue;
            };
            let href = join_url(base_url, href_attr);
            let Some(did) = Regex::new(r"[?&]d=(\d+)")
                .ok()
                .and_then(|re| re.captures(&href))
                .and_then(|c| c[1].parse::<u64>().ok())
            else {
                continue;
            };
            if !seen_ids.insert(did) {
                continue;
            }
            let subject = clean_text(link);
            let lower = subject.to_lowercase();
            if subject.is_empty()
                || matches!(
                    lower.as_str(),
                    "discuss this topic" | "dieses thema diskutieren" | "permalink"
                )
            {
                continue;
            }
            discussions.push(ForumDiscussionSummary {
                id: did,
                forum_cmid,
                course_id,
                course_name: course_name.clone(),
                subject,
                author: None,
                created: None,
                last_post: None,
                replies: None,
                pinned: false,
                url: href,
            });
        }
    }

    discussions
}

pub fn parse_discussion_posts(
    html: &str,
    discussion_id: u64,
    base_url: &str,
) -> ForumDiscussionDetail {
    let doc = Html::parse_document(html);
    let mut subject = first_clean_text(
        &doc,
        &[".discussionname", ".page-header-headings h1", "[role='main'] h3"],
    )
    .unwrap_or_default();

    let mut posts = Vec::new();
    for article in doc.select(&sel("article.forum-post-container, div.forumpost")) {
        let post_id = article
            .attr("data-post-id")
            .and_then(|v| v.trim().parse::<u64>().ok());

        let post_subject = article
            .select(&sel(
                "[data-region-content='forum-post-core-subject'], h3.h6, .subject",
            ))
            .next()
            .map(clean_text)
            .unwrap_or_default();

        let author = [
            "header address a",
            ".author a",
            ".mb-3 a[href*='user/view.php']",
        ]
        .into_iter()
        .find_map(|pattern| {
            article
                .select(&sel(pattern))
                .next()
                .map(clean_text)
                .filter(|s| !s.is_empty())
        });

        let created = article
            .select(&sel("header time, time"))
            .next()
            .map(clean_text)
            .filter(|s| !s.is_empty());

        let body_markdown = article
            .select(&sel(".post-content-container, .posting, .content .posting"))
            .next()
            .map(|el| html_to_markdown(&el.inner_html(), base_url))
            .unwrap_or_default();
        let attachments = pluginfile_links_in(article, base_url);

        posts.push(ForumPost {
            id: post_id,
            subject: post_subject,
            author,
            created,
            body_markdown,
            attachments,
        });
    }

    if subject.is_empty() && !posts.is_empty() {
        let first = posts[0].subject.trim().to_string();
        if !first.is_empty() {
            subject = first;
        }
    }
    if subject.is_empty() {
        subject = format!("Discussion {discussion_id}");
    }

    ForumDiscussionDetail {
        id: discussion_id,
        subject,
        url: format!(
            "{}/mod/forum/discuss.php?d={}",
            base_trimmed(base_url),
            discussion_id
        ),
        posts,
    }
}

pub fn parse_courses_fallback_html(html: &str, base_url: &str) -> Vec<Course> {
    let doc = Html::parse_document(html);
    let mut seen = HashSet::new();
    let mut courses = Vec::new();
    for anchor in doc.select(&sel("a[href*='/course/view.php?id=']")) {
        let Some(href_attr) = anchor.attr("href") else {
            continue;
        };
        let href = join_url(base_url, href_attr);
        let Some(cid) = Regex::new(r"[?&]id=(\d+)")
            .ok()
            .and_then(|re| re.captures(&href))
            .and_then(|c| c[1].parse::<u64>().ok())
        else {
            continue;
        };
        if cid == 1 || !seen.insert(cid) {
            continue;
        }
        let name = clean_text(anchor);
        if name.is_empty() {
            continue;
        }
        courses.push(Course {
            id: cid,
            fullname: name,
            shortname: String::new(),
            category: None,
            view_url: href,
            start_date: None,
            end_date: None,
            progress: None,
            is_favourite: false,
            hidden: false,
            classification: None,
        });
    }
    courses
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const BASE: &str = "https://moodle.example.edu";

    #[test]
    fn test_login_and_cfg_extraction() {
        let login_html = r#"
        <form id="login" method="post">
          <input type="hidden" name="logintoken" value="abc123TOKEN">
          <input name="username"><input type="password" name="password">
        </form>
        <div class="loginerrors"><div class="alert alert-danger">Invalid login, please try again</div></div>
        "#;
        assert_eq!(extract_logintoken(login_html).as_deref(), Some("abc123TOKEN"));
        assert_eq!(
            extract_login_error(login_html).as_deref(),
            Some("Invalid login, please try again")
        );
        assert!(is_login_page(login_html, "https://moodle.example.edu/login/index.php"));
        assert!(is_login_page(login_html, "https://moodle.example.edu/"));

        let dash_html = r#"
        <script>M.cfg = {"wwwroot":"https://moodle.example.edu","sesskey":"Sk9988","userId":42};</script>
        <div class="usermenu"><img class="userpicture" title="Alice Example"></div>
        "#;
        let cfg = extract_moodle_cfg(dash_html);
        assert_eq!(cfg.get("sesskey").and_then(Value::as_str), Some("Sk9988"));
        assert_eq!(cfg.get("userId").and_then(Value::as_u64), Some(42));
        assert_eq!(extract_user_fullname(dash_html).as_deref(), Some("Alice Example"));

        let fallback = r#"<a href="/login/logout.php?sesskey=Fallback99">Logout</a><body data-userid="7"></body>"#;
        let cfg2 = extract_moodle_cfg(fallback);
        assert_eq!(cfg2.get("sesskey").and_then(Value::as_str), Some("Fallback99"));
        assert_eq!(cfg2.get("userId").and_then(Value::as_u64), Some(7));
        assert_eq!(
            extract_user_fullname(r#"<img class="userpicture" alt="Picture of Alice Example">"#).as_deref(),
            Some("Alice Example")
        );
    }

    #[test]
    fn test_html_to_markdown_skips_noise() {
        let html = r#"
        <h2>Section</h2>
        <script>secret script</script>
        <style>.secret { color: red; }</style>
        <noscript>no script</noscript>
        <svg><text>vector</text></svg>
        <template>template text</template>
        <p>Hello <strong>World</strong><span class="accesshide"> hidden type</span>
           <span class="sr-only">sr text</span><span class="visually-hidden">vis text</span></p>
        <ul><li>First</li><li>Second</li></ul>
        <a href="/pluginfile.php/1/mod_page/content/1/notes.pdf">Notes</a>
        <table><tr><th>Name</th><th>Value</th></tr><tr><td>A</td><td>1</td></tr></table>
        "#;
        let md = html_to_markdown(html, BASE);
        assert!(md.contains("## Section"));
        assert!(md.contains("Hello **World**"));
        assert!(md.contains("- First"));
        assert!(md.contains("[Notes](https://moodle.example.edu/pluginfile.php/1/mod_page/content/1/notes.pdf)"));
        assert!(md.contains("| Name | Value |"));
        for hidden in [
            "secret script",
            "color: red",
            "no script",
            "vector",
            "template text",
            "hidden type",
            "sr text",
            "vis text",
        ] {
            assert!(!md.contains(hidden), "markdown unexpectedly contained {hidden:?}: {md}");
        }
    }

    #[test]
    fn test_parse_course_page_boost_union() {
        let html = r#"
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
        "#;
        let course = parse_course_page(html, 77, BASE);
        assert_eq!(course.fullname, "Datenbanken (WS 2026/27)");
        assert_eq!(course.sections.len(), 2);
        assert_eq!(course.sections[0].name, "Allgemeines");
        assert_eq!(course.sections[0].files.len(), 1);
        assert_eq!(course.sections[0].files[0].name, "syllabus.pdf");
        assert_eq!(course.sections[0].modules[0].name, "Ankündigungen");
        assert_eq!(course.sections[0].modules[0].modname, "forum");
        assert_eq!(course.sections[1].modules[0].cmid, 502);
        assert_eq!(course.sections[1].modules[0].name, "Vorlesung 01");
        assert_eq!(course.sections[1].modules[1].modname, "assign");
    }

    #[test]
    fn test_parse_courseformat_state_multitopic_tabs() {
        let state = json!({
            "section": [
                {"id": 102, "number": 2, "title": "V2", "cmlist": [504]},
                {"id": 100, "number": 0, "title": "Allgemeines", "cmlist": [501]},
                {"id": 101, "number": 1, "title": "V1", "cmlist": [502, 503, 505]}
            ],
            "cm": [
                {
                    "id": 501, "name": "Ankündigungen", "module": "forum", "modname": "Forum",
                    "url": format!("{BASE}/mod/forum/view.php?id=501"),
                    "visible": true, "uservisible": true, "sectionid": 100, "sectionnumber": 0
                },
                {
                    "id": 502, "name": "Vorlesung 01", "module": "resource", "modname": "Datei",
                    "url": format!("{BASE}/mod/resource/view.php?id=502"),
                    "visible": true, "uservisible": true, "sectionid": 101, "sectionnumber": 1
                },
                {
                    "id": 503, "name": "Externer Link", "modname": "Link/URL",
                    "url": format!("{BASE}/mod/url/view.php?id=503"),
                    "visible": true, "uservisible": true, "sectionid": 101, "sectionnumber": 1
                },
                {
                    "id": 505, "name": "Fragen", "module": "forum", "modname": "Forum",
                    "url": format!("{BASE}/mod/forum/view.php?id=505"),
                    "visible": true, "uservisible": true, "sectionid": 101, "sectionnumber": 1
                },
                {
                    "id": 504, "name": "Übungsblatt 1", "module": "assign", "modname": "Aufgabe",
                    "url": format!("{BASE}/mod/assign/view.php?id=504"),
                    "visible": false, "uservisible": false, "sectionid": 102, "sectionnumber": 2
                }
            ]
        });
        let state_string = serde_json::to_string(&state).unwrap();
        let course = parse_courseformat_state(
            &Value::String(state_string),
            77,
            "Datenbanken (WS 2026/27)",
            BASE,
        );
        assert_eq!(course.fullname, "Datenbanken (WS 2026/27)");
        let nums: Vec<u64> = course.sections.iter().map(|s| s.section_num).collect();
        assert_eq!(nums, vec![0, 1, 2]);
        let names: Vec<&str> = course.sections.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["Allgemeines", "V1", "V2"]);

        let v1 = &course.sections[1];
        let cmids: Vec<u64> = v1.modules.iter().map(|m| m.cmid).collect();
        assert_eq!(cmids, vec![502, 503, 505]);
        assert_eq!(v1.modules[0].modname, "resource");
        assert_eq!(v1.modules[1].modname, "url");
        assert_eq!(
            v1.modules[1].url,
            format!("{BASE}/mod/url/view.php?id=503")
        );
        assert_eq!(v1.modules[2].modname, "forum");

        let v2 = &course.sections[2];
        assert_eq!(v2.modules.len(), 1);
        assert_eq!(v2.modules[0].modname, "assign");
        assert!(!v2.modules[0].visible);

        let wrapped = parse_courseformat_state(
            &json!({"state": state}),
            77,
            "Datenbanken (WS 2026/27)",
            BASE,
        );
        assert_eq!(wrapped.sections.len(), 3);
    }

    #[test]
    fn test_merge_course_details_keeps_all_tabs() {
        let state = json!({
            "section": [
                {"id": 100, "number": 0, "title": "Allgemeines", "cmlist": [501]},
                {"id": 101, "number": 1, "title": "V1", "cmlist": [502, 503]}
            ],
            "cm": [
                {
                    "id": 501, "name": "Ankündigungen", "module": "forum", "modname": "Forum",
                    "url": format!("{BASE}/mod/forum/view.php?id=501"),
                    "visible": true, "uservisible": true, "sectionid": 100, "sectionnumber": 0
                },
                {
                    "id": 502, "name": "Vorlesung 01", "module": "resource", "modname": "Datei",
                    "url": format!("{BASE}/mod/resource/view.php?id=502"),
                    "visible": true, "uservisible": true, "sectionid": 101, "sectionnumber": 1
                },
                {
                    "id": 503, "name": "Übungsblatt 1", "module": "assign", "modname": "Aufgabe",
                    "url": format!("{BASE}/mod/assign/view.php?id=503"),
                    "visible": true, "uservisible": true, "sectionid": 101, "sectionnumber": 1
                }
            ]
        });
        let ajax_course = parse_courseformat_state(&state, 77, "", BASE);
        assert_eq!(ajax_course.fullname, "Course 77");

        let html = r#"
        <div class="page-header-headings"><h1>Datenbanken (WS 2026/27)</h1></div>
        <ul>
          <li class="section course-section" data-sectionid="101" data-number="1">
            <h3 class="sectionname">Woche 1</h3>
            <div class="summary"><p>Willkommen! <a href="https://moodle.example.edu/pluginfile.php/10/course/section/101/syllabus.pdf">Syllabus</a></p></div>
            <ul>
              <li id="module-502" class="activity resource modtype_resource" data-id="502">
                <a class="aalink" href="https://moodle.example.edu/mod/resource/view.php?id=502"><span class="instancename">Vorlesung 01</span></a>
                <div class="description"><p>Vorlesungsfolien als PDF.</p></div>
                <a href="https://moodle.example.edu/pluginfile.php/10/mod_resource/content/1/skript.pdf">skript.pdf</a>
              </li>
              <li id="module-503" class="activity assign modtype_assign" data-id="503">
                <a class="aalink" href="https://moodle.example.edu/mod/assign/view.php?id=503"><span class="instancename">Übungsblatt 1</span></a>
                <div class="description"><p>Abgabe bis Freitag.</p></div>
              </li>
            </ul>
          </li>
        </ul>
        "#;
        let html_course = parse_course_page(html, 77, BASE);
        let merged = merge_course_details(ajax_course, html_course);
        assert_eq!(merged.fullname, "Datenbanken (WS 2026/27)");
        assert_eq!(merged.sections.len(), 2);
        assert_eq!(merged.sections[0].name, "Allgemeines");
        assert_eq!(merged.sections[0].modules.len(), 1);
        assert_eq!(merged.sections[0].modules[0].cmid, 501);
        assert_eq!(merged.sections[1].name, "V1");
        assert_eq!(merged.sections[1].summary.as_deref().map(|s| s.contains("Willkommen")), Some(true));
        assert_eq!(merged.sections[1].files.len(), 1);
        assert_eq!(merged.sections[1].files[0].name, "syllabus.pdf");
        assert_eq!(merged.sections[1].modules.len(), 2);
        assert_eq!(merged.sections[1].modules[0].description.as_deref(), Some("Vorlesungsfolien als PDF."));
        assert_eq!(merged.sections[1].modules[0].files.len(), 1);
        assert_eq!(merged.sections[1].modules[0].files[0].name, "skript.pdf");
        assert_eq!(merged.sections[1].modules[1].description.as_deref(), Some("Abgabe bis Freitag."));
    }

    #[test]
    fn test_parse_assignment_german_labels() {
        let html = r#"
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
              <tr><th>Zuletzt geändert</th><td>Gestern</td></tr>
            </table>
          </div>
        </div>
        "#;
        let assign = parse_assignment_page(html, 503, BASE);
        assert_eq!(assign.title, "Übungsblatt 1");
        assert_eq!(assign.course_id, Some(77));
        assert_eq!(assign.submission_status.as_deref(), Some("Kein Versuch"));
        assert_eq!(assign.grading_status.as_deref(), Some("Nicht bewertet"));
        assert_eq!(
            assign.due_date.as_deref(),
            Some("Freitag, 20. Dezember 2026, 23:59")
        );
        assert_eq!(assign.time_remaining.as_deref(), Some("7 Tage 5 Stunden"));
        assert_eq!(assign.last_modified.as_deref(), Some("Gestern"));
        assert!(assign.description.contains("**ER-Diagramm**"));
        assert_eq!(assign.attachments.len(), 1);
        assert_eq!(assign.attachments[0].name, "blatt1.pdf");
    }

    #[test]
    fn test_parse_assignment_strips_comment_templates_and_keeps_forcedownload_attachments() {
        let html = r##"
        <div class="page-header-headings"><h1>Übungsblatt 2</h1></div>
        <div role="main">
          <div class="activity-description">
            <p>Bearbeiten Sie die Aufgaben.</p>
            <a href="/pluginfile.php/99/mod_assign/introattachment/0/Aufgabenblatt.pdf?forcedownload=1">Aufgabenblatt.pdf</a>
          </div>
          <div id="intro">
            <a href="https://moodle.example.edu/pluginfile.php/99/mod_assign/introattachment/0/Aufgabenblatt.pdf?forcedownload=1">Aufgabenblatt.pdf</a>
          </div>
          <div class="fileuploadsubmission">
            <a href="https://moodle.example.edu/pluginfile.php/99/mod_assign/submission_files/1/hinweise.txt?forcedownload=1">hinweise.txt</a>
          </div>
          <div class="submissionstatustable">
            <table class="generaltable">
              <tr><th>Submission status</th><td>Not submitted</td></tr>
              <tr><th>Submission comments</th><td>
                <div class="comment-area">
                  <div class="comment-list"><div class="comment">___picture___ ___name___ ___time___ ___content___</div></div>
                </div>
                <div class="comment-ctrl">
                  ___picture___ ___name___ ___time___ ___content___
                  <a href="#">Kommentare anzeigen</a>
                  <button>Kommentar speichern</button>
                  <a href="#">Abbrechen</a>
                </div>
              </td></tr>
              <tr><th>Noise row</th><td>___picture___ ___content___</td></tr>
            </table>
          </div>
        </div>
        "##;
        let assign = parse_assignment_page(html, 505, BASE);
        assert_eq!(assign.submission_status.as_deref(), Some("Not submitted"));
        let status_debug = format!("{:?}", assign.status_rows);
        assert!(!status_debug.contains("___picture___"));
        assert!(!status_debug.contains("___content___"));
        assert!(!status_debug.contains("Kommentare anzeigen"));
        assert!(!status_debug.contains("Kommentar speichern"));
        assert!(!assign.status_rows.contains_key("Submission comments"));
        assert!(!assign.status_rows.contains_key("Noise row"));
        let urls: Vec<&str> = assign.attachments.iter().map(|a| a.url.as_str()).collect();
        assert_eq!(urls.len(), 2);
        assert!(urls.contains(
            &"https://moodle.example.edu/pluginfile.php/99/mod_assign/introattachment/0/Aufgabenblatt.pdf?forcedownload=1"
        ));
        assert!(urls.contains(
            &"https://moodle.example.edu/pluginfile.php/99/mod_assign/submission_files/1/hinweise.txt?forcedownload=1"
        ));
        assert!(assign.attachments.iter().any(|a| a.name == "Aufgabenblatt.pdf"));
        assert!(assign.attachments.iter().any(|a| a.name == "hinweise.txt"));
    }

    #[test]
    fn test_parse_assignment_english_labels() {
        let html = r#"
        <div class="page-header-headings"><h1>Assignment 1</h1></div>
        <div role="main">
          <div class="activity-dates">
            <div>Due: 20 December 2026, 23:59</div>
          </div>
          <div class="submissionstatustable">
            <table class="generaltable">
              <tr><th>Submission status</th><td>Submitted</td></tr>
              <tr><th>Grading status</th><td>Not graded</td></tr>
              <tr><th>Time remaining</th><td>2 days</td></tr>
              <tr><th>Last modified</th><td>Today</td></tr>
            </table>
          </div>
        </div>
        "#;
        let assign = parse_assignment_page(html, 504, BASE);
        assert_eq!(assign.submission_status.as_deref(), Some("Submitted"));
        assert_eq!(assign.grading_status.as_deref(), Some("Not graded"));
        assert_eq!(assign.due_date.as_deref(), Some("20 December 2026, 23:59"));
        assert_eq!(assign.time_remaining.as_deref(), Some("2 days"));
        assert_eq!(assign.last_modified.as_deref(), Some("Today"));
    }

    #[test]
    fn test_parse_folder_nested_and_page_and_resource() {
        let folder_html = r#"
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
        <form action="/mod/folder/download_folder.php"><input name="id" value="600"></form>
        "#;
        let folder = parse_folder_module(folder_html, 600, BASE);
        assert_eq!(folder.title, "Vorlesungsfolien");
        assert_eq!(folder.files.len(), 2);
        assert_eq!(folder.files[0].name, "slides1.pdf");
        assert_eq!(folder.files[0].subfolder.as_deref(), Some("Kapitel 1"));
        assert_eq!(folder.files[1].name, "readme.txt");
        assert_eq!(folder.files[1].subfolder, None);
        assert_eq!(
            folder.download_zip_url.as_deref(),
            Some("https://moodle.example.edu/mod/folder/download_folder.php?id=600")
        );

        let page_html = r#"
        <div class="page-header-headings"><h1>Prüfungsinfos</h1></div>
        <div role="main"><div class="box generalbox"><h2>Termine</h2><ul><li>Klausur am 15.02.</li></ul></div></div>
        "#;
        let page = parse_page_module(page_html, 601, BASE);
        assert_eq!(page.title, "Prüfungsinfos");
        assert!(page.content_markdown.contains("## Termine"));
        assert!(page.content_markdown.contains("- Klausur am 15.02."));

        let embed_html = r#"<div class="resourceworkaround"><a href="/pluginfile.php/5/mod_resource/content/1/skript.pdf">skript.pdf</a></div>"#;
        assert_eq!(
            parse_resource_file_url(embed_html, BASE).as_deref(),
            Some("https://moodle.example.edu/pluginfile.php/5/mod_resource/content/1/skript.pdf")
        );

        let url_html = r#"<div class="urlworkaround"><a href="https://example.org/reading">Reading</a></div>"#;
        assert_eq!(
            parse_url_module_target(url_html, BASE).as_deref(),
            Some("https://example.org/reading")
        );
    }

    #[test]
    fn test_parse_forum_and_discussion() {
        let forum_html = r#"
        <table class="discussion-list">
          <tbody>
            <tr class="discussion pinned">
              <th><a href="https://moodle.example.edu/mod/forum/discuss.php?d=9001" title="Raumänderung">Raumänderung</a></th>
              <td class="author"><div class="author-info"><div class="text-truncate">Alice Example</div><time>10 Dec 2026</time></div></td>
              <td class="replies">2</td>
            </tr>
          </tbody>
        </table>
        "#;
        let discussions = parse_forum_discussions(forum_html, Some(501), Some(77), Some("Datenbanken".into()), BASE);
        assert_eq!(discussions.len(), 1);
        assert_eq!(discussions[0].id, 9001);
        assert!(discussions[0].pinned);
        assert_eq!(discussions[0].author.as_deref(), Some("Alice Example"));
        assert_eq!(discussions[0].replies, Some(2));
        assert_eq!(discussions[0].created.as_deref(), Some("10 Dec 2026"));
        assert_eq!(discussions[0].last_post.as_deref(), Some("10 Dec 2026"));

        let discuss_html = r#"
        <h3 class="discussionname">Raumänderung</h3>
        <article class="forum-post-container" data-post-id="12001">
          <header>
            <h3 class="h6">Raumänderung</h3>
            <address><a href="/user/view.php?id=3">Alice Example</a></address>
            <time>10 Dec 2026, 09:00</time>
          </header>
          <div class="post-content-container"><p>Die Vorlesung findet in <b>Haus 4, Raum 201</b> statt.</p></div>
        </article>
        "#;
        let detail = parse_discussion_posts(discuss_html, 9001, BASE);
        assert_eq!(detail.subject, "Raumänderung");
        assert_eq!(detail.posts.len(), 1);
        assert_eq!(detail.posts[0].id, Some(12001));
        assert_eq!(detail.posts[0].author.as_deref(), Some("Alice Example"));
        assert!(detail.posts[0].body_markdown.contains("**Haus 4, Raum 201**"));
    }

    #[test]
    fn test_parse_courses_fallback_html() {
        let html = r#"
        <a href="/course/view.php?id=1">Site home</a>
        <a href="/course/view.php?id=77">Datenbanken (WS 2026/27)</a>
        <a href="https://moodle.example.edu/course/view.php?id=77">Duplicate</a>
        <a href="/course/view.php?id=78">Algorithmen</a>
        "#;
        let courses = parse_courses_fallback_html(html, BASE);
        assert_eq!(courses.len(), 2);
        assert_eq!(courses[0].id, 77);
        assert_eq!(courses[0].fullname, "Datenbanken (WS 2026/27)");
        assert_eq!(courses[0].view_url, "https://moodle.example.edu/course/view.php?id=77");
        assert_eq!(courses[1].id, 78);
    }
}
