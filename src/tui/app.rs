//! State, keyboard handling, and background-message logic for the TUI.
//!
//! `App` is deliberately free of terminal I/O and network calls: handlers return
//! `Action` values that `tui::mod` executes in background tasks and report back
//! via `AppMsg`. This keeps the whole state machine unit-testable.

use crate::models::{
    AssignmentDetail, Course, CourseDetail, CourseModule, DeadlineEvent, FileAttachment,
    FolderDetail, ForumDiscussionDetail, ForumDiscussionSummary, PageDetail, Result as MoodleResult,
    SyncReport, UserInfo,
};
use chrono::{DateTime, Local, TimeZone};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MainTab {
    Courses,
    Deadlines,
    Announcements,
}

impl MainTab {
    pub fn title(self) -> &'static str {
        match self {
            MainTab::Courses => "Courses",
            MainTab::Deadlines => "Deadlines",
            MainTab::Announcements => "Announcements",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CourseFilter {
    InProgress,
    All,
}

impl CourseFilter {
    pub fn api_value(self) -> &'static str {
        match self {
            CourseFilter::InProgress => "inprogress",
            CourseFilter::All => "all",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            CourseFilter::InProgress => "inprogress",
            CourseFilter::All => "all",
        }
    }

    pub fn toggled(self) -> Self {
        match self {
            CourseFilter::InProgress => CourseFilter::All,
            CourseFilter::All => CourseFilter::InProgress,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusPane {
    Courses,
    Modules,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewSource {
    Module { cmid: u64 },
    Announcement { discussion_id: u64 },
    Static,
}

#[derive(Debug, Clone)]
pub struct Preview {
    pub title: String,
    pub lines: Vec<String>,
    pub attachments: Vec<FileAttachment>,
    pub selected_attachment: usize,
    pub scroll: u16,
    pub loading: bool,
    pub source: PreviewSource,
}

impl Preview {
    fn loading(title: String, source: PreviewSource) -> Self {
        Self {
            title,
            lines: vec!["Loading...".to_string()],
            attachments: Vec::new(),
            selected_attachment: 0,
            scroll: 0,
            loading: true,
            source,
        }
    }

    pub fn current_attachment(&self) -> Option<&FileAttachment> {
        if self.attachments.is_empty() {
            return None;
        }
        let idx = self
            .selected_attachment
            .min(self.attachments.len().saturating_sub(1));
        self.attachments.get(idx)
    }
}

#[derive(Debug, Clone)]
pub struct FolderBrowserState {
    pub detail: FolderDetail,
    pub selected: usize,
}

impl FolderBrowserState {
    pub fn new(detail: FolderDetail) -> Self {
        Self {
            detail,
            selected: 0,
        }
    }

    pub fn clamp_selection(&mut self) {
        let len = self.detail.files.len();
        self.selected = if len == 0 { 0 } else { self.selected.min(len - 1) };
    }

    pub fn selected_file(&self) -> Option<&FileAttachment> {
        self.detail.files.get(self.selected)
    }
}

#[derive(Debug, Clone)]
pub enum ModulePreview {
    Assignment(AssignmentDetail),
    Page(PageDetail),
    Folder(FolderDetail),
    Resource {
        module: CourseModule,
        attachment: Option<FileAttachment>,
    },
    Url {
        module: CourseModule,
        target: Option<String>,
    },
    Forum(Vec<ForumDiscussionSummary>),
    Other(CourseModule),
}

#[derive(Debug, Clone)]
pub enum Action {
    LoadCourses { filter: CourseFilter },
    LoadCourseDetail { course_id: u64 },
    LoadDeadlines,
    LoadAnnouncements,
    LoadModuleDetail {
        module: CourseModule,
        course_id: Option<u64>,
        course_name: Option<String>,
    },
    LoadAnnouncementThread { discussion_id: u64 },
    DownloadUrl { label: String, url: String },
    DownloadPreviewAll {
        label: String,
        files: Vec<FileAttachment>,
    },
    DownloadFolderAll {
        label: String,
        files: Vec<FileAttachment>,
        destination: std::path::PathBuf,
    },
    DownloadModule { label: String, module: CourseModule },
    SyncCourse { course_id: u64 },
}

#[derive(Debug)]
pub enum AppMsg {
    CoursesLoaded {
        filter: CourseFilter,
        result: MoodleResult<Vec<Course>>,
    },
    CourseDetailLoaded {
        course_id: u64,
        result: MoodleResult<CourseDetail>,
    },
    DeadlinesLoaded {
        result: MoodleResult<Vec<DeadlineEvent>>,
    },
    AnnouncementsLoaded {
        result: MoodleResult<Vec<ForumDiscussionSummary>>,
    },
    ModuleDetailLoaded {
        cmid: u64,
        result: MoodleResult<ModulePreview>,
    },
    ThreadLoaded {
        discussion_id: u64,
        result: MoodleResult<ForumDiscussionDetail>,
    },
    DownloadFinished {
        label: String,
        result: MoodleResult<(String, u64)>,
    },
    FolderDownloadFinished {
        label: String,
        destination: String,
        result: MoodleResult<(usize, u64)>,
    },
    SyncFinished {
        result: MoodleResult<SyncReport>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionTab {
    pub label: String,
    pub module_count: usize,
}

pub struct App {
    pub(crate) user: UserInfo,
    pub(crate) active_tab: MainTab,
    pub(crate) courses: Vec<Course>,
    pub(crate) course_filter: CourseFilter,
    pub(crate) search_query: String,
    pub(crate) search_active: bool,
    pub(crate) focus: FocusPane,
    pub(crate) course_sel: usize,
    pub(crate) section_tab: usize,
    pub(crate) module_sel: usize,
    pub(crate) course_details: HashMap<u64, CourseDetail>,
    pub(crate) course_errors: HashMap<u64, String>,
    pub(crate) in_flight_courses: HashSet<u64>,
    pub(crate) loading_courses: bool,
    pub(crate) deadlines: Vec<DeadlineEvent>,
    pub(crate) deadline_sel: usize,
    pub(crate) deadlines_loaded: bool,
    pub(crate) loading_deadlines: bool,
    pub(crate) announcements: Vec<ForumDiscussionSummary>,
    pub(crate) announcement_sel: usize,
    pub(crate) announcements_loaded: bool,
    pub(crate) loading_announcements: bool,
    pub(crate) module_previews: HashMap<u64, ModulePreview>,
    pub(crate) threads: HashMap<u64, ForumDiscussionDetail>,
    pub(crate) folder_browser: Option<FolderBrowserState>,
    pub(crate) preview: Option<Preview>,
    pub(crate) help_open: bool,
    pub(crate) status: String,
    pub(crate) status_until: Option<Instant>,
    pub(crate) tick_count: u64,
    pub(crate) quit: bool,
}

impl App {
    pub fn new(user: UserInfo) -> Self {
        Self {
            user,
            active_tab: MainTab::Courses,
            courses: Vec::new(),
            course_filter: CourseFilter::InProgress,
            search_query: String::new(),
            search_active: false,
            focus: FocusPane::Courses,
            course_sel: 0,
            section_tab: 0,
            module_sel: 0,
            course_details: HashMap::new(),
            course_errors: HashMap::new(),
            in_flight_courses: HashSet::new(),
            loading_courses: false,
            deadlines: Vec::new(),
            deadline_sel: 0,
            deadlines_loaded: false,
            loading_deadlines: false,
            announcements: Vec::new(),
            announcement_sel: 0,
            announcements_loaded: false,
            loading_announcements: false,
            module_previews: HashMap::new(),
            threads: HashMap::new(),
            folder_browser: None,
            preview: None,
            help_open: false,
            status: String::new(),
            status_until: None,
            tick_count: 0,
            quit: false,
        }
    }

    pub fn initial_actions(&mut self) -> Vec<Action> {
        self.load_courses_actions()
    }

    pub fn should_quit(&self) -> bool {
        self.quit
    }

    pub fn on_tick(&mut self) {
        self.tick_count = self.tick_count.wrapping_add(1);
        if let Some(until) = self.status_until {
            if Instant::now() >= until {
                self.status.clear();
                self.status_until = None;
            }
        }
    }

    pub fn spinner(&self) -> &'static str {
        const FRAMES: [&str; 8] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧"];
        FRAMES[(self.tick_count as usize / 2) % FRAMES.len()]
    }

    pub fn set_status(&mut self, message: impl Into<String>) {
        self.status = message.into().replace('\n', " ");
        self.status_until = Some(Instant::now() + Duration::from_secs(8));
    }

    fn load_courses_actions(&mut self) -> Vec<Action> {
        self.loading_courses = true;
        vec![Action::LoadCourses {
            filter: self.course_filter,
        }]
    }

    // ---- derived view data -------------------------------------------------

    pub(crate) fn filtered_course_indices(&self) -> Vec<usize> {
        let query = self.search_query.trim().to_lowercase();
        self.courses
            .iter()
            .enumerate()
            .filter(|(_, course)| {
                query.is_empty()
                    || course.fullname.to_lowercase().contains(&query)
                    || course.shortname.to_lowercase().contains(&query)
                    || course
                        .category
                        .as_deref()
                        .is_some_and(|c| c.to_lowercase().contains(&query))
            })
            .map(|(i, _)| i)
            .collect()
    }

    pub(crate) fn selected_course(&self) -> Option<&Course> {
        let indices = self.filtered_course_indices();
        let index = *indices.get(self.course_sel)?;
        self.courses.get(index)
    }

    pub(crate) fn active_course_detail(&self) -> Option<&CourseDetail> {
        let id = self.selected_course()?.id;
        self.course_details.get(&id)
    }

    pub(crate) fn active_sections(&self) -> &[crate::models::CourseSection] {
        self.active_course_detail()
            .map(|d| d.sections.as_slice())
            .unwrap_or(&[])
    }

    pub(crate) fn active_section(&self) -> Option<&crate::models::CourseSection> {
        let sections = self.active_sections();
        if sections.is_empty() {
            return None;
        }
        sections.get(self.section_tab.min(sections.len() - 1))
    }

    pub(crate) fn active_section_modules(&self) -> &[CourseModule] {
        self.active_section()
            .map(|s| s.modules.as_slice())
            .unwrap_or(&[])
    }

    pub(crate) fn selected_module(&self) -> Option<&CourseModule> {
        self.active_section_modules().get(self.module_sel)
    }

    #[allow(dead_code)]
    pub(crate) fn active_section_tabs(&self) -> Vec<SectionTab> {
        self.active_course_detail()
            .map(section_tabs_for)
            .unwrap_or_default()
    }

    fn clamp_course_sel(&mut self) {
        let len = self.filtered_course_indices().len();
        self.course_sel = if len == 0 { 0 } else { self.course_sel.min(len - 1) };
    }

    fn clamp_module_sel(&mut self) {
        let len = self.active_section_modules().len();
        self.module_sel = if len == 0 { 0 } else { self.module_sel.min(len - 1) };
    }

    fn clamp_deadline_sel(&mut self) {
        let len = self.deadlines.len();
        self.deadline_sel = if len == 0 { 0 } else { self.deadline_sel.min(len - 1) };
    }

    fn clamp_announcement_sel(&mut self) {
        let len = self.announcements.len();
        self.announcement_sel = if len == 0 {
            0
        } else {
            self.announcement_sel.min(len - 1)
        };
    }

    // ---- actions & messages ------------------------------------------------

    pub fn handle_msg(&mut self, msg: AppMsg) -> Vec<Action> {
        match msg {
            AppMsg::CoursesLoaded { filter, result } => {
                self.loading_courses = false;
                if filter != self.course_filter {
                    return Vec::new();
                }
                match result {
                    Ok(courses) => {
                        let previous_id = self.selected_course().map(|c| c.id);
                        self.courses = courses;
                        let indices = self.filtered_course_indices();
                        self.course_sel = previous_id
                            .and_then(|pid| {
                                indices
                                    .iter()
                                    .position(|&i| self.courses.get(i).is_some_and(|c| c.id == pid))
                            })
                            .unwrap_or(0);
                        self.clamp_course_sel();
                        self.section_tab = 0;
                        self.module_sel = 0;
                        if self.courses.is_empty() {
                            self.set_status("No courses found for this filter.");
                        }
                        self.ensure_course_detail_for_selected()
                    }
                    Err(err) => {
                        self.set_status(format!("Failed to load courses: {err}"));
                        Vec::new()
                    }
                }
            }
            AppMsg::CourseDetailLoaded { course_id, result } => {
                self.in_flight_courses.remove(&course_id);
                match result {
                    Ok(detail) => {
                        self.course_errors.remove(&course_id);
                        self.course_details.insert(course_id, detail);
                        if self.selected_course().map(|c| c.id) == Some(course_id) {
                            let section_count = self.active_sections().len();
                            if self.section_tab >= section_count {
                                self.section_tab = 0;
                            }
                            self.clamp_module_sel();
                        }
                        Vec::new()
                    }
                    Err(err) => {
                        let message = err.to_string();
                        self.course_errors.insert(course_id, message.clone());
                        if self.selected_course().map(|c| c.id) == Some(course_id) {
                            self.set_status(format!("Failed to load course: {message}"));
                        }
                        Vec::new()
                    }
                }
            }
            AppMsg::DeadlinesLoaded { result } => {
                self.loading_deadlines = false;
                match result {
                    Ok(events) => {
                        self.deadlines = events;
                        self.deadlines_loaded = true;
                        self.clamp_deadline_sel();
                    }
                    Err(err) => self.set_status(format!("Failed to load deadlines: {err}")),
                }
                Vec::new()
            }
            AppMsg::AnnouncementsLoaded { result } => {
                self.loading_announcements = false;
                match result {
                    Ok(items) => {
                        self.announcements = items;
                        self.announcements_loaded = true;
                        self.clamp_announcement_sel();
                    }
                    Err(err) => self.set_status(format!("Failed to load announcements: {err}")),
                }
                Vec::new()
            }
            AppMsg::ModuleDetailLoaded { cmid, result } => {
                match result {
                    Ok(detail) => {
                        let stored = detail.clone();
                        self.module_previews.insert(cmid, detail);
                        let matching_preview = self
                            .preview
                            .as_ref()
                            .is_some_and(|p| p.source == (PreviewSource::Module { cmid }));
                        if matching_preview {
                            if let ModulePreview::Folder(folder) = &stored {
                                self.preview = None;
                                self.folder_browser = Some(FolderBrowserState::new(folder.clone()));
                                self.set_status(format!(
                                    "Folder opened: {} file(s)",
                                    folder.files.len()
                                ));
                            } else if let Some(preview) = self.preview.as_mut() {
                                let base_title = preview.title.clone();
                                let title = preview_title(&base_title, &stored);
                                let (lines, attachments) = module_preview_content(&stored);
                                *preview = Preview {
                                    title,
                                    lines,
                                    attachments,
                                    selected_attachment: 0,
                                    scroll: 0,
                                    loading: false,
                                    source: PreviewSource::Module { cmid },
                                };
                            }
                        }
                    }
                    Err(err) => {
                        if let Some(preview) = self.preview.as_mut() {
                            if preview.source == (PreviewSource::Module { cmid }) {
                                preview.loading = false;
                                preview.lines = vec![
                                    "Failed to load detail.".to_string(),
                                    String::new(),
                                    err.to_string(),
                                ];
                                preview.attachments.clear();
                                preview.selected_attachment = 0;
                            }
                        }
                        self.set_status(format!("Detail error: {err}"));
                    }
                }
                Vec::new()
            }
            AppMsg::ThreadLoaded {
                discussion_id,
                result,
            } => {
                match result {
                    Ok(detail) => {
                        let stored = detail.clone();
                        self.threads.insert(discussion_id, detail);
                        if let Some(preview) = self.preview.as_mut() {
                            if preview.source == (PreviewSource::Announcement { discussion_id }) {
                                let base_title = preview.title.clone();
                                let title = if stored.subject.trim().is_empty() {
                                    base_title
                                } else {
                                    stored.subject.clone()
                                };
                                let (lines, attachments) = thread_preview_content(&stored);
                                *preview = Preview {
                                    title,
                                    lines,
                                    attachments,
                                    selected_attachment: 0,
                                    scroll: 0,
                                    loading: false,
                                    source: PreviewSource::Announcement { discussion_id },
                                };
                            }
                        }
                    }
                    Err(err) => {
                        if let Some(preview) = self.preview.as_mut() {
                            if preview.source == (PreviewSource::Announcement { discussion_id }) {
                                preview.loading = false;
                                preview.lines = vec![
                                    "Failed to load discussion.".to_string(),
                                    String::new(),
                                    err.to_string(),
                                ];
                                preview.attachments.clear();
                                preview.selected_attachment = 0;
                            }
                        }
                        self.set_status(format!("Discussion error: {err}"));
                    }
                }
                Vec::new()
            }
            AppMsg::DownloadFinished { label, result } => {
                match result {
                    Ok((path, bytes)) => self.set_status(format!(
                        "Downloaded {label} -> {path} ({})",
                        format_bytes(bytes)
                    )),
                    Err(err) => self.set_status(format!("Download failed: {err}")),
                }
                Vec::new()
            }
            AppMsg::FolderDownloadFinished {
                label,
                destination,
                result,
            } => {
                match result {
                    Ok((count, bytes)) => self.set_status(format!(
                        "Downloaded {count} file(s) from {label} -> {destination} ({})",
                        format_bytes(bytes)
                    )),
                    Err(err) => self.set_status(format!("Folder download failed: {err}")),
                }
                Vec::new()
            }
            AppMsg::SyncFinished { result } => {
                match result {
                    Ok(report) => {
                        let failed = if report.failed > 0 {
                            format!(", {} failed", report.failed)
                        } else {
                            String::new()
                        };
                        self.set_status(format!(
                            "Synced {}: {} downloaded, {} written, {} skipped{}",
                            report.course_name,
                            report.downloaded,
                            report.written,
                            report.skipped,
                            failed
                        ));
                    }
                    Err(err) => self.set_status(format!("Sync failed: {err}")),
                }
                Vec::new()
            }
        }
    }

    // ---- keyboard handling -------------------------------------------------

    pub fn handle_key(&mut self, key: KeyEvent) -> Vec<Action> {
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
        {
            self.quit = true;
            return Vec::new();
        }
        if self.help_open {
            match key.code {
                KeyCode::Char('?') | KeyCode::Esc => self.help_open = false,
                KeyCode::Char('q') => self.quit = true,
                _ => {}
            }
            return Vec::new();
        }
        if self.folder_browser.is_some() {
            return self.handle_folder_key(key);
        }
        if self.search_active {
            return self.handle_search_key(key);
        }
        if self.preview.is_some() {
            return self.handle_preview_key(key);
        }
        match key.code {
            KeyCode::Char('q') => {
                self.quit = true;
                Vec::new()
            }
            KeyCode::Char('?') => {
                self.help_open = true;
                Vec::new()
            }
            KeyCode::Char('1') => self.switch_tab(MainTab::Courses),
            KeyCode::Char('2') => self.switch_tab(MainTab::Deadlines),
            KeyCode::Char('3') => self.switch_tab(MainTab::Announcements),
            KeyCode::Char('r') => self.refresh_current_tab(),
            KeyCode::Char('/') => {
                let mut actions = if self.active_tab != MainTab::Courses {
                    self.switch_tab(MainTab::Courses)
                } else {
                    Vec::new()
                };
                self.search_active = true;
                self.search_query.clear();
                self.focus = FocusPane::Courses;
                actions.extend(self.reset_course_selection_after_filter_change());
                actions
            }
            KeyCode::Char('f') if self.active_tab == MainTab::Courses => {
                self.course_filter = self.course_filter.toggled();
                self.courses.clear();
                self.course_sel = 0;
                self.section_tab = 0;
                self.module_sel = 0;
                self.set_status(format!("Course filter: {}", self.course_filter.label()));
                self.load_courses_actions()
            }
            KeyCode::Char('s') => self.sync_selected_course(),
            KeyCode::Char('d') => self.start_download(),
            KeyCode::Tab if self.active_tab == MainTab::Courses => {
                self.focus = match self.focus {
                    FocusPane::Courses => FocusPane::Modules,
                    FocusPane::Modules => FocusPane::Courses,
                };
                Vec::new()
            }
            KeyCode::Char('j') | KeyCode::Down => self.move_selection(1),
            KeyCode::Char('k') | KeyCode::Up => self.move_selection(-1),
            KeyCode::Char('h') | KeyCode::Left | KeyCode::Char('[') | KeyCode::Char('{') => {
                self.cycle_section(-1)
            }
            KeyCode::Char('l') | KeyCode::Right | KeyCode::Char(']') | KeyCode::Char('}') => {
                self.cycle_section(1)
            }
            KeyCode::Enter => self.open_selected(),
            KeyCode::Esc => {
                if self.active_tab == MainTab::Courses && !self.search_query.is_empty() {
                    self.search_query.clear();
                    return self.reset_course_selection_after_filter_change();
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn handle_search_key(&mut self, key: KeyEvent) -> Vec<Action> {
        match key.code {
            KeyCode::Esc => {
                self.search_active = false;
                self.search_query.clear();
                self.reset_course_selection_after_filter_change()
            }
            KeyCode::Enter => {
                self.search_active = false;
                Vec::new()
            }
            KeyCode::Backspace => {
                self.search_query.pop();
                self.reset_course_selection_after_filter_change()
            }
            KeyCode::Char(c)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.search_query.push(c);
                self.reset_course_selection_after_filter_change()
            }
            _ => Vec::new(),
        }
    }

    fn handle_folder_key(&mut self, key: KeyEvent) -> Vec<Action> {
        match key.code {
            KeyCode::Esc | KeyCode::Backspace => {
                self.folder_browser = None;
                Vec::new()
            }
            KeyCode::Char('q') => {
                self.quit = true;
                Vec::new()
            }
            KeyCode::Char('?') => {
                self.help_open = true;
                Vec::new()
            }
            KeyCode::Char('j') | KeyCode::Down => {
                self.move_folder_selection(1);
                Vec::new()
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.move_folder_selection(-1);
                Vec::new()
            }
            KeyCode::Char('g') | KeyCode::Home => {
                self.jump_folder_selection(false);
                Vec::new()
            }
            KeyCode::Char('G') | KeyCode::End => {
                self.jump_folder_selection(true);
                Vec::new()
            }
            KeyCode::Char('d') | KeyCode::Enter => self.download_selected_folder_file(),
            KeyCode::Char('a') | KeyCode::Char('D') => self.download_all_folder_files(),
            _ => Vec::new(),
        }
    }

    fn move_folder_selection(&mut self, delta: isize) {
        let len = self
            .folder_browser
            .as_ref()
            .map(|b| b.detail.files.len())
            .unwrap_or(0);
        if let Some(browser) = self.folder_browser.as_mut() {
            browser.selected = move_index(browser.selected, delta, len);
        }
    }

    fn jump_folder_selection(&mut self, to_end: bool) {
        if let Some(browser) = self.folder_browser.as_mut() {
            let len = browser.detail.files.len();
            browser.selected = if len == 0 {
                0
            } else if to_end {
                len - 1
            } else {
                0
            };
        }
    }

    fn download_selected_folder_file(&mut self) -> Vec<Action> {
        let Some(file) = self
            .folder_browser
            .as_ref()
            .and_then(|b| b.selected_file().cloned())
        else {
            self.set_status("No file selected in folder.");
            return Vec::new();
        };
        if file.url.trim().is_empty() {
            self.set_status(format!("File '{}' has no download URL.", file.name));
            return Vec::new();
        }
        self.set_status(format!("Downloading {} ...", file.name));
        vec![Action::DownloadUrl {
            label: file.name,
            url: file.url,
        }]
    }

    fn download_all_folder_files(&mut self) -> Vec<Action> {
        let Some(browser) = self.folder_browser.as_ref() else {
            return Vec::new();
        };
        if browser.detail.files.is_empty() {
            self.set_status("Folder has no files to download.");
            return Vec::new();
        }
        let label = browser.detail.title.clone();
        let files = browser.detail.files.clone();
        let destination = crate::config::default_download_dir()
            .join(crate::sync::sanitize_name(&label, 100, "folder"));
        self.set_status(format!(
            "Downloading {} file(s) from '{}' -> {} ...",
            files.len(),
            label,
            destination.display()
        ));
        vec![Action::DownloadFolderAll {
            label,
            files,
            destination,
        }]
    }

    fn handle_preview_key(&mut self, key: KeyEvent) -> Vec<Action> {
        let has_attachments = self
            .preview
            .as_ref()
            .is_some_and(|preview| !preview.attachments.is_empty());
        match key.code {
            KeyCode::Esc | KeyCode::Backspace => {
                self.preview = None;
                Vec::new()
            }
            KeyCode::Char('q') => {
                self.quit = true;
                Vec::new()
            }
            KeyCode::Char('?') => {
                self.help_open = true;
                Vec::new()
            }
            KeyCode::Char('j') | KeyCode::Down => {
                self.scroll_preview(1);
                Vec::new()
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.scroll_preview(-1);
                Vec::new()
            }
            KeyCode::PageDown | KeyCode::Char(' ') => {
                self.scroll_preview(10);
                Vec::new()
            }
            KeyCode::PageUp => {
                self.scroll_preview(-10);
                Vec::new()
            }
            KeyCode::Home => {
                if let Some(preview) = self.preview.as_mut() {
                    preview.scroll = 0;
                }
                Vec::new()
            }
            KeyCode::End => {
                if let Some(preview) = self.preview.as_mut() {
                    preview.scroll = preview.lines.len().min(u16::MAX as usize) as u16;
                }
                Vec::new()
            }
            KeyCode::Char('d') if has_attachments => self.download_selected_preview_attachment(),
            KeyCode::Enter if has_attachments => self.download_selected_preview_attachment(),
            KeyCode::Char('a') | KeyCode::Char('D') if has_attachments => {
                self.download_all_preview_attachments()
            }
            KeyCode::Tab | KeyCode::Char(']') | KeyCode::Char('n') if has_attachments => {
                self.cycle_preview_attachment(1);
                Vec::new()
            }
            KeyCode::BackTab | KeyCode::Char('[') | KeyCode::Char('p') if has_attachments => {
                self.cycle_preview_attachment(-1);
                Vec::new()
            }
            KeyCode::Char('d') => self.start_download(),
            KeyCode::Char('s') => self.sync_selected_course(),
            _ => Vec::new(),
        }
    }

    fn cycle_preview_attachment(&mut self, delta: isize) {
        if let Some(preview) = self.preview.as_mut() {
            let len = preview.attachments.len();
            if len == 0 {
                preview.selected_attachment = 0;
                return;
            }
            let current = preview.selected_attachment.min(len - 1) as isize;
            preview.selected_attachment = (current + delta).rem_euclid(len as isize) as usize;
        }
    }

    fn download_selected_preview_attachment(&mut self) -> Vec<Action> {
        let Some(preview) = self.preview.as_ref() else {
            return Vec::new();
        };
        let Some(attachment) = preview.current_attachment().cloned() else {
            self.set_status("No attachment selected in preview.");
            return Vec::new();
        };
        if attachment.url.trim().is_empty() {
            self.set_status(format!("File '{}' has no download URL.", attachment.name));
            return Vec::new();
        }
        self.set_status(format!("Downloading {} ...", attachment.name));
        vec![Action::DownloadUrl {
            label: attachment.name,
            url: attachment.url,
        }]
    }

    fn download_all_preview_attachments(&mut self) -> Vec<Action> {
        let Some(preview) = self.preview.as_ref() else {
            return Vec::new();
        };
        if preview.attachments.is_empty() {
            self.set_status("Preview has no attachments to download.");
            return Vec::new();
        }
        let label = preview.title.clone();
        let files: Vec<FileAttachment> = preview
            .attachments
            .iter()
            .filter(|file| !file.url.trim().is_empty())
            .cloned()
            .collect();
        if files.is_empty() {
            self.set_status("Preview attachments have no download URLs.");
            return Vec::new();
        }
        self.set_status(format!(
            "Downloading {} attachment(s) from '{}' ...",
            files.len(),
            label
        ));
        vec![Action::DownloadPreviewAll { label, files }]
    }

    fn scroll_preview(&mut self, delta: isize) {
        if let Some(preview) = self.preview.as_mut() {
            preview.scroll = if delta >= 0 {
                preview.scroll.saturating_add(delta as u16)
            } else {
                preview.scroll.saturating_sub((-delta) as u16)
            };
        }
    }

    fn reset_course_selection_after_filter_change(&mut self) -> Vec<Action> {
        self.course_sel = 0;
        self.section_tab = 0;
        self.module_sel = 0;
        self.clamp_course_sel();
        self.ensure_course_detail_for_selected()
    }

    fn ensure_course_detail_for_selected(&mut self) -> Vec<Action> {
        let Some(course) = self.selected_course() else {
            return Vec::new();
        };
        let id = course.id;
        if self.course_details.contains_key(&id)
            || self.in_flight_courses.contains(&id)
            || self.course_errors.contains_key(&id)
        {
            return Vec::new();
        }
        self.in_flight_courses.insert(id);
        vec![Action::LoadCourseDetail { course_id: id }]
    }

    fn switch_tab(&mut self, tab: MainTab) -> Vec<Action> {
        if self.active_tab == tab {
            return Vec::new();
        }
        self.active_tab = tab;
        self.search_active = false;
        match tab {
            MainTab::Courses => self.ensure_course_detail_for_selected(),
            MainTab::Deadlines => {
                if !self.deadlines_loaded && !self.loading_deadlines {
                    self.loading_deadlines = true;
                    vec![Action::LoadDeadlines]
                } else {
                    Vec::new()
                }
            }
            MainTab::Announcements => {
                if !self.announcements_loaded && !self.loading_announcements {
                    self.loading_announcements = true;
                    vec![Action::LoadAnnouncements]
                } else {
                    Vec::new()
                }
            }
        }
    }

    fn refresh_current_tab(&mut self) -> Vec<Action> {
        match self.active_tab {
            MainTab::Courses => {
                self.course_errors.clear();
                self.set_status("Refreshing courses...");
                self.load_courses_actions()
            }
            MainTab::Deadlines => {
                self.loading_deadlines = true;
                self.set_status("Refreshing deadlines...");
                vec![Action::LoadDeadlines]
            }
            MainTab::Announcements => {
                self.loading_announcements = true;
                self.set_status("Refreshing announcements...");
                vec![Action::LoadAnnouncements]
            }
        }
    }

    fn move_selection(&mut self, delta: isize) -> Vec<Action> {
        match self.active_tab {
            MainTab::Courses => match self.focus {
                FocusPane::Courses => {
                    let len = self.filtered_course_indices().len();
                    let next = move_index(self.course_sel, delta, len);
                    if next != self.course_sel {
                        self.course_sel = next;
                        self.section_tab = 0;
                        self.module_sel = 0;
                        return self.ensure_course_detail_for_selected();
                    }
                    Vec::new()
                }
                FocusPane::Modules => {
                    let len = self.active_section_modules().len();
                    self.module_sel = move_index(self.module_sel, delta, len);
                    Vec::new()
                }
            },
            MainTab::Deadlines => {
                self.deadline_sel = move_index(self.deadline_sel, delta, self.deadlines.len());
                Vec::new()
            }
            MainTab::Announcements => {
                self.announcement_sel =
                    move_index(self.announcement_sel, delta, self.announcements.len());
                Vec::new()
            }
        }
    }

    fn cycle_section(&mut self, delta: isize) -> Vec<Action> {
        if self.active_tab != MainTab::Courses {
            return Vec::new();
        }
        let len = self.active_sections().len();
        if len == 0 {
            self.section_tab = 0;
            return Vec::new();
        }
        self.section_tab = ((self.section_tab as isize + delta).rem_euclid(len as isize)) as usize;
        self.module_sel = 0;
        Vec::new()
    }

    fn open_selected(&mut self) -> Vec<Action> {
        match self.active_tab {
            MainTab::Courses => {
                if self.focus == FocusPane::Courses {
                    let actions = self.ensure_course_detail_for_selected();
                    if self.active_course_detail().is_some() || !actions.is_empty() {
                        self.focus = FocusPane::Modules;
                    }
                    actions
                } else {
                    self.open_selected_module()
                }
            }
            MainTab::Deadlines => self.open_selected_deadline(),
            MainTab::Announcements => self.open_selected_announcement(),
        }
    }

    fn open_selected_module(&mut self) -> Vec<Action> {
        let Some(module) = self.selected_module().cloned() else {
            self.set_status("No module selected.");
            return Vec::new();
        };
        let course = self.selected_course().map(|c| (c.id, c.fullname.clone()));
        if let Some(detail) = self.module_previews.get(&module.cmid).cloned() {
            if let ModulePreview::Folder(folder) = detail {
                self.preview = None;
                self.folder_browser = Some(FolderBrowserState::new(folder));
                return Vec::new();
            }
            self.preview = Some(preview_from_module_detail(&module.name, &detail));
            return Vec::new();
        }
        self.preview = Some(Preview::loading(
            module.name.clone(),
            PreviewSource::Module { cmid: module.cmid },
        ));
        vec![Action::LoadModuleDetail {
            module,
            course_id: course.as_ref().map(|(id, _)| *id),
            course_name: course.map(|(_, name)| name),
        }]
    }

    fn open_selected_deadline(&mut self) -> Vec<Action> {
        let Some(event) = self.deadlines.get(self.deadline_sel).cloned() else {
            self.set_status("No deadline selected.");
            return Vec::new();
        };
        let is_assignment = event.modname.as_deref() == Some("assign")
            || event
                .url
                .as_deref()
                .is_some_and(|u| u.contains("/mod/assign/"));
        if is_assignment {
            if let Some(cmid) = event.cmid {
                if let Some(detail) = self.module_previews.get(&cmid).cloned() {
                    self.preview = Some(preview_from_module_detail(&event.name, &detail));
                    return Vec::new();
                }
                self.preview = Some(Preview::loading(
                    event.name.clone(),
                    PreviewSource::Module { cmid },
                ));
                let module = CourseModule {
                    cmid,
                    name: event.name.clone(),
                    modname: "assign".to_string(),
                    url: event
                        .url
                        .clone()
                        .or_else(|| event.action_url.clone())
                        .unwrap_or_default(),
                    description: event.description.clone(),
                    visible: true,
                    files: Vec::new(),
                };
                return vec![Action::LoadModuleDetail {
                    module,
                    course_id: event.course_id,
                    course_name: event.course_name.clone(),
                }];
            }
        }
        self.preview = Some(preview_from_deadline(&event));
        Vec::new()
    }

    fn open_selected_announcement(&mut self) -> Vec<Action> {
        let Some(item) = self.announcements.get(self.announcement_sel).cloned() else {
            self.set_status("No announcement selected.");
            return Vec::new();
        };
        if let Some(detail) = self.threads.get(&item.id).cloned() {
            self.preview = Some(preview_from_thread(&item.subject, &detail));
            return Vec::new();
        }
        self.preview = Some(Preview::loading(
            item.subject.clone(),
            PreviewSource::Announcement {
                discussion_id: item.id,
            },
        ));
        vec![Action::LoadAnnouncementThread {
            discussion_id: item.id,
        }]
    }

    fn sync_selected_course(&mut self) -> Vec<Action> {
        if self.active_tab != MainTab::Courses {
            self.set_status("Sync is available on the Courses tab.");
            return Vec::new();
        }
        let Some(course) = self.selected_course().cloned() else {
            self.set_status("No course selected for sync.");
            return Vec::new();
        };
        self.set_status(format!("Syncing {} into ./courses ...", course.fullname));
        vec![Action::SyncCourse {
            course_id: course.id,
        }]
    }

    fn start_download(&mut self) -> Vec<Action> {
        let preview_attachment = self
            .preview
            .as_ref()
            .and_then(|preview| preview.current_attachment().cloned());
        if let Some(att) = preview_attachment {
            self.set_status(format!("Downloading {} ...", att.name));
            return vec![Action::DownloadUrl {
                label: att.name.clone(),
                url: att.url.clone(),
            }];
        }
        if self.active_tab == MainTab::Courses {
            if let Some(module) = self.selected_module().cloned() {
                let cached_attachment = self
                    .module_previews
                    .get(&module.cmid)
                    .and_then(|detail| module_preview_attachments(detail).first().cloned());
                if let Some(att) = cached_attachment {
                    self.set_status(format!("Downloading {} ...", att.name));
                    return vec![Action::DownloadUrl {
                        label: att.name.clone(),
                        url: att.url.clone(),
                    }];
                }
                if let Some(att) = module.files.first() {
                    self.set_status(format!("Downloading {} ...", att.name));
                    return vec![Action::DownloadUrl {
                        label: att.name.clone(),
                        url: att.url.clone(),
                    }];
                }
                if module.modname == "resource" {
                    self.set_status(format!("Resolving {} ...", module.name));
                    return vec![Action::DownloadModule {
                        label: module.name.clone(),
                        module,
                    }];
                }
                self.set_status(format!("No downloadable file for '{}'.", module.name));
                return Vec::new();
            }
        }
        self.set_status("No downloadable resource selected.");
        Vec::new()
    }
}

// ---- pure helpers ----------------------------------------------------------

pub fn move_index(current: usize, delta: isize, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    let cur = current.min(len - 1) as isize;
    (cur + delta).clamp(0, len as isize - 1) as usize
}

pub fn section_tabs_for(detail: &CourseDetail) -> Vec<SectionTab> {
    detail
        .sections
        .iter()
        .map(|section| {
            let fallback = if section.section_num == 0 {
                "Allgemeines".to_string()
            } else {
                format!("V{}", section.section_num)
            };
            let label = if section.name.trim().is_empty() {
                fallback
            } else {
                section.name.trim().to_string()
            };
            SectionTab {
                label,
                module_count: section.modules.len(),
            }
        })
        .collect()
}

pub fn format_local_datetime(ts: i64) -> String {
    match Local.timestamp_opt(ts, 0).single() {
        Some(dt) => dt.format("%a, %d %b, %H:%M %Z").to_string(),
        None => format!("unix {ts}"),
    }
}

pub fn parse_rfc3339_ts(raw: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|dt| dt.timestamp())
}

pub fn deadline_due_ts(event: &DeadlineEvent) -> Option<i64> {
    event
        .due_timestamp
        .or_else(|| event.due_at.as_deref().and_then(parse_rfc3339_ts))
}

pub fn deadline_due_local(event: &DeadlineEvent) -> String {
    match deadline_due_ts(event) {
        Some(ts) => format_local_datetime(ts),
        None => match event.due_at.as_deref() {
            Some(raw) if !raw.trim().is_empty() => raw.to_string(),
            _ => "No due date".to_string(),
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CountdownKind {
    Normal,
    Soon,
    Overdue,
}

pub fn countdown_for(now_ts: i64, due_ts: Option<i64>) -> (String, CountdownKind) {
    let Some(due) = due_ts else {
        return ("—".to_string(), CountdownKind::Normal);
    };
    let diff = due - now_ts;
    if diff <= 0 {
        return ("OVERDUE".to_string(), CountdownKind::Overdue);
    }
    let kind = if diff < 48 * 3600 {
        CountdownKind::Soon
    } else {
        CountdownKind::Normal
    };
    let days = diff / 86400;
    let hours = (diff % 86400) / 3600;
    let minutes = (diff % 3600) / 60;
    let text = if days > 0 {
        format!("in {days}d {hours}h")
    } else if hours > 0 {
        if minutes > 0 {
            format!("in {hours}h {minutes}m")
        } else {
            format!("in {hours}h")
        }
    } else if minutes > 0 {
        format!("in {minutes}m")
    } else {
        "in <1m".to_string()
    };
    (text, kind)
}

pub fn deadline_countdown(event: &DeadlineEvent, now_ts: i64) -> (String, CountdownKind) {
    if event.overdue {
        return ("OVERDUE".to_string(), CountdownKind::Overdue);
    }
    countdown_for(now_ts, deadline_due_ts(event))
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if (bytes as f64) < MB {
        format!("{:.1} KB", bytes as f64 / KB)
    } else {
        format!("{:.1} MB", bytes as f64 / MB)
    }
}

fn push_multiline(lines: &mut Vec<String>, text: &str) {
    if text.trim().is_empty() {
        return;
    }
    for line in text.lines() {
        lines.push(line.to_string());
    }
}

fn format_size(size: Option<u64>) -> String {
    size.map(format_bytes).unwrap_or_else(|| "size unknown".to_string())
}

fn push_attachments(lines: &mut Vec<String>, attachments: &[FileAttachment]) {
    if attachments.is_empty() {
        return;
    }
    lines.push(String::new());
    lines.push(format!("## Attachments ({})", attachments.len()));
    for att in attachments {
        let sub = att
            .subfolder
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(|s| format!("{s}/"))
            .unwrap_or_default();
        lines.push(format!(
            "• {}{} ({})",
            sub,
            att.name,
            format_size(att.size)
        ));
        if !att.url.trim().is_empty() {
            lines.push(format!("  {}", att.url));
        }
    }
}

pub fn module_preview_attachments(detail: &ModulePreview) -> Vec<FileAttachment> {
    match detail {
        ModulePreview::Assignment(a) => a.attachments.clone(),
        ModulePreview::Page(p) => p.attachments.clone(),
        ModulePreview::Folder(f) => f.files.clone(),
        ModulePreview::Resource { attachment, .. } => {
            attachment.iter().cloned().collect::<Vec<_>>()
        }
        ModulePreview::Url { .. }
        | ModulePreview::Forum(_)
        | ModulePreview::Other(_) => Vec::new(),
    }
}

fn preview_title(fallback: &str, detail: &ModulePreview) -> String {
    match detail {
        ModulePreview::Assignment(a) if !a.title.trim().is_empty() => a.title.clone(),
        ModulePreview::Page(p) if !p.title.trim().is_empty() => p.title.clone(),
        ModulePreview::Folder(f) if !f.title.trim().is_empty() => f.title.clone(),
        _ => fallback.to_string(),
    }
}

fn preview_from_module_detail(fallback_title: &str, detail: &ModulePreview) -> Preview {
    let (lines, attachments) = module_preview_content(detail);
    Preview {
        title: preview_title(fallback_title, detail),
        lines,
        attachments,
        selected_attachment: 0,
        scroll: 0,
        loading: false,
        source: PreviewSource::Static,
    }
}

pub fn module_preview_content(detail: &ModulePreview) -> (Vec<String>, Vec<FileAttachment>) {
    let mut lines: Vec<String> = Vec::new();
    let attachments: Vec<FileAttachment>;
    match detail {
        ModulePreview::Assignment(a) => {
            lines.push(format!("# {}", a.title));
            if !a.url.trim().is_empty() {
                lines.push(format!("URL: {}", a.url));
            }
            lines.push(format!(
                "Due date: {}",
                a.due_date.as_deref().unwrap_or("No due date")
            ));
            if let Some(value) = a.time_remaining.as_deref().filter(|s| !s.trim().is_empty()) {
                lines.push(format!("Time remaining: {value}"));
            }
            if let Some(value) = a.submission_status.as_deref().filter(|s| !s.trim().is_empty()) {
                lines.push(format!("Submission status: {value}"));
            }
            if let Some(value) = a.grading_status.as_deref().filter(|s| !s.trim().is_empty()) {
                lines.push(format!("Grading status: {value}"));
            }
            if let Some(value) = a.last_modified.as_deref().filter(|s| !s.trim().is_empty()) {
                lines.push(format!("Last modified: {value}"));
            }
            for (key, value) in &a.status_rows {
                lines.push(format!("{key}: {value}"));
            }
            if !a.description.trim().is_empty() {
                lines.push(String::new());
                lines.push("## Description".to_string());
                lines.push(String::new());
                push_multiline(&mut lines, &a.description);
            }
            push_attachments(&mut lines, &a.attachments);
            attachments = a.attachments.clone();
        }
        ModulePreview::Page(p) => {
            lines.push(format!("# {}", p.title));
            if !p.url.trim().is_empty() {
                lines.push(format!("URL: {}", p.url));
            }
            lines.push(String::new());
            if p.content_markdown.trim().is_empty() {
                lines.push("(This page has no text content.)".to_string());
            } else {
                push_multiline(&mut lines, &p.content_markdown);
            }
            push_attachments(&mut lines, &p.attachments);
            attachments = p.attachments.clone();
        }
        ModulePreview::Folder(f) => {
            lines.push(format!("# {}", f.title));
            if !f.url.trim().is_empty() {
                lines.push(format!("URL: {}", f.url));
            }
            if let Some(desc) = f.description.as_deref().filter(|s| !s.trim().is_empty()) {
                lines.push(String::new());
                push_multiline(&mut lines, desc);
            }
            lines.push(String::new());
            lines.push(format!("## Files ({})", f.files.len()));
            if f.files.is_empty() {
                lines.push("(Folder is empty.)".to_string());
            }
            for file in &f.files {
                let sub = file
                    .subfolder
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| format!("{s}/"))
                    .unwrap_or_default();
                lines.push(format!(
                    "• {}{} ({})",
                    sub,
                    file.name,
                    format_size(file.size)
                ));
                if !file.url.trim().is_empty() {
                    lines.push(format!("  {}", file.url));
                }
            }
            if let Some(zip) = f.download_zip_url.as_deref().filter(|s| !s.trim().is_empty()) {
                lines.push(String::new());
                lines.push(format!("Folder archive: {zip}"));
            }
            attachments = f.files.clone();
        }
        ModulePreview::Resource { module, attachment } => {
            lines.push(format!("# {}", module.name));
            match attachment {
                Some(att) => {
                    lines.push(format!("File: {}", att.name));
                    lines.push(format!("URL: {}", att.url));
                    if let Some(mime) = att.mime_type.as_deref() {
                        lines.push(format!("Type: {mime}"));
                    }
                    if att.size.is_some() {
                        lines.push(format!("Size: {}", format_size(att.size)));
                    }
                }
                None => {
                    lines.push("No resource file URL could be resolved.".to_string());
                    if !module.url.trim().is_empty() {
                        lines.push(format!("Module URL: {}", module.url));
                    }
                }
            }
            if let Some(desc) = module.description.as_deref().filter(|s| !s.trim().is_empty()) {
                lines.push(String::new());
                push_multiline(&mut lines, desc);
            }
            attachments = attachment.iter().cloned().collect();
        }
        ModulePreview::Url { module, target } => {
            lines.push(format!("# {}", module.name));
            match target {
                Some(url) => lines.push(format!("Link target: {url}")),
                None => lines.push("Could not resolve the link target.".to_string()),
            }
            if !module.url.trim().is_empty() {
                lines.push(format!("Moodle URL: {}", module.url));
            }
            if let Some(desc) = module.description.as_deref().filter(|s| !s.trim().is_empty()) {
                lines.push(String::new());
                push_multiline(&mut lines, desc);
            }
            attachments = Vec::new();
        }
        ModulePreview::Forum(discussions) => {
            lines.push(format!("# Recent discussions ({})", discussions.len()));
            lines.push(String::new());
            if discussions.is_empty() {
                lines.push("(No discussions found.)".to_string());
            }
            for d in discussions {
                let pin = if d.pinned { "[pinned] " } else { "" };
                lines.push(format!("• {pin}{}", d.subject));
                let author = d.author.as_deref().unwrap_or("unknown author");
                let created = d.created.as_deref().unwrap_or("unknown date");
                let replies = d
                    .replies
                    .map(|r| format!("{r} replies"))
                    .unwrap_or_else(|| "no reply count".to_string());
                lines.push(format!("  {author} · {created} · {replies}"));
                if !d.url.trim().is_empty() {
                    lines.push(format!("  {}", d.url));
                }
            }
            attachments = Vec::new();
        }
        ModulePreview::Other(module) => {
            lines.push(format!("# {}", module.name));
            lines.push(format!("Type: {}", module.modname));
            if !module.url.trim().is_empty() {
                lines.push(format!("URL: {}", module.url));
            }
            if let Some(desc) = module.description.as_deref().filter(|s| !s.trim().is_empty()) {
                lines.push(String::new());
                push_multiline(&mut lines, desc);
            }
            lines.push(String::new());
            lines.push("No dedicated preview is available for this module type.".to_string());
            attachments = Vec::new();
        }
    }
    (lines, attachments)
}

fn preview_from_thread(fallback_title: &str, detail: &ForumDiscussionDetail) -> Preview {
    let (lines, attachments) = thread_preview_content(detail);
    Preview {
        title: if detail.subject.trim().is_empty() {
            fallback_title.to_string()
        } else {
            detail.subject.clone()
        },
        lines,
        attachments,
        selected_attachment: 0,
        scroll: 0,
        loading: false,
        source: PreviewSource::Static,
    }
}

pub fn thread_preview_content(detail: &ForumDiscussionDetail) -> (Vec<String>, Vec<FileAttachment>) {
    let mut lines = vec![format!("# {}", detail.subject)];
    if !detail.url.trim().is_empty() {
        lines.push(format!("URL: {}", detail.url));
    }
    let mut all_attachments = Vec::new();
    let mut seen_attachment_urls = HashSet::new();
    if detail.posts.is_empty() {
        lines.push(String::new());
        lines.push("(No posts in this discussion.)".to_string());
    }
    for (idx, post) in detail.posts.iter().enumerate() {
        lines.push(String::new());
        let subject = if post.subject.trim().is_empty() {
            if idx == 0 { detail.subject.as_str() } else { "Reply" }
        } else {
            post.subject.as_str()
        };
        lines.push(format!("## {subject}"));
        let meta: Vec<&str> = [post.author.as_deref(), post.created.as_deref()]
            .into_iter()
            .flatten()
            .filter(|s| !s.trim().is_empty())
            .collect();
        if !meta.is_empty() {
            lines.push(meta.join(" · "));
        }
        lines.push(String::new());
        if post.body_markdown.trim().is_empty() {
            lines.push("(Empty post.)".to_string());
        } else {
            push_multiline(&mut lines, &post.body_markdown);
        }
        if !post.attachments.is_empty() {
            push_attachments(&mut lines, &post.attachments);
            for attachment in &post.attachments {
                let key = if attachment.url.trim().is_empty() {
                    format!("name:{}", attachment.name)
                } else {
                    attachment.url.clone()
                };
                if seen_attachment_urls.insert(key) {
                    all_attachments.push(attachment.clone());
                }
            }
        }
    }
    (lines, all_attachments)
}

fn preview_from_deadline(event: &DeadlineEvent) -> Preview {
    let now = chrono::Utc::now().timestamp();
    let (countdown, _) = deadline_countdown(event, now);
    let mut lines = vec![
        format!("# {}", event.name),
        format!("Due date: {}", deadline_due_local(event)),
        format!("Countdown: {countdown}"),
        format!(
            "Course: {}",
            event.course_name.as_deref().unwrap_or("Unknown course")
        ),
        format!("Type: {}", event.modname.as_deref().unwrap_or("event")),
    ];
    if event.overdue {
        lines.push("Status: Overdue".to_string());
    } else {
        lines.push("Status: Upcoming".to_string());
    }
    if let Some(url) = event.url.as_deref().filter(|s| !s.trim().is_empty()) {
        lines.push(format!("URL: {url}"));
    }
    if let Some(action) = event.action_url.as_deref().filter(|s| !s.trim().is_empty()) {
        lines.push(format!("Action URL: {action}"));
    }
    if let Some(desc) = event.description.as_deref().filter(|s| !s.trim().is_empty()) {
        lines.push(String::new());
        lines.push("## Description".to_string());
        lines.push(String::new());
        push_multiline(&mut lines, desc);
    }
    Preview {
        title: event.name.clone(),
        lines,
        attachments: Vec::new(),
        selected_attachment: 0,
        scroll: 0,
        loading: false,
        source: PreviewSource::Static,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{AssignmentDetail, CourseSection, ForumPost};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn sample_course(id: u64, fullname: &str, shortname: &str) -> Course {
        Course {
            id,
            fullname: fullname.to_string(),
            shortname: shortname.to_string(),
            category: Some("Demo".to_string()),
            view_url: format!("https://moodle.example.edu/course/view.php?id={id}"),
            start_date: None,
            end_date: None,
            progress: Some(50.0),
            is_favourite: false,
            hidden: false,
            classification: Some("inprogress".to_string()),
        }
    }

    fn sample_module(cmid: u64, name: &str, modname: &str) -> CourseModule {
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

    fn sample_detail(id: u64, name: &str, section_names: &[&str]) -> CourseDetail {
        let sections = section_names
            .iter()
            .enumerate()
            .map(|(idx, label)| CourseSection {
                id: Some(100 + idx as u64),
                section_num: idx as u64,
                name: (*label).to_string(),
                summary: None,
                modules: vec![sample_module(
                    1000 + idx as u64 * 10,
                    &format!("Item {idx}"),
                    "resource",
                )],
                files: Vec::new(),
            })
            .collect();
        CourseDetail {
            id,
            fullname: name.to_string(),
            shortname: None,
            url: format!("https://moodle.example.edu/course/view.php?id={id}"),
            sections,
        }
    }

    fn seeded_app() -> App {
        let mut app = App::new(UserInfo::default());
        app.courses = vec![
            sample_course(1, "Algorithms", "ALG101"),
            sample_course(2, "Databases", "DB101"),
            sample_course(3, "Operating Systems", "OS101"),
        ];
        let mut detail = sample_detail(1, "Algorithms", &["Allgemeines"]);
        detail.sections[0].modules.push(CourseModule {
            cmid: 1001,
            name: "Lecture Page".to_string(),
            modname: "page".to_string(),
            url: "https://moodle.example.edu/mod/page/view.php?id=1001".to_string(),
            description: None,
            visible: true,
            files: Vec::new(),
        });
        app.course_details.insert(1, detail);
        app.course_sel = 0;
        app
    }

    #[test]
    fn tab_switching_triggers_lazy_loads() {
        let mut app = App::new(UserInfo::default());
        let actions = app.initial_actions();
        assert!(matches!(
            actions.as_slice(),
            [Action::LoadCourses {
                filter: CourseFilter::InProgress
            }]
        ));
        assert!(app.loading_courses);

        let actions = app.handle_key(key(KeyCode::Char('2')));
        assert_eq!(app.active_tab, MainTab::Deadlines);
        assert!(matches!(actions.as_slice(), [Action::LoadDeadlines]));
        assert!(app.loading_deadlines);

        let actions = app.handle_key(key(KeyCode::Char('3')));
        assert_eq!(app.active_tab, MainTab::Announcements);
        assert!(matches!(actions.as_slice(), [Action::LoadAnnouncements]));
        assert!(app.loading_announcements);

        let actions = app.handle_key(key(KeyCode::Char('2')));
        assert_eq!(app.active_tab, MainTab::Deadlines);
        assert!(actions.is_empty(), "already-loading tab should not reload");

        let actions = app.handle_key(key(KeyCode::Char('1')));
        assert_eq!(app.active_tab, MainTab::Courses);
        assert!(actions.is_empty());
    }

    #[test]
    fn section_tabs_cycle_across_all_multitopic_sections() {
        let mut names = vec!["Allgemeines".to_string()];
        for i in 1..=13 {
            names.push(format!("V{i}"));
        }
        let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut app = App::new(UserInfo::default());
        app.courses = vec![sample_course(7, "Multitopic Course", "MT101")];
        let mut detail = sample_detail(7, "Multitopic Course", &name_refs);
        detail.sections[13].modules.push(CourseModule {
            cmid: 2000,
            name: "Extra".to_string(),
            modname: "assign".to_string(),
            url: "https://moodle.example.edu/mod/assign/view.php?id=2000".to_string(),
            description: None,
            visible: true,
            files: Vec::new(),
        });
        app.course_details.insert(7, detail);
        app.course_sel = 0;

        let tabs = app.active_section_tabs();
        assert_eq!(tabs.len(), 14);
        assert_eq!(tabs[0].label, "Allgemeines");
        assert_eq!(tabs[1].label, "V1");
        assert_eq!(tabs[13].label, "V13");
        assert_eq!(tabs[13].module_count, 2);
        assert_eq!(app.section_tab, 0);

        app.module_sel = 0;
        app.handle_key(key(KeyCode::Char('l')));
        assert_eq!(app.section_tab, 1);
        assert_eq!(app.active_section().unwrap().name, "V1");
        for _ in 0..12 {
            app.handle_key(key(KeyCode::Right));
        }
        assert_eq!(app.section_tab, 13);
        assert_eq!(app.active_section().unwrap().name, "V13");
        assert_eq!(app.active_section_modules().len(), 2);

        app.handle_key(key(KeyCode::Char('l')));
        assert_eq!(app.section_tab, 0, "l wraps from V13 back to Allgemeines");
        app.handle_key(key(KeyCode::Char('h')));
        assert_eq!(app.section_tab, 13, "h wraps from Allgemeines to V13");
        app.handle_key(key(KeyCode::Char('[')));
        assert_eq!(app.section_tab, 12);
        app.handle_key(key(KeyCode::Char(']')));
        assert_eq!(app.section_tab, 13);
        app.handle_key(key(KeyCode::Char('h')));
        assert_eq!(app.section_tab, 12);
        app.handle_key(key(KeyCode::Left));
        assert_eq!(app.section_tab, 11);
        app.module_sel = 1;
        app.handle_key(key(KeyCode::Char(']')));
        assert_eq!(app.section_tab, 12);
        assert_eq!(app.module_sel, 0, "changing section resets module selection");
    }

    #[test]
    fn live_search_filters_courses_and_enter_keeps_query() {
        let mut app = seeded_app();
        app.handle_key(key(KeyCode::Char('/')));
        assert!(app.search_active);
        assert_eq!(app.focus, FocusPane::Courses);
        for ch in ['a', 'l', 'g'] {
            app.handle_key(key(KeyCode::Char(ch)));
        }
        assert_eq!(app.search_query, "alg");
        let filtered = app.filtered_course_indices();
        assert_eq!(filtered.len(), 1);
        assert_eq!(app.selected_course().unwrap().id, 1);
        assert_eq!(app.selected_course().unwrap().fullname, "Algorithms");

        app.handle_key(key(KeyCode::Backspace));
        assert_eq!(app.search_query, "al");
        assert_eq!(app.filtered_course_indices().len(), 1);

        app.handle_key(key(KeyCode::Enter));
        assert!(!app.search_active);
        assert_eq!(app.search_query, "al");
        assert_eq!(app.filtered_course_indices().len(), 1);

        app.handle_key(key(KeyCode::Esc));
        assert_eq!(app.search_query, "");
        assert_eq!(app.filtered_course_indices().len(), 3);

        app.handle_key(key(KeyCode::Char('/')));
        for ch in ['z', 'z', 'z'] {
            app.handle_key(key(KeyCode::Char(ch)));
        }
        assert!(app.filtered_course_indices().is_empty());
        assert!(app.selected_course().is_none());
        app.handle_key(key(KeyCode::Esc));
        assert!(!app.search_active);
        assert_eq!(app.search_query, "");
        assert_eq!(app.filtered_course_indices().len(), 3);
    }

    #[test]
    fn filter_toggle_switches_between_inprogress_and_all() {
        let mut app = seeded_app();
        let actions = app.handle_key(key(KeyCode::Char('f')));
        assert_eq!(app.course_filter, CourseFilter::All);
        assert!(matches!(
            actions.as_slice(),
            [Action::LoadCourses {
                filter: CourseFilter::All
            }]
        ));
        assert!(app.courses.is_empty());
        assert!(app.loading_courses);

        let actions = app.handle_key(key(KeyCode::Char('f')));
        assert_eq!(app.course_filter, CourseFilter::InProgress);
        assert!(matches!(
            actions.as_slice(),
            [Action::LoadCourses {
                filter: CourseFilter::InProgress
            }]
        ));
    }

    #[test]
    fn module_enter_loads_preview_and_download_uses_attachment() {
        let mut app = seeded_app();
        app.handle_key(key(KeyCode::Tab));
        assert_eq!(app.focus, FocusPane::Modules);
        app.module_sel = 1;
        let actions = app.handle_key(key(KeyCode::Enter));
        assert!(matches!(
            actions.as_slice(),
            [Action::LoadModuleDetail { module, .. }] if module.cmid == 1001
        ));
        let preview = app.preview.as_ref().expect("loading preview");
        assert!(preview.loading);
        assert_eq!(preview.source, PreviewSource::Module { cmid: 1001 });

        let attachment = FileAttachment {
            name: "notes.pdf".to_string(),
            url: "https://moodle.example.edu/pluginfile.php/1/notes.pdf".to_string(),
            mime_type: Some("application/pdf".to_string()),
            size: Some(2048),
            subfolder: None,
        };
        let actions = app.handle_msg(AppMsg::ModuleDetailLoaded {
            cmid: 1001,
            result: Ok(ModulePreview::Page(PageDetail {
                cmid: 1001,
                title: "Lecture Page".to_string(),
                url: "https://moodle.example.edu/mod/page/view.php?id=1001".to_string(),
                content_markdown: "# Lecture\nBody text here".to_string(),
                attachments: vec![attachment.clone()],
            })),
        });
        assert!(actions.is_empty());
        let preview = app.preview.as_ref().expect("loaded preview");
        assert!(!preview.loading);
        assert!(preview.lines.iter().any(|l| l.contains("Body text here")));
        assert_eq!(preview.attachments.len(), 1);

        let actions = app.handle_key(key(KeyCode::Char('d')));
        assert!(matches!(
            actions.as_slice(),
            [Action::DownloadUrl { url, .. }] if url == &attachment.url
        ));

        let actions = app.handle_key(key(KeyCode::Char('j')));
        assert!(actions.is_empty());
        assert_eq!(app.preview.as_ref().unwrap().scroll, 1);
        let actions = app.handle_key(key(KeyCode::Char('k')));
        assert!(actions.is_empty());
        assert_eq!(app.preview.as_ref().unwrap().scroll, 0);

        app.handle_key(key(KeyCode::Esc));
        assert!(app.preview.is_none());

        let actions = app.handle_key(key(KeyCode::Char('s')));
        assert!(matches!(
            actions.as_slice(),
            [Action::SyncCourse { course_id: 1 }]
        ));
    }

    #[test]
    fn deadlines_countdown_and_assignment_preview() {
        let now = 1_000_000;
        assert_eq!(
            countdown_for(now, Some(now + 3 * 86400 + 17 * 3600)),
            ("in 3d 17h".to_string(), CountdownKind::Normal)
        );
        assert_eq!(
            countdown_for(now, Some(now + 47 * 3600)),
            ("in 1d 23h".to_string(), CountdownKind::Soon)
        );
        assert_eq!(
            countdown_for(now, Some(now - 10)),
            ("OVERDUE".to_string(), CountdownKind::Overdue)
        );
        assert_eq!(countdown_for(now, None), ("—".to_string(), CountdownKind::Normal));

        let event = DeadlineEvent {
            id: 1,
            name: "Essay".to_string(),
            course_id: Some(1),
            course_name: Some("Algorithms".to_string()),
            modname: Some("assign".to_string()),
            cmid: Some(77),
            due_at: None,
            due_timestamp: Some(now + 3 * 86400 + 17 * 3600),
            overdue: false,
            description: Some("Write an essay".to_string()),
            url: None,
            action_name: None,
            action_url: None,
        };
        assert!(deadline_due_local(&event).contains(','));
        assert_eq!(deadline_countdown(&event, now).0, "in 3d 17h");

        let mut app = seeded_app();
        app.active_tab = MainTab::Deadlines;
        app.deadlines = vec![event];
        app.deadlines_loaded = true;
        app.deadline_sel = 0;
        let actions = app.handle_key(key(KeyCode::Enter));
        assert!(matches!(
            actions.as_slice(),
            [Action::LoadModuleDetail { module, .. }] if module.cmid == 77
        ));
        assert!(app.preview.as_ref().unwrap().loading);

        app.handle_msg(AppMsg::ModuleDetailLoaded {
            cmid: 77,
            result: Ok(ModulePreview::Assignment(AssignmentDetail {
                cmid: 77,
                course_id: Some(1),
                title: "Essay".to_string(),
                url: "https://moodle.example.edu/mod/assign/view.php?id=77".to_string(),
                description: "Detailed essay description".to_string(),
                submission_status: Some("Not submitted".to_string()),
                grading_status: None,
                due_date: Some("Thu, 17 Dec, 12:40".to_string()),
                time_remaining: Some("3 days".to_string()),
                last_modified: None,
                status_rows: Default::default(),
                attachments: Vec::new(),
            })),
        });
        let preview = app.preview.as_ref().unwrap();
        assert!(!preview.loading);
        assert!(preview
            .lines
            .iter()
            .any(|l| l.contains("Detailed essay description")));
        assert!(preview.lines.iter().any(|l| l.contains("Not submitted")));
    }

    #[test]
    fn announcement_enter_loads_thread_preview() {
        let mut app = seeded_app();
        app.active_tab = MainTab::Announcements;
        app.announcements = vec![ForumDiscussionSummary {
            id: 55,
            forum_cmid: Some(300),
            course_id: Some(1),
            course_name: Some("Algorithms".to_string()),
            subject: "Welcome".to_string(),
            author: Some("Staff".to_string()),
            created: Some("Today".to_string()),
            last_post: None,
            replies: Some(2),
            pinned: true,
            url: "https://moodle.example.edu/mod/forum/discuss.php?d=55".to_string(),
        }];
        app.announcements_loaded = true;
        app.announcement_sel = 0;
        let actions = app.handle_key(key(KeyCode::Enter));
        assert!(matches!(
            actions.as_slice(),
            [Action::LoadAnnouncementThread { discussion_id: 55 }]
        ));
        assert!(app.preview.as_ref().unwrap().loading);
        app.handle_msg(AppMsg::ThreadLoaded {
            discussion_id: 55,
            result: Ok(ForumDiscussionDetail {
                id: 55,
                subject: "Welcome".to_string(),
                url: "https://moodle.example.edu/mod/forum/discuss.php?d=55".to_string(),
                posts: vec![ForumPost {
                    id: Some(1),
                    subject: "Welcome".to_string(),
                    author: Some("Staff".to_string()),
                    created: Some("Today".to_string()),
                    body_markdown: "Hello thread body".to_string(),
                    attachments: Vec::new(),
                }],
            }),
        });
        let preview = app.preview.as_ref().unwrap();
        assert!(!preview.loading);
        assert_eq!(preview.title, "Welcome");
        assert!(preview
            .lines
            .iter()
            .any(|l| l.contains("Hello thread body")));
    }

    #[test]
    fn assignment_preview_attachments_cycle_and_download_actions() {
        let mut app = seeded_app();
        app.course_details
            .get_mut(&1)
            .unwrap()
            .sections[0]
            .modules
            .push(sample_module(1002, "Homework 1", "assign"));
        app.focus = FocusPane::Modules;
        app.module_sel = 2;

        let actions = app.handle_key(key(KeyCode::Enter));
        assert!(matches!(
            actions.as_slice(),
            [Action::LoadModuleDetail { module, .. }] if module.cmid == 1002
        ));
        assert!(app.preview.as_ref().is_some_and(|p| p.loading));

        let first = FileAttachment {
            name: "Aufgabenblatt.pdf".to_string(),
            url: "https://moodle.example.edu/pluginfile.php/1/Aufgabenblatt.pdf?forcedownload=1"
                .to_string(),
            mime_type: Some("application/pdf".to_string()),
            size: Some(2048),
            subfolder: None,
        };
        let second = FileAttachment {
            name: "hinweise.txt".to_string(),
            url: "https://moodle.example.edu/pluginfile.php/1/hinweise.txt".to_string(),
            mime_type: None,
            size: Some(64),
            subfolder: None,
        };
        let actions = app.handle_msg(AppMsg::ModuleDetailLoaded {
            cmid: 1002,
            result: Ok(ModulePreview::Assignment(AssignmentDetail {
                cmid: 1002,
                course_id: Some(1),
                title: "Homework 1".to_string(),
                url: "https://moodle.example.edu/mod/assign/view.php?id=1002".to_string(),
                description: "Read the attached sheet.".to_string(),
                submission_status: Some("Not submitted".to_string()),
                grading_status: None,
                due_date: None,
                time_remaining: None,
                last_modified: None,
                status_rows: Default::default(),
                attachments: vec![first.clone(), second.clone()],
            })),
        });
        assert!(actions.is_empty());
        {
            let preview = app.preview.as_ref().expect("loaded assignment preview");
            assert!(!preview.loading);
            assert_eq!(preview.attachments, vec![first.clone(), second.clone()]);
            assert_eq!(preview.selected_attachment, 0);
            assert_eq!(preview.current_attachment(), Some(&first));
        }

        let actions = app.handle_key(key(KeyCode::Char('d')));
        assert!(matches!(
            actions.as_slice(),
            [Action::DownloadUrl { label, url }]
                if label == &first.name && url == &first.url
        ));

        app.handle_key(key(KeyCode::Tab));
        assert_eq!(app.preview.as_ref().unwrap().selected_attachment, 1);
        let actions = app.handle_key(key(KeyCode::Char('d')));
        assert!(matches!(
            actions.as_slice(),
            [Action::DownloadUrl { label, url }]
                if label == &second.name && url == &second.url
        ));
        let actions = app.handle_key(key(KeyCode::Enter));
        assert!(matches!(
            actions.as_slice(),
            [Action::DownloadUrl { label, url }]
                if label == &second.name && url == &second.url
        ));

        let actions = app.handle_key(key(KeyCode::Char('a')));
        assert!(matches!(
            actions.as_slice(),
            [Action::DownloadPreviewAll { label, files }]
                if label == "Homework 1" && files == &vec![first.clone(), second.clone()]
        ));
        let actions = app.handle_key(key(KeyCode::Char('D')));
        assert!(matches!(
            actions.as_slice(),
            [Action::DownloadPreviewAll { files, .. }]
                if files == &vec![first.clone(), second.clone()]
        ));

        app.handle_key(key(KeyCode::Tab));
        assert_eq!(
            app.preview.as_ref().unwrap().selected_attachment,
            0,
            "Tab wraps around to the first attachment"
        );
        app.handle_key(key(KeyCode::BackTab));
        assert_eq!(app.preview.as_ref().unwrap().selected_attachment, 1);
        app.handle_key(key(KeyCode::Char('[')));
        assert_eq!(app.preview.as_ref().unwrap().selected_attachment, 0);
        app.handle_key(key(KeyCode::Char(']')));
        assert_eq!(app.preview.as_ref().unwrap().selected_attachment, 1);
        app.handle_key(key(KeyCode::Char('p')));
        assert_eq!(app.preview.as_ref().unwrap().selected_attachment, 0);
        app.handle_key(key(KeyCode::Char('n')));
        assert_eq!(app.preview.as_ref().unwrap().selected_attachment, 1);

        app.handle_key(key(KeyCode::Char('j')));
        assert_eq!(app.preview.as_ref().unwrap().scroll, 1);
        app.handle_key(key(KeyCode::Char('k')));
        assert_eq!(app.preview.as_ref().unwrap().scroll, 0);

        app.handle_key(key(KeyCode::Backspace));
        assert!(app.preview.is_none());
    }

    #[test]
    fn preview_attachments_deduplicate_forum_posts_and_cover_page_and_resource() {
        let attachment = FileAttachment {
            name: "sheet.pdf".to_string(),
            url: "https://moodle.example.edu/pluginfile.php/1/sheet.pdf".to_string(),
            mime_type: Some("application/pdf".to_string()),
            size: Some(256),
            subfolder: None,
        };
        let detail = ForumDiscussionDetail {
            id: 55,
            subject: "Welcome".to_string(),
            url: "https://moodle.example.edu/mod/forum/discuss.php?d=55".to_string(),
            posts: vec![
                ForumPost {
                    id: Some(1),
                    subject: "Welcome".to_string(),
                    author: Some("Staff".to_string()),
                    created: Some("Today".to_string()),
                    body_markdown: "First post".to_string(),
                    attachments: vec![attachment.clone()],
                },
                ForumPost {
                    id: Some(2),
                    subject: "Reply".to_string(),
                    author: Some("Staff".to_string()),
                    created: Some("Today".to_string()),
                    body_markdown: "Second post".to_string(),
                    attachments: vec![attachment.clone()],
                },
            ],
        };
        let (_, thread_attachments) = thread_preview_content(&detail);
        assert_eq!(thread_attachments, vec![attachment.clone()]);

        let page_preview = preview_from_module_detail(
            "Page",
            &ModulePreview::Page(PageDetail {
                cmid: 1,
                title: "Page".to_string(),
                url: "https://moodle.example.edu/mod/page/view.php?id=1".to_string(),
                content_markdown: "Body".to_string(),
                attachments: vec![attachment.clone()],
            }),
        );
        assert_eq!(page_preview.attachments, vec![attachment.clone()]);

        let module = sample_module(2, "Sheet", "resource");
        let resource_preview = preview_from_module_detail(
            "Sheet",
            &ModulePreview::Resource {
                module,
                attachment: Some(attachment.clone()),
            },
        );
        assert_eq!(resource_preview.attachments, vec![attachment]);
    }

    #[test]
    fn help_toggle_quit_and_search_captures_q() {
        let mut app = seeded_app();
        app.handle_key(key(KeyCode::Char('?')));
        assert!(app.help_open);
        app.handle_key(key(KeyCode::Esc));
        assert!(!app.help_open);

        app.handle_key(key(KeyCode::Char('/')));
        app.handle_key(key(KeyCode::Char('q')));
        assert!(!app.should_quit());
        assert_eq!(app.search_query, "q");
        app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        assert!(app.should_quit());

        let mut app2 = seeded_app();
        app2.handle_key(key(KeyCode::Char('q')));
        assert!(app2.should_quit());
    }

    #[test]
    fn sync_finished_status_reports_counts() {
        let mut app = seeded_app();
        app.handle_msg(AppMsg::SyncFinished {
            result: Ok(SyncReport {
                course_id: 1,
                course_name: "Algorithms".to_string(),
                output_dir: "courses/1-Algorithms".to_string(),
                dry_run: false,
                downloaded: 3,
                written: 2,
                skipped: 10,
                failed: 1,
                actions: Vec::new(),
            }),
        });
        assert!(app.status.contains("3 downloaded"));
        assert!(app.status.contains("2 written"));
        assert!(app.status.contains("10 skipped"));
        assert!(app.status.contains("1 failed"));
    }

    fn sample_folder_detail() -> FolderDetail {
        FolderDetail {
            cmid: 300,
            title: "Kapitel Material".to_string(),
            url: "https://moodle.example.edu/mod/folder/view.php?id=300".to_string(),
            description: Some("Slides and exercises".to_string()),
            files: vec![
                FileAttachment {
                    name: "overview.pdf".to_string(),
                    url: "https://moodle.example.edu/pluginfile.php/1/overview.pdf".to_string(),
                    mime_type: Some("application/pdf".to_string()),
                    size: Some(1024),
                    subfolder: None,
                },
                FileAttachment {
                    name: "intro.pdf".to_string(),
                    url: "https://moodle.example.edu/pluginfile.php/1/intro.pdf".to_string(),
                    mime_type: Some("application/pdf".to_string()),
                    size: Some(2048),
                    subfolder: Some("Kapitel 1".to_string()),
                },
                FileAttachment {
                    name: "deep-dive.pdf".to_string(),
                    url: "https://moodle.example.edu/pluginfile.php/1/deep-dive.pdf".to_string(),
                    mime_type: Some("application/pdf".to_string()),
                    size: Some(4096),
                    subfolder: Some("Kapitel 1/Deep".to_string()),
                },
                FileAttachment {
                    name: "zeta.pdf".to_string(),
                    url: "https://moodle.example.edu/pluginfile.php/1/zeta.pdf".to_string(),
                    mime_type: Some("application/pdf".to_string()),
                    size: Some(8192),
                    subfolder: Some("Kapitel 2".to_string()),
                },
            ],
            download_zip_url: None,
        }
    }

    fn folder_app(detail: FolderDetail) -> App {
        let mut app = seeded_app();
        app.course_details
            .get_mut(&1)
            .unwrap()
            .sections[0]
            .modules
            .push(sample_module(300, "Folder Material", "folder"));
        app.module_previews
            .insert(300, ModulePreview::Folder(detail));
        app.focus = FocusPane::Modules;
        app.module_sel = 2;
        app
    }

    #[test]
    fn folder_enter_opens_interactive_browser_at_first_file() {
        let mut app = folder_app(sample_folder_detail());
        let actions = app.handle_key(key(KeyCode::Enter));
        assert!(actions.is_empty());
        assert!(app.preview.is_none());
        let browser = app.folder_browser.as_ref().expect("folder browser open");
        assert_eq!(browser.detail.title, "Kapitel Material");
        assert_eq!(browser.detail.files.len(), 4);
        assert_eq!(browser.selected, 0);
    }

    #[test]
    fn folder_detail_loaded_from_network_opens_browser() {
        let mut app = seeded_app();
        app.course_details
            .get_mut(&1)
            .unwrap()
            .sections[0]
            .modules
            .push(sample_module(301, "Async Folder", "folder"));
        app.focus = FocusPane::Modules;
        app.module_sel = 2;
        let actions = app.handle_key(key(KeyCode::Enter));
        assert!(matches!(
            actions.as_slice(),
            [Action::LoadModuleDetail { module, .. }] if module.cmid == 301
        ));
        assert!(app.preview.as_ref().is_some_and(|p| p.loading));

        let mut detail = sample_folder_detail();
        detail.cmid = 301;
        let actions = app.handle_msg(AppMsg::ModuleDetailLoaded {
            cmid: 301,
            result: Ok(ModulePreview::Folder(detail)),
        });
        assert!(actions.is_empty());
        assert!(app.preview.is_none());
        let browser = app.folder_browser.as_ref().expect("folder browser open");
        assert_eq!(browser.selected, 0);
        assert_eq!(browser.detail.cmid, 301);
    }

    #[test]
    fn folder_navigation_keys_clamp_and_handle_nested_files() {
        let mut app = folder_app(sample_folder_detail());
        app.handle_key(key(KeyCode::Enter));
        let selected = |app: &App| app.folder_browser.as_ref().unwrap().selected;
        assert_eq!(selected(&app), 0);

        app.handle_key(key(KeyCode::Char('k')));
        assert_eq!(selected(&app), 0);
        app.handle_key(key(KeyCode::Char('j')));
        assert_eq!(selected(&app), 1);
        let file = app
            .folder_browser
            .as_ref()
            .unwrap()
            .selected_file()
            .unwrap()
            .clone();
        assert_eq!(file.name, "intro.pdf");
        assert_eq!(file.subfolder.as_deref(), Some("Kapitel 1"));

        app.handle_key(key(KeyCode::Down));
        assert_eq!(selected(&app), 2);
        app.handle_key(key(KeyCode::Char('G')));
        assert_eq!(selected(&app), 3);
        app.handle_key(key(KeyCode::Char('j')));
        assert_eq!(selected(&app), 3);
        app.handle_key(key(KeyCode::Char('g')));
        assert_eq!(selected(&app), 0);
        app.handle_key(key(KeyCode::End));
        assert_eq!(selected(&app), 3);
        app.handle_key(key(KeyCode::Home));
        assert_eq!(selected(&app), 0);
        app.handle_key(key(KeyCode::Up));
        assert_eq!(selected(&app), 0);
        app.handle_key(key(KeyCode::Char('k')));
        assert_eq!(selected(&app), 0);
    }

    #[test]
    fn folder_download_targets_exact_selected_file() {
        let mut app = folder_app(sample_folder_detail());
        app.handle_key(key(KeyCode::Enter));
        app.handle_key(key(KeyCode::Char('j')));
        app.handle_key(key(KeyCode::Char('j')));
        let expected = app
            .folder_browser
            .as_ref()
            .unwrap()
            .selected_file()
            .unwrap()
            .clone();
        assert_eq!(expected.name, "deep-dive.pdf");
        let first_url = app.folder_browser.as_ref().unwrap().detail.files[0]
            .url
            .clone();
        assert_ne!(expected.url, first_url, "must not download the first file");

        let actions = app.handle_key(key(KeyCode::Char('d')));
        assert!(matches!(
            actions.as_slice(),
            [Action::DownloadUrl { label, url }]
                if label == &expected.name && url == &expected.url
        ));
        let actions = app.handle_key(key(KeyCode::Enter));
        assert!(matches!(
            actions.as_slice(),
            [Action::DownloadUrl { label, url }]
                if label == &expected.name && url == &expected.url
        ));
    }

    #[test]
    fn folder_download_all_emits_entire_folder_command() {
        let mut app = folder_app(sample_folder_detail());
        app.handle_key(key(KeyCode::Enter));
        let expected_destination = crate::config::default_download_dir()
            .join(crate::sync::sanitize_name("Kapitel Material", 100, "folder"));
        let actions = app.handle_key(key(KeyCode::Char('a')));
        match actions.as_slice() {
            [Action::DownloadFolderAll {
                label,
                files,
                destination,
            }] => {
                assert_eq!(label, "Kapitel Material");
                assert_eq!(files.len(), 4);
                assert_eq!(files[0].name, "overview.pdf");
                assert_eq!(files[1].subfolder.as_deref(), Some("Kapitel 1"));
                assert_eq!(files[3].name, "zeta.pdf");
                assert_eq!(destination, &expected_destination);
            }
            other => panic!("expected DownloadFolderAll, got {other:?}"),
        }
        let actions = app.handle_key(key(KeyCode::Char('D')));
        assert!(matches!(
            actions.as_slice(),
            [Action::DownloadFolderAll { files, .. }] if files.len() == 4
        ));
    }

    #[test]
    fn folder_browser_closes_with_esc_or_backspace() {
        let mut app = folder_app(sample_folder_detail());
        app.handle_key(key(KeyCode::Enter));
        assert!(app.folder_browser.is_some());
        let actions = app.handle_key(key(KeyCode::Esc));
        assert!(actions.is_empty());
        assert!(app.folder_browser.is_none());
        assert!(app.preview.is_none());
        assert_eq!(app.focus, FocusPane::Modules);

        app.handle_key(key(KeyCode::Enter));
        assert!(app.folder_browser.is_some());
        let actions = app.handle_key(key(KeyCode::Backspace));
        assert!(actions.is_empty());
        assert!(app.folder_browser.is_none());
    }

    #[test]
    fn folder_browser_help_and_quit_keys_work() {
        let mut app = folder_app(sample_folder_detail());
        app.handle_key(key(KeyCode::Enter));
        app.handle_key(key(KeyCode::Char('?')));
        assert!(app.help_open);
        app.handle_key(key(KeyCode::Esc));
        assert!(!app.help_open);
        assert!(app.folder_browser.is_some());

        app.handle_key(key(KeyCode::Char('q')));
        assert!(app.should_quit());
    }

    #[test]
    fn folder_download_finished_reports_count_and_destination() {
        let mut app = seeded_app();
        app.handle_msg(AppMsg::FolderDownloadFinished {
            label: "Kapitel Material".to_string(),
            destination: "/tmp/downloads/Kapitel Material".to_string(),
            result: Ok((3, 3072)),
        });
        assert!(app.status.contains("Downloaded 3 file(s)"));
        assert!(app.status.contains("Kapitel Material"));
        assert!(app.status.contains("/tmp/downloads/Kapitel Material"));
    }
}

