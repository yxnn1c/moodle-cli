//! Ratatui rendering for the interactive TUI.

use crate::tui::app::{
    format_bytes, App, CountdownKind, FocusPane, FolderBrowserState, MainTab, Preview,
    deadline_countdown, deadline_due_local,
};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{
    Block, Borders, Cell, Clear, List, ListItem, ListState, Paragraph, Row, Table, TableState, Wrap,
};
use ratatui::Frame;

const ACCENT: Color = Color::Rgb(56, 189, 248);
const ACCENT_ALT: Color = Color::Rgb(34, 211, 238);
const MUTED: Color = Color::Rgb(107, 114, 128);
const TEXT: Color = Color::Rgb(229, 231, 235);
const SUCCESS: Color = Color::Rgb(52, 211, 153);
const WARN: Color = Color::Rgb(250, 204, 21);
const DANGER: Color = Color::Rgb(248, 113, 113);
const PURPLE: Color = Color::Rgb(192, 132, 252);
const BLUE: Color = Color::Rgb(96, 165, 250);

pub fn render(frame: &mut Frame, app: &App) {
    let area = frame.area();
    if area.width == 0 || area.height == 0 {
        return;
    }
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(4),
            Constraint::Min(3),
            Constraint::Length(2),
        ])
        .split(area);
    render_header(frame, app, chunks[0]);
    match app.active_tab {
        MainTab::Courses => render_courses(frame, app, chunks[1]),
        MainTab::Deadlines => render_deadlines(frame, app, chunks[1]),
        MainTab::Announcements => render_announcements(frame, app, chunks[1]),
    }
    render_status(frame, app, chunks[2]);
    if let Some(preview) = app.preview.as_ref() {
        render_preview(frame, app, preview, area);
    }
    if let Some(browser) = app.folder_browser.as_ref() {
        render_folder_browser(frame, browser, area);
    }
    if app.help_open {
        render_help(frame, area);
    }
}

fn render_header(frame: &mut Frame, app: &App, area: Rect) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Rgb(51, 65, 85)));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Length(1)])
        .split(inner);

    let user = app
        .user
        .fullname
        .as_deref()
        .or(app.user.username.as_deref())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("not signed in");
    let site = app
        .user
        .site_name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            if app.user.base_url.trim().is_empty() {
                "no site configured"
            } else {
                "Moodle"
            }
        });
    let title_line = Line::from(vec![
        Span::styled(
            " moodle-cli ",
            Style::default()
                .fg(Color::Black)
                .bg(ACCENT)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(
            user.to_string(),
            Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
        ),
        Span::styled(" @ ", Style::default().fg(MUTED)),
        Span::styled(site.to_string(), Style::default().fg(ACCENT_ALT)),
    ]);
    frame.render_widget(Paragraph::new(title_line), rows[0]);

    let tabs = [
        (MainTab::Courses, "[1] Courses"),
        (MainTab::Deadlines, "[2] Deadlines"),
        (MainTab::Announcements, "[3] Announcements"),
    ];
    let mut spans = vec![Span::raw(" ")];
    for (idx, (tab, label)) in tabs.iter().enumerate() {
        if idx > 0 {
            spans.push(Span::raw(" "));
        }
        let style = if *tab == app.active_tab {
            Style::default()
                .fg(Color::Black)
                .bg(ACCENT)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(MUTED)
        };
        spans.push(Span::styled(format!(" {label} "), style));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), rows[1]);
}

fn panel_block(title: String, focused: bool) -> Block<'static> {
    let border = if focused {
        Style::default().fg(ACCENT)
    } else {
        Style::default().fg(Color::Rgb(71, 85, 105))
    };
    let title_style = if focused {
        Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(MUTED).add_modifier(Modifier::BOLD)
    };
    Block::default()
        .borders(Borders::ALL)
        .border_style(border)
        .title(Line::from(Span::styled(title, title_style)))
}

fn render_courses(frame: &mut Frame, app: &App, area: Rect) {
    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(34), Constraint::Percentage(66)])
        .split(area);
    render_course_list(frame, app, cols[0]);
    render_course_detail(frame, app, cols[1]);
}

fn render_course_list(frame: &mut Frame, app: &App, area: Rect) {
    let focused = app.focus == FocusPane::Courses && !app.search_active || app.search_active;
    let mut title = format!(" Courses · {} ", app.course_filter.label());
    if app.loading_courses {
        title = format!(" {} Courses · loading ", app.spinner());
    }
    let block = panel_block(title, focused);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(1)])
        .split(inner);
    let search_line = if app.search_active {
        Line::from(vec![
            Span::styled(" / ", Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)),
            Span::styled(
                format!("{}_", app.search_query),
                Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
            ),
        ])
    } else if !app.search_query.is_empty() {
        Line::from(vec![
            Span::styled(" / ", Style::default().fg(ACCENT)),
            Span::styled(
                app.search_query.clone(),
                Style::default().fg(ACCENT_ALT).add_modifier(Modifier::BOLD),
            ),
            Span::styled("  Esc clears", Style::default().fg(MUTED)),
        ])
    } else {
        Line::from(Span::styled(
            " / search courses...",
            Style::default().fg(MUTED),
        ))
    };
    frame.render_widget(Paragraph::new(search_line), rows[0]);

    let indices = app.filtered_course_indices();
    if indices.is_empty() {
        let message = if app.loading_courses {
            format!(" {} Loading courses...", app.spinner())
        } else if !app.search_query.trim().is_empty() {
            " No matching courses.".to_string()
        } else {
            " No courses available.".to_string()
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                message,
                Style::default().fg(MUTED),
            )))
            .wrap(Wrap { trim: true }),
            rows[1],
        );
        return;
    }

    let items: Vec<ListItem> = indices
        .iter()
        .filter_map(|&i| app.courses.get(i))
        .map(|course| {
            let mut spans = Vec::new();
            if course.is_favourite {
                spans.push(Span::styled("★ ", Style::default().fg(WARN)));
            }
            spans.push(Span::styled(
                course.fullname.clone(),
                Style::default().fg(TEXT),
            ));
            if !course.shortname.trim().is_empty() {
                spans.push(Span::styled(
                    format!("  {}", course.shortname),
                    Style::default().fg(MUTED),
                ));
            }
            if let Some(progress) = course.progress {
                spans.push(Span::styled(
                    format!("  {:.0}%", progress),
                    Style::default().fg(SUCCESS),
                ));
            }
            if course.hidden {
                spans.push(Span::styled("  [hidden]", Style::default().fg(MUTED)));
            }
            ListItem::new(Line::from(spans))
        })
        .collect();
    let highlight = if focused {
        Style::default()
            .fg(Color::Black)
            .bg(ACCENT)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(ACCENT_ALT).bg(Color::Rgb(30, 41, 59))
    };
    let list = List::new(items)
        .highlight_style(highlight)
        .highlight_symbol("> ");
    let mut state = ListState::default();
    state = state.with_selected(Some(app.course_sel.min(indices.len().saturating_sub(1))));
    frame.render_stateful_widget(list, rows[1], &mut state);
}

fn render_course_detail(frame: &mut Frame, app: &App, area: Rect) {
    let focused = app.focus == FocusPane::Modules && !app.search_active;
    let course = app.selected_course();
    let title = match course {
        Some(c) => format!(" {} ", c.fullname),
        None => " Course Detail ".to_string(),
    };
    let block = panel_block(title, focused);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let Some(course) = course else {
        render_centered_message(
            frame,
            inner,
            "Select a course on the left to inspect its sections and modules.",
            MUTED,
        );
        return;
    };

    if let Some(detail) = app.active_course_detail() {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(3), Constraint::Min(1)])
            .split(inner);
        render_section_tabs(frame, app, detail, chunks[0]);
        render_modules(frame, app, focused, chunks[1]);
        return;
    }

    if let Some(error) = app.course_errors.get(&course.id) {
        let lines = vec![
            Line::from(Span::styled(
                "Failed to load course",
                Style::default().fg(DANGER).add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(error.clone(), Style::default().fg(DANGER))),
            Line::from(Span::styled(
                " Press r to refresh.",
                Style::default().fg(MUTED),
            )),
        ];
        frame.render_widget(
            Paragraph::new(Text::from(lines)).wrap(Wrap { trim: true }),
            inner,
        );
        return;
    }

    render_centered_message(
        frame,
        inner,
        &format!("{} Loading {} ...", app.spinner(), course.fullname),
        ACCENT_ALT,
    );
}

fn render_section_tabs(
    frame: &mut Frame,
    app: &App,
    detail: &crate::models::CourseDetail,
    area: Rect,
) {
    let tabs = crate::tui::app::section_tabs_for(detail);
    if tabs.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                " No sections.",
                Style::default().fg(MUTED),
            ))),
            area,
        );
        return;
    }
    let active_index = app.section_tab.min(tabs.len() - 1);
    let mut spans = vec![Span::raw(" ")];
    for (idx, tab) in tabs.iter().enumerate() {
        if idx > 0 {
            spans.push(Span::styled("│", Style::default().fg(Color::Rgb(71, 85, 105))));
        }
        let label = format!(" {} ({}) ", tab.label, tab.module_count);
        let style = if idx == active_index {
            Style::default()
                .fg(Color::Black)
                .bg(ACCENT)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(MUTED)
        };
        spans.push(Span::styled(label, style));
    }
    let paragraph = Paragraph::new(Line::from(spans))
        .wrap(Wrap { trim: true })
        .block(
            Block::default()
                .borders(Borders::BOTTOM)
                .border_style(Style::default().fg(Color::Rgb(51, 65, 85))),
        );
    frame.render_widget(paragraph, area);
}

fn render_modules(frame: &mut Frame, app: &App, focused: bool, area: Rect) {
    let modules = app.active_section_modules();
    if modules.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                " No modules in this section.",
                Style::default().fg(MUTED),
            ))),
            area,
        );
        return;
    }
    let items: Vec<ListItem> = modules
        .iter()
        .map(|module| {
            let (badge, color) = module_badge(&module.modname);
            let mut spans = vec![
                Span::styled(badge, Style::default().fg(color).add_modifier(Modifier::BOLD)),
                Span::raw("  "),
                Span::styled(module.name.clone(), Style::default().fg(TEXT)),
            ];
            if !module.visible {
                spans.push(Span::styled(
                    "  (hidden)",
                    Style::default().fg(MUTED).add_modifier(Modifier::ITALIC),
                ));
            }
            if !module.files.is_empty() {
                spans.push(Span::styled(
                    format!("  {} file(s)", module.files.len()),
                    Style::default().fg(MUTED),
                ));
            }
            ListItem::new(Line::from(spans))
        })
        .collect();
    let highlight = if focused {
        Style::default()
            .fg(Color::Black)
            .bg(ACCENT)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().bg(Color::Rgb(30, 41, 59)).fg(TEXT)
    };
    let list = List::new(items)
        .highlight_style(highlight)
        .highlight_symbol("> ");
    let mut state = ListState::default();
    state = state.with_selected(Some(app.module_sel.min(modules.len() - 1)));
    frame.render_stateful_widget(list, area, &mut state);
}

pub(crate) fn module_badge(modname: &str) -> (String, Color) {
    match modname {
        "resource" => ("[pdf/file]".to_string(), DANGER),
        "assign" => ("[assign]".to_string(), WARN),
        "folder" => ("[folder]".to_string(), BLUE),
        "page" => ("[page]".to_string(), SUCCESS),
        "forum" => ("[forum]".to_string(), PURPLE),
        "url" => ("[url]".to_string(), ACCENT_ALT),
        other => {
            let short: String = other.chars().take(10).collect();
            (format!("[{short}]"), MUTED)
        }
    }
}

fn render_deadlines(frame: &mut Frame, app: &App, area: Rect) {
    let title = if app.loading_deadlines && app.deadlines.is_empty() {
        format!(" {} Deadlines · loading ", app.spinner())
    } else {
        format!(" Deadlines · {} ", app.deadlines.len())
    };
    let block = panel_block(title, true);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if app.deadlines.is_empty() {
        let message = if app.loading_deadlines {
            format!(" {} Loading deadlines...", app.spinner())
        } else {
            " No upcoming deadlines.".to_string()
        };
        render_centered_message(frame, inner, &message, MUTED);
        return;
    }

    let now = chrono::Utc::now().timestamp();
    let header = Row::new(vec![
        Cell::from("Due (local)"),
        Cell::from("Countdown"),
        Cell::from("Course"),
        Cell::from("Assignment"),
    ])
    .style(
        Style::default()
            .fg(MUTED)
            .add_modifier(Modifier::BOLD),
    );
    let rows: Vec<Row> = app
        .deadlines
        .iter()
        .map(|event| {
            let (countdown, kind) = deadline_countdown(event, now);
            let countdown_style = match kind {
                CountdownKind::Overdue => Style::default().fg(DANGER).add_modifier(Modifier::BOLD),
                CountdownKind::Soon => Style::default().fg(WARN).add_modifier(Modifier::BOLD),
                CountdownKind::Normal => Style::default().fg(SUCCESS),
            };
            Row::new(vec![
                Cell::from(deadline_due_local(event)),
                Cell::from(Span::styled(countdown, countdown_style)),
                Cell::from(event.course_name.clone().unwrap_or_else(|| "—".to_string())),
                Cell::from(event.name.clone()),
            ])
            .style(Style::default().fg(TEXT))
        })
        .collect();
    let widths = [
        Constraint::Length(26),
        Constraint::Length(13),
        Constraint::Percentage(30),
        Constraint::Min(10),
    ];
    let table = Table::new(rows, widths)
        .header(header)
        .column_spacing(1)
        .row_highlight_style(
            Style::default()
                .fg(Color::Black)
                .bg(ACCENT)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("> ");
    let mut state = TableState::default();
    state = state.with_selected(Some(
        app.deadline_sel.min(app.deadlines.len().saturating_sub(1)),
    ));
    frame.render_stateful_widget(table, inner, &mut state);
}

fn render_announcements(frame: &mut Frame, app: &App, area: Rect) {
    let title = if app.loading_announcements && app.announcements.is_empty() {
        format!(" {} Announcements · loading ", app.spinner())
    } else {
        format!(" Announcements · {} ", app.announcements.len())
    };
    let block = panel_block(title, true);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if app.announcements.is_empty() {
        let message = if app.loading_announcements {
            format!(" {} Loading announcements...", app.spinner())
        } else {
            " No recent announcements.".to_string()
        };
        render_centered_message(frame, inner, &message, MUTED);
        return;
    }

    let items: Vec<ListItem> = app
        .announcements
        .iter()
        .map(|item| {
            let mut first = Vec::new();
            if item.pinned {
                first.push(Span::styled(
                    "● ",
                    Style::default().fg(PURPLE).add_modifier(Modifier::BOLD),
                ));
            }
            first.push(Span::styled(
                item.subject.clone(),
                Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
            ));
            let mut meta = Vec::new();
            if let Some(course) = item.course_name.as_deref().filter(|s| !s.trim().is_empty()) {
                meta.push(course.to_string());
            }
            if let Some(author) = item.author.as_deref().filter(|s| !s.trim().is_empty()) {
                meta.push(author.to_string());
            }
            if let Some(created) = item.created.as_deref().filter(|s| !s.trim().is_empty()) {
                meta.push(created.to_string());
            } else if let Some(last) = item.last_post.as_deref().filter(|s| !s.trim().is_empty()) {
                meta.push(last.to_string());
            }
            if let Some(replies) = item.replies {
                meta.push(format!("{replies} replies"));
            }
            let meta_line = Line::from(Span::styled(
                format!("  {}", meta.join(" · ")),
                Style::default().fg(MUTED),
            ));
            ListItem::new(Text::from(vec![Line::from(first), meta_line]))
        })
        .collect();
    let list = List::new(items)
        .highlight_style(
            Style::default()
                .fg(Color::Black)
                .bg(ACCENT)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("> ");
    let mut state = ListState::default();
    state = state.with_selected(Some(
        app.announcement_sel
            .min(app.announcements.len().saturating_sub(1)),
    ));
    frame.render_stateful_widget(list, inner, &mut state);
}

fn render_status(frame: &mut Frame, app: &App, area: Rect) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Length(1)])
        .split(area);

    let mut message = app.status.clone();
    if message.is_empty() {
        let loading = match app.active_tab {
            MainTab::Courses => app.loading_courses,
            MainTab::Deadlines => app.loading_deadlines,
            MainTab::Announcements => app.loading_announcements,
        };
        if loading {
            message = format!("{} Loading {}...", app.spinner(), app.active_tab.title());
        }
    }
    let message_style = if message.starts_with("Failed")
        || message.contains("error")
        || message.contains("failed")
    {
        Style::default().fg(DANGER)
    } else {
        Style::default().fg(ACCENT_ALT)
    };
    let message_line = Line::from(vec![
        Span::raw(" "),
        Span::styled(message, message_style),
    ]);
    frame.render_widget(Paragraph::new(message_line), rows[0]);

    let hints = if app.search_active {
        " Type to filter live  ·  Enter keep filter  ·  Esc clear search"
    } else if app.folder_browser.is_some() {
        " j/k: navigate  d/Enter: download file  a: download all  Esc: back  ?: help  q: quit"
    } else if let Some(preview) = app.preview.as_ref() {
        if preview.attachments.len() > 1 {
            " j/k: scroll · d: download file · a: download all · Tab: select file · Esc: close preview"
        } else if preview.attachments.len() == 1 {
            " j/k: scroll · d: download file · a: download all · Esc: close preview"
        } else {
            " j/k: scroll · Esc: close preview"
        }
    } else {
        " 1-3 tabs · j/k move · h/l section · Tab focus · Enter open · d download · s sync · / search · f filter · r refresh · ? help · q quit"
    };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            hints,
            Style::default().fg(MUTED),
        ))),
        rows[1],
    );
}

fn render_preview(frame: &mut Frame, app: &App, preview: &Preview, area: Rect) {
    let popup = centered_rect(86, 84, area);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(ACCENT))
        .title(Line::from(Span::styled(
            format!(" {} ", preview.title),
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        )));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let attachment_count = preview.attachments.len();
    let has_attachments = attachment_count > 0;
    let body_area;
    let attachments_area;
    let footer_area;
    if has_attachments {
        let desired = (attachment_count.min(5) as u16) + 2;
        let available = inner.height.saturating_sub(2).max(1);
        let attachments_height = desired.min(available);
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Min(1),
                Constraint::Length(attachments_height),
                Constraint::Length(1),
            ])
            .split(inner);
        body_area = rows[0];
        attachments_area = Some(rows[1]);
        footer_area = rows[2];
    } else {
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(1), Constraint::Length(1)])
            .split(inner);
        body_area = rows[0];
        attachments_area = None;
        footer_area = rows[1];
    }

    if preview.loading {
        let line = Line::from(vec![
            Span::raw(" "),
            Span::styled(
                format!("{} Loading ...", app.spinner()),
                Style::default().fg(ACCENT_ALT),
            ),
        ]);
        frame.render_widget(Paragraph::new(line), body_area);
    } else {
        let lines: Vec<Line> = preview.lines.iter().map(|raw| preview_line(raw)).collect();
        let paragraph = Paragraph::new(Text::from(lines))
            .wrap(Wrap { trim: false })
            .scroll((preview.scroll, 0));
        frame.render_widget(paragraph, body_area);
    }

    if let Some(area) = attachments_area {
        render_preview_attachments(frame, preview, area);
    }

    let hint = if attachment_count > 1 {
        " j/k: scroll · d: download file · a: download all · Tab: select file · Esc: close "
    } else if attachment_count == 1 {
        " j/k: scroll · d: download file · a: download all · Esc: close "
    } else {
        " j/k: scroll · Esc: close "
    };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(hint, Style::default().fg(MUTED)))),
        footer_area,
    );
}

fn render_preview_attachments(frame: &mut Frame, preview: &Preview, area: Rect) {
    let count = preview.attachments.len();
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(WARN))
        .title(Line::from(Span::styled(
            format!(" Attachments ({count}) "),
            Style::default().fg(WARN).add_modifier(Modifier::BOLD),
        )));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 || count == 0 {
        return;
    }

    let visible = inner.height as usize;
    let selected = preview.selected_attachment.min(count - 1);
    let start = if visible == 0 || selected < visible {
        0
    } else {
        selected + 1 - visible
    };
    let mut lines = Vec::new();
    for (idx, attachment) in preview
        .attachments
        .iter()
        .enumerate()
        .skip(start)
        .take(visible)
    {
        let is_selected = idx == selected;
        let marker = if is_selected { "▶" } else { " " };
        let size = attachment
            .size
            .map(|bytes| format!(" ({})", format_bytes(bytes)))
            .unwrap_or_default();
        let text = format!(" {marker} [{}] {}{}", idx + 1, attachment.name, size);
        let style = if is_selected {
            Style::default()
                .fg(Color::Black)
                .bg(WARN)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(TEXT)
        };
        lines.push(Line::from(Span::styled(text, style)));
    }
    frame.render_widget(Paragraph::new(Text::from(lines)), inner);
}

fn preview_line(raw: &str) -> Line<'static> {
    let style = if raw.starts_with("# ") {
        Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)
    } else if raw.starts_with("## ") {
        Style::default().fg(ACCENT_ALT).add_modifier(Modifier::BOLD)
    } else if raw.starts_with("URL:")
        || raw.starts_with("Link target:")
        || raw.starts_with("Moodle URL:")
    {
        Style::default().fg(BLUE)
    } else if raw.starts_with("Due date:")
        || raw.starts_with("Countdown:")
        || raw.starts_with("Submission status:")
        || raw.starts_with("Grading status:")
    {
        Style::default().fg(WARN)
    } else {
        Style::default().fg(TEXT)
    };
    Line::from(Span::styled(raw.to_string(), style))
}

fn render_folder_browser(frame: &mut Frame, browser: &FolderBrowserState, area: Rect) {
    let popup = centered_rect(86, 84, area);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(ACCENT))
        .title(Line::from(Span::styled(
            format!(" Folder · {} ", browser.detail.title),
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        )));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let description = browser
        .detail
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let header_height = if description.is_some() { 2 } else { 1 };
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(header_height),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(inner);

    let file_count = browser.detail.files.len();
    let count_label = if file_count == 1 {
        "1 file".to_string()
    } else {
        format!("{file_count} files")
    };
    let mut header_lines = vec![Line::from(vec![
        Span::styled(
            browser.detail.title.clone(),
            Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!("  ·  {count_label}"), Style::default().fg(MUTED)),
    ])];
    if let Some(desc) = description {
        header_lines.push(Line::from(Span::styled(
            desc.to_string(),
            Style::default().fg(MUTED).add_modifier(Modifier::ITALIC),
        )));
    }
    frame.render_widget(
        Paragraph::new(Text::from(header_lines)).wrap(Wrap { trim: true }),
        rows[0],
    );

    if browser.detail.files.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                " (This folder is empty.)",
                Style::default().fg(MUTED),
            ))),
            rows[1],
        );
    } else {
        let items: Vec<ListItem> = browser
            .detail
            .files
            .iter()
            .map(|file| {
                let badge = file
                    .subfolder
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|sub| format!("{sub}/"))
                    .unwrap_or_else(|| "./".to_string());
                let mut spans = vec![
                    Span::styled(
                        badge,
                        Style::default()
                            .fg(ACCENT_ALT)
                            .add_modifier(Modifier::DIM),
                    ),
                    Span::raw("  "),
                    Span::styled(
                        file.name.clone(),
                        Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
                    ),
                ];
                if let Some(size) = file.size {
                    spans.push(Span::styled(
                        format!("  {}", format_bytes(size)),
                        Style::default().fg(MUTED),
                    ));
                }
                ListItem::new(Line::from(spans))
            })
            .collect();
        let list = List::new(items)
            .highlight_style(
                Style::default()
                    .fg(Color::Black)
                    .bg(ACCENT)
                    .add_modifier(Modifier::BOLD),
            )
            .highlight_symbol("▶ ");
        let mut state = ListState::default();
        state = state.with_selected(Some(browser.selected.min(file_count - 1)));
        frame.render_stateful_widget(list, rows[1], &mut state);
    }

    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            " j/k navigate · g/G first/last · d/Enter download file · a/D download all · Esc back ",
            Style::default().fg(MUTED),
        ))),
        rows[2],
    );
}

fn render_help(frame: &mut Frame, area: Rect) {
    let popup = centered_rect(68, 76, area);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(ACCENT))
        .title(Line::from(Span::styled(
            " Help · Keybindings ",
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        )));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);
    let lines = vec![
        help_line("1 / 2 / 3", "Switch view (Courses / Deadlines / Announcements)"),
        help_line("j / k, Up / Down", "Move selection (or scroll preview)"),
        help_line("h / l, Left / Right, [ / ]", "Switch section tab"),
        help_line("Tab", "Switch focus between course list and modules"),
        help_line("Enter", "Open course, module preview, deadline, announcement"),
        help_line("/", "Live search filter for courses"),
        help_line("f", "Toggle course filter: inprogress / all"),
        help_line("d", "Download selected resource/attachment to Downloads folder"),
        help_line("s", "Incrementally sync selected course into ./courses/"),
        help_line("r", "Refresh the current view"),
        help_line("PgUp / PgDn, Home / End", "Scroll an open preview"),
        help_line("Preview: d / Enter", "Download selected attachment into Downloads folder"),
        help_line("Preview: a / D", "Download all preview attachments into Downloads folder"),
        help_line("Preview: Tab / BackTab", "Cycle selected preview attachment ([ ] / n p also work)"),
        help_line("Folder: j/k, Up/Down", "Navigate files in the Folder Browser"),
        help_line("Folder: g/G, Home/End", "Jump to first / last file in folder"),
        help_line("Folder: d / Enter", "Download selected file into Downloads folder"),
        help_line("Folder: a / D", "Download all folder files preserving subfolders"),
        help_line("Folder: Esc / Backspace", "Close Folder Browser and return to modules"),
        help_line("Esc", "Close preview, folder browser, help, or search"),
        help_line("? / q / Ctrl-C", "Toggle help / quit"),
    ];
    frame.render_widget(
        Paragraph::new(Text::from(lines)).wrap(Wrap { trim: false }),
        inner,
    );
}

fn help_line(key: &'static str, description: &'static str) -> Line<'static> {
    Line::from(vec![
        Span::styled(
            format!(" {key:<28}"),
            Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
        ),
        Span::styled(description.to_string(), Style::default().fg(TEXT)),
    ])
}

fn render_centered_message(frame: &mut Frame, area: Rect, message: &str, color: Color) {
    if area.height < 3 {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(message.to_string(), Style::default().fg(color)))),
            area,
        );
        return;
    }
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage(45),
            Constraint::Length(1),
            Constraint::Percentage(55),
        ])
        .split(area);
    let paragraph = Paragraph::new(Line::from(Span::styled(
        message.to_string(),
        Style::default().fg(color).add_modifier(Modifier::BOLD),
    )))
    .alignment(ratatui::layout::Alignment::Center)
    .wrap(Wrap { trim: true });
    frame.render_widget(paragraph, rows[1]);
}

fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(area);
    let horizontal = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vertical[1]);
    horizontal[1]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{
        Course, CourseDetail, CourseModule, CourseSection, DeadlineEvent, FileAttachment,
        ForumDiscussionDetail, ForumDiscussionSummary, ForumPost, UserInfo,
    };
    use crate::tui::app::{
        module_preview_attachments, CourseFilter, ModulePreview, PreviewSource,
    };
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn buffer_text(terminal: &Terminal<TestBackend>) -> String {
        let buffer = terminal.backend().buffer();
        let area = buffer.area;
        let mut out = String::new();
        for y in 0..area.height {
            for x in 0..area.width {
                out.push_str(buffer[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    fn render_to_string(app: &App, width: u16, height: u16) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal.draw(|frame| render(frame, app)).expect("draw frame");
        buffer_text(&terminal)
    }

    fn module(cmid: u64, name: &str, modname: &str) -> CourseModule {
        CourseModule {
            cmid,
            name: name.to_string(),
            modname: modname.to_string(),
            url: format!("https://moodle.example.edu/mod/{modname}/view.php?id={cmid}"),
            description: None,
            visible: true,
            files: Vec::new(),
        }
    }

    fn sample_course(id: u64, name: &str) -> Course {
        Course {
            id,
            fullname: name.to_string(),
            shortname: "DEMO101".to_string(),
            category: Some("Demo".to_string()),
            view_url: format!("https://moodle.example.edu/course/view.php?id={id}"),
            start_date: None,
            end_date: None,
            progress: Some(42.0),
            is_favourite: false,
            hidden: false,
            classification: Some("inprogress".to_string()),
        }
    }

    fn sample_app() -> App {
        let mut app = App::new(UserInfo {
            base_url: "https://moodle.example.edu".to_string(),
            site_name: Some("Demo Site".to_string()),
            logged_in: true,
            user_id: Some(1),
            username: Some("demo".to_string()),
            fullname: Some("Demo User".to_string()),
        });
        app.courses = vec![sample_course(1, "Algorithms")];
        let mut sections = vec![CourseSection {
            id: Some(10),
            section_num: 0,
            name: "Allgemeines".to_string(),
            summary: None,
            modules: vec![
                module(101, "Slides", "resource"),
                module(102, "Homework 1", "assign"),
            ],
            files: Vec::new(),
        }];
        for i in 1..=13 {
            sections.push(CourseSection {
                id: Some(10 + i),
                section_num: i,
                name: format!("V{i}"),
                summary: None,
                modules: vec![module(200 + i, &format!("Material {i}"), "page")],
                files: Vec::new(),
            });
        }
        app.course_details.insert(
            1,
            CourseDetail {
                id: 1,
                fullname: "Algorithms".to_string(),
                shortname: Some("DEMO101".to_string()),
                url: "https://moodle.example.edu/course/view.php?id=1".to_string(),
                sections,
            },
        );
        app.deadlines = vec![
            DeadlineEvent {
                id: 1,
                name: "Overdue Task".to_string(),
                course_id: Some(1),
                course_name: Some("Algorithms".to_string()),
                modname: Some("assign".to_string()),
                cmid: Some(102),
                due_at: None,
                due_timestamp: Some(chrono::Utc::now().timestamp() - 3600),
                overdue: true,
                description: Some("Late work".to_string()),
                url: None,
                action_name: None,
                action_url: None,
            },
            DeadlineEvent {
                id: 2,
                name: "Upcoming Task".to_string(),
                course_id: Some(1),
                course_name: Some("Algorithms".to_string()),
                modname: Some("assign".to_string()),
                cmid: Some(103),
                due_at: None,
                due_timestamp: Some(chrono::Utc::now().timestamp() + 47 * 3600),
                overdue: false,
                description: Some("Soon work".to_string()),
                url: None,
                action_name: None,
                action_url: None,
            },
        ];
        app.announcements = vec![ForumDiscussionSummary {
            id: 9,
            forum_cmid: Some(500),
            course_id: Some(1),
            course_name: Some("Algorithms".to_string()),
            subject: "Welcome announcement".to_string(),
            author: Some("Staff".to_string()),
            created: Some("Today".to_string()),
            last_post: None,
            replies: Some(2),
            pinned: true,
            url: "https://moodle.example.edu/mod/forum/discuss.php?d=9".to_string(),
        }];
        app
    }

    #[test]
    fn renders_courses_split_view_with_section_tabs_and_badges() {
        let app = sample_app();
        let text = render_to_string(&app, 160, 40);
        assert!(text.contains("moodle-cli"));
        assert!(text.contains("[1] Courses"));
        assert!(text.contains("[2] Deadlines"));
        assert!(text.contains("[3] Announcements"));
        assert!(text.contains("Demo User"));
        assert!(text.contains("Demo Site"));
        assert!(text.contains("Algorithms"));
        assert!(text.contains("Allgemeines"));
        assert!(text.contains("V1"));
        assert!(text.contains("V13"));
        assert!(text.contains("[pdf/file]"));
        assert!(text.contains("[assign]"));
        assert!(text.contains("(2)"));
    }

    #[test]
    fn renders_deadlines_table_with_countdowns() {
        let mut app = sample_app();
        app.active_tab = MainTab::Deadlines;
        app.deadlines_loaded = true;
        let text = render_to_string(&app, 140, 30);
        assert!(text.contains("Deadlines"));
        assert!(text.contains("Due (local)"));
        assert!(text.contains("Countdown"));
        assert!(text.contains("OVERDUE"));
        assert!(text.contains("in 1d 23h"));
        assert!(text.contains("Overdue Task"));
        assert!(text.contains("Upcoming Task"));
    }

    #[test]
    fn renders_announcements_and_loading_states() {
        let mut app = sample_app();
        app.active_tab = MainTab::Announcements;
        app.announcements_loaded = true;
        let text = render_to_string(&app, 120, 30);
        assert!(text.contains("Announcements"));
        assert!(text.contains("Welcome announcement"));
        assert!(text.contains("Staff"));

        let loading = App::new(UserInfo::default());
        let text = render_to_string(&loading, 80, 24);
        assert!(text.contains("Courses"));
        assert!(text.contains("No courses available."));

        let mut deadlines = App::new(UserInfo::default());
        deadlines.active_tab = MainTab::Deadlines;
        deadlines.loading_deadlines = true;
        let text = render_to_string(&deadlines, 80, 24);
        assert!(text.contains("Loading deadlines"));
    }

    #[test]
    fn renders_search_preview_and_help_overlays() {
        let mut app = sample_app();
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('/'),
            crossterm::event::KeyModifiers::NONE,
        ));
        app.search_active = true;
        app.search_query = "alg".to_string();
        let text = render_to_string(&app, 120, 30);
        assert!(text.contains("/ alg_"));
        assert!(text.contains("Esc clear search"));

        app.search_active = false;
        app.preview = Some(Preview {
            title: "Homework 1".to_string(),
            lines: vec![
                "# Homework 1".to_string(),
                "Due date: soon".to_string(),
                "Body line for preview".to_string(),
            ],
            attachments: vec![FileAttachment {
                name: "task.pdf".to_string(),
                url: "https://moodle.example.edu/pluginfile.php/1/task.pdf".to_string(),
                mime_type: Some("application/pdf".to_string()),
                size: Some(1024),
                subfolder: None,
            }],
            selected_attachment: 0,
            scroll: 0,
            loading: false,
            source: PreviewSource::Static,
        });
        let text = render_to_string(&app, 120, 30);
        assert!(text.contains("Homework 1"));
        assert!(text.contains("Body line for preview"));
        assert!(text.contains("Attachments (1)"));
        assert!(text.contains("▶ [1] task.pdf"));
        assert!(text.contains("d: download file"));
        assert!(text.contains("a: download all"));
        assert!(!text.contains("Tab: select file"));

        app.preview = None;
        app.help_open = true;
        let text = render_to_string(&app, 120, 40);
        assert!(text.contains("Help · Keybindings"));
        assert!(text.contains("Download selected resource/attachment"));
        assert!(text.contains("Preview: d / Enter"));
        assert!(text.contains("Preview: a / D"));
        assert!(text.contains("Preview: Tab / BackTab"));
        assert!(text.contains("Toggle help / quit"));
    }

    #[test]
    fn renders_assignment_preview_attachments_box_and_cycles_selection() {
        use crate::models::AssignmentDetail;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let mut app = sample_app();
        app.preview = Some(Preview {
            title: "Homework 1".to_string(),
            lines: vec!["Loading...".to_string()],
            attachments: Vec::new(),
            selected_attachment: 0,
            scroll: 0,
            loading: true,
            source: PreviewSource::Module { cmid: 102 },
        });
        app.handle_msg(crate::tui::app::AppMsg::ModuleDetailLoaded {
            cmid: 102,
            result: Ok(ModulePreview::Assignment(AssignmentDetail {
                cmid: 102,
                course_id: Some(1),
                title: "Homework 1".to_string(),
                url: "https://moodle.example.edu/mod/assign/view.php?id=102".to_string(),
                description: "Read the attached sheet.".to_string(),
                submission_status: Some("Not submitted".to_string()),
                grading_status: None,
                due_date: None,
                time_remaining: None,
                last_modified: None,
                status_rows: Default::default(),
                attachments: vec![
                    FileAttachment {
                        name: "Aufgabenblatt.pdf".to_string(),
                        url: "https://moodle.example.edu/pluginfile.php/1/Aufgabenblatt.pdf?forcedownload=1"
                            .to_string(),
                        mime_type: Some("application/pdf".to_string()),
                        size: Some(2048),
                        subfolder: None,
                    },
                    FileAttachment {
                        name: "hinweise.txt".to_string(),
                        url: "https://moodle.example.edu/pluginfile.php/1/hinweise.txt".to_string(),
                        mime_type: None,
                        size: Some(64),
                        subfolder: None,
                    },
                ],
            })),
        });

        let text = render_to_string(&app, 120, 34);
        assert!(text.contains("Attachments (2)"));
        assert!(text.contains("Read the attached sheet."));
        assert!(text.contains("▶ [1] Aufgabenblatt.pdf"));
        assert!(text.contains("[2] hinweise.txt"));
        assert!(text.contains("Tab: select file"));
        assert!(text.contains("a: download all"));
        assert!(text
            .lines()
            .any(|line| line.contains("▶") && line.contains("[1]") && line.contains("Aufgabenblatt.pdf")));

        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        let text = render_to_string(&app, 120, 34);
        assert!(text
            .lines()
            .any(|line| line.contains("▶") && line.contains("[2]") && line.contains("hinweise.txt")));

        let actions = app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
        assert!(matches!(
            actions.as_slice(),
            [crate::tui::app::Action::DownloadUrl { label, url }]
                if label == "hinweise.txt"
                    && url == "https://moodle.example.edu/pluginfile.php/1/hinweise.txt"
        ));

        let actions = app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
        assert!(matches!(
            actions.as_slice(),
            [crate::tui::app::Action::DownloadPreviewAll { files, .. }] if files.len() == 2
        ));

        app.preview.as_mut().unwrap().scroll = 10;
        let text = render_to_string(&app, 120, 34);
        assert!(text.contains("Attachments (2)"));
        assert!(text.contains("hinweise.txt"));

        for (width, height) in [(40, 12), (24, 8)] {
            let _ = render_to_string(&app, width, height);
        }
    }

    #[test]
    fn renders_module_preview_from_loaded_detail() {
        let mut app = sample_app();
        app.module_previews.insert(
            101,
            ModulePreview::Folder(crate::models::FolderDetail {
                cmid: 101,
                title: "Slides Folder".to_string(),
                url: "https://moodle.example.edu/mod/folder/view.php?id=101".to_string(),
                description: Some("All slides".to_string()),
                files: vec![FileAttachment {
                    name: "lecture.pdf".to_string(),
                    url: "https://moodle.example.edu/pluginfile.php/1/lecture.pdf".to_string(),
                    mime_type: None,
                    size: Some(4096),
                    subfolder: Some("week1".to_string()),
                }],
                download_zip_url: None,
            }),
        );
        app.focus = FocusPane::Modules;
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        ));
        let text = render_to_string(&app, 120, 30);
        assert!(text.contains("Slides Folder"));
        assert!(text.contains("lecture.pdf"));
        assert!(text.contains("week1/"));
    }

    #[test]
    fn renders_folder_browser_with_nested_subfolders_and_selection() {
        use crate::models::FolderDetail;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let detail = FolderDetail {
            cmid: 303,
            title: "Kapitel Ordner".to_string(),
            url: "https://moodle.example.edu/mod/folder/view.php?id=303".to_string(),
            description: Some("Nested folder material".to_string()),
            files: vec![
                FileAttachment {
                    name: "first.pdf".to_string(),
                    url: "https://moodle.example.edu/pluginfile.php/1/first.pdf".to_string(),
                    mime_type: None,
                    size: Some(1024),
                    subfolder: None,
                },
                FileAttachment {
                    name: "intro.pdf".to_string(),
                    url: "https://moodle.example.edu/pluginfile.php/1/intro.pdf".to_string(),
                    mime_type: None,
                    size: Some(2048),
                    subfolder: Some("Kapitel 1".to_string()),
                },
                FileAttachment {
                    name: "deep.pdf".to_string(),
                    url: "https://moodle.example.edu/pluginfile.php/1/deep.pdf".to_string(),
                    mime_type: None,
                    size: Some(4096),
                    subfolder: Some("Kapitel 2/Deep".to_string()),
                },
                FileAttachment {
                    name: "summary.pdf".to_string(),
                    url: "https://moodle.example.edu/pluginfile.php/1/summary.pdf".to_string(),
                    mime_type: None,
                    size: None,
                    subfolder: Some("Kapitel 2".to_string()),
                },
            ],
            download_zip_url: None,
        };
        let mut app = sample_app();
        app.course_details
            .get_mut(&1)
            .unwrap()
            .sections[0]
            .modules
            .push(module(303, "Kapitel Ordner", "folder"));
        app.module_previews
            .insert(303, ModulePreview::Folder(detail));
        app.focus = FocusPane::Modules;
        app.module_sel = 2;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));

        let text = render_to_string(&app, 140, 36);
        assert!(text.contains("Folder · Kapitel Ordner"));
        assert!(text.contains("4 files"));
        assert!(text.contains("Nested folder material"));
        assert!(text.contains("./"));
        assert!(text.contains("Kapitel 1/"));
        assert!(text.contains("Kapitel 2/"));
        assert!(text.contains("Kapitel 2/Deep/"));
        assert!(text.contains("first.pdf"));
        assert!(text.contains("1.0 KB"));
        assert!(text.contains("j/k: navigate"));
        assert!(text.contains("a: download all"));
        assert!(text
            .lines()
            .any(|line| line.contains('▶') && line.contains("first.pdf")));

        app.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        let text = render_to_string(&app, 140, 36);
        assert!(text
            .lines()
            .any(|line| line.contains('▶') && line.contains("deep.pdf")));

        for (width, height) in [(40, 12), (24, 8)] {
            let _ = render_to_string(&app, width, height);
        }
    }

    #[test]
    fn help_overlay_documents_folder_browser_controls() {
        let mut app = sample_app();
        app.help_open = true;
        let text = render_to_string(&app, 140, 40);
        assert!(text.contains("Folder: j/k, Up/Down"));
        assert!(text.contains("Folder: d / Enter"));
        assert!(text.contains("Folder: a / D"));
        assert!(text.contains("Folder: Esc / Backspace"));
    }

    #[test]
    fn renders_thread_preview_and_small_terminals_without_panics() {
        let mut app = sample_app();
        app.threads.insert(
            9,
            ForumDiscussionDetail {
                id: 9,
                subject: "Welcome announcement".to_string(),
                url: "https://moodle.example.edu/mod/forum/discuss.php?d=9".to_string(),
                posts: vec![ForumPost {
                    id: Some(1),
                    subject: "Welcome".to_string(),
                    author: Some("Staff".to_string()),
                    created: Some("Today".to_string()),
                    body_markdown: "Full announcement body".to_string(),
                    attachments: Vec::new(),
                }],
            },
        );
        app.active_tab = MainTab::Announcements;
        app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE,
        ));
        let text = render_to_string(&app, 120, 30);
        assert!(text.contains("Full announcement body"));

        for (width, height) in [(40, 12), (24, 8), (100, 30)] {
            for tab in [MainTab::Courses, MainTab::Deadlines, MainTab::Announcements] {
                let mut small = sample_app();
                small.active_tab = tab;
                small.preview = Some(Preview {
                    title: "Small".to_string(),
                    lines: vec!["line".to_string()],
                    attachments: Vec::new(),
                    selected_attachment: 0,
                    scroll: 0,
                    loading: false,
                    source: PreviewSource::Static,
                });
                small.help_open = true;
                let _ = render_to_string(&small, width, height);
            }
        }

        let mut helper_app = sample_app();
        helper_app.handle_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('/'),
            crossterm::event::KeyModifiers::NONE,
        ));
        helper_app.active_tab = MainTab::Courses;
        helper_app.course_filter = CourseFilter::InProgress;
        let _ = module_preview_attachments(&ModulePreview::Other(module(1, "x", "label")));
        let _ = module_badge("resource");
        let _ = render_to_string(&helper_app, 80, 24);
    }
}
