//! Interactive Ratatui TUI with async background Moodle fetches.

pub mod app;

mod ui;

use crate::client::MoodleClient;
use crate::models::{MoodleError, Result};
use crate::sync::{SyncOptions, sync_course};
use app::{Action, App, AppMsg, ModulePreview};
use crossterm::cursor::Show;
use crossterm::event::{Event, EventStream, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use futures_util::StreamExt;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use std::io::{self, Stdout};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, mpsc};

fn restore_terminal() {
    let _ = disable_raw_mode();
    let mut stdout = io::stdout();
    let _ = execute!(stdout, LeaveAlternateScreen, Show);
}

struct TerminalGuard;

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal();
    }
}

/// Run the interactive TUI until the user quits.
pub async fn run_tui() -> Result<()> {
    let mut client = MoodleClient::new(None, true, true)?;
    let user = client.whoami(false).await.unwrap_or_default();
    let client = Arc::new(Mutex::new(client));
    let (tx, mut rx) = mpsc::unbounded_channel::<AppMsg>();
    let mut app = App::new(user);

    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        previous_hook(info);
    }));

    enable_raw_mode().map_err(MoodleError::Io)?;
    let _guard = TerminalGuard;
    let mut stdout: Stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen).map_err(MoodleError::Io)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend).map_err(MoodleError::Io)?;
    terminal.clear().map_err(MoodleError::Io)?;

    let initial = app.initial_actions();
    spawn_actions(initial, &tx, &client);

    let mut events = EventStream::new();
    let mut ticker = tokio::time::interval(Duration::from_millis(120));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        terminal
            .draw(|frame| ui::render(frame, &app))
            .map_err(MoodleError::Io)?;
        tokio::select! {
            maybe_event = events.next() => {
                match maybe_event {
                    Some(Ok(Event::Key(key))) => {
                        if key.kind == KeyEventKind::Press || key.kind == KeyEventKind::Repeat {
                            let actions = app.handle_key(key);
                            if app.should_quit() {
                                break;
                            }
                            spawn_actions(actions, &tx, &client);
                        }
                    }
                    Some(Ok(_)) => {}
                    Some(Err(err)) => app.set_status(format!("Input error: {err}")),
                    None => break,
                }
            }
            Some(msg) = rx.recv() => {
                let actions = app.handle_msg(msg);
                spawn_actions(actions, &tx, &client);
            }
            _ = ticker.tick() => app.on_tick(),
        }
    }
    Ok(())
}

fn spawn_actions(
    actions: Vec<Action>,
    tx: &mpsc::UnboundedSender<AppMsg>,
    client: &Arc<Mutex<MoodleClient>>,
) {
    for action in actions {
        let tx = tx.clone();
        let client = Arc::clone(client);
        tokio::spawn(async move {
            let msg = run_action(action, client).await;
            let _ = tx.send(msg);
        });
    }
}

async fn run_action(action: Action, client: Arc<Mutex<MoodleClient>>) -> AppMsg {
    match action {
        Action::LoadCourses { filter } => {
            let result = {
                let mut c = client.lock().await;
                c.list_courses(filter.api_value(), "fullname").await
            };
            AppMsg::CoursesLoaded { filter, result }
        }
        Action::LoadCourseDetail { course_id } => {
            let result = {
                let mut c = client.lock().await;
                c.get_course(course_id).await
            };
            AppMsg::CourseDetailLoaded { course_id, result }
        }
        Action::LoadDeadlines => {
            let result = {
                let mut c = client.lock().await;
                c.get_deadlines(30, None, 60, true).await
            };
            AppMsg::DeadlinesLoaded { result }
        }
        Action::LoadAnnouncements => {
            let result = {
                let mut c = client.lock().await;
                c.get_announcements(None, 30).await
            };
            AppMsg::AnnouncementsLoaded { result }
        }
        Action::LoadModuleDetail {
            module,
            course_id,
            course_name,
        } => {
            let cmid = module.cmid;
            let result = {
                let mut c = client.lock().await;
                match module.modname.as_str() {
                    "assign" => c.get_assignment(cmid).await.map(ModulePreview::Assignment),
                    "page" => c.get_page(cmid).await.map(ModulePreview::Page),
                    "folder" => c.get_folder(cmid).await.map(ModulePreview::Folder),
                    "resource" => match c.resolve_resource(cmid).await {
                        Ok(attachment) => Ok(ModulePreview::Resource {
                            module: module.clone(),
                            attachment,
                        }),
                        Err(err) => Err(err),
                    },
                    "url" => match c.resolve_url_module(cmid).await {
                        Ok(target) => Ok(ModulePreview::Url {
                            module: module.clone(),
                            target,
                        }),
                        Err(err) => Err(err),
                    },
                    "forum" => c
                        .list_discussions(cmid, course_id, course_name, 30)
                        .await
                        .map(ModulePreview::Forum),
                    _ => Ok(ModulePreview::Other(module.clone())),
                }
            };
            AppMsg::ModuleDetailLoaded { cmid, result }
        }
        Action::LoadAnnouncementThread { discussion_id } => {
            let result = {
                let mut c = client.lock().await;
                c.get_discussion(discussion_id).await
            };
            AppMsg::ThreadLoaded {
                discussion_id,
                result,
            }
        }
        Action::DownloadUrl { label, url } => {
            let result = {
                let mut c = client.lock().await;
                download_to_downloads(&mut c, &url).await
            };
            AppMsg::DownloadFinished { label, result }
        }
        Action::DownloadModule { label, module } => {
            let result = {
                let mut c = client.lock().await;
                let attachment = if module.modname == "resource" {
                    match c.resolve_resource(module.cmid).await {
                        Ok(Some(att)) => Ok(att),
                        Ok(None) => Err(MoodleError::Other(format!(
                            "No file resolved for {}",
                            module.name
                        ))),
                        Err(err) => Err(err),
                    }
                } else if let Some(att) = module.files.first() {
                    Ok(att.clone())
                } else {
                    Err(MoodleError::Other(format!(
                        "No downloadable file for {}",
                        module.name
                    )))
                };
                match attachment {
                    Ok(att) => download_to_downloads(&mut c, &att.url).await,
                    Err(err) => Err(err),
                }
            };
            AppMsg::DownloadFinished { label, result }
        }
        Action::SyncCourse { course_id } => {
            let result = {
                let mut c = client.lock().await;
                sync_course(
                    &mut c,
                    course_id,
                    Path::new("courses"),
                    SyncOptions::default(),
                )
                .await
            };
            AppMsg::SyncFinished { result }
        }
    }
}

async fn download_to_downloads(client: &mut MoodleClient, url: &str) -> Result<(String, u64)> {
    let dir = crate::config::default_download_dir();
    std::fs::create_dir_all(&dir)?;
    let (path, bytes, _meta) = client.download_file(url, &dir).await?;
    Ok((path.to_string_lossy().to_string(), bytes))
}
