#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::{Duration as StdDuration, Instant},
};

use anyhow::{Context, Result};
use chrono::{DateTime, Datelike, Local, NaiveDate, TimeZone};
use eframe::egui::{
    self, Align, Align2, Color32, FontData, FontDefinitions, FontFamily, FontId, Layout, Margin,
    RichText, Sense, Stroke, TextEdit, Vec2, ViewportCommand,
};
use fluent_todo::{
    APP_NAME,
    i18n::Language,
    model::{Todo, TodoFilter},
    reminder::{NotificationSender, WindowsNotificationSender, due_notifications},
    storage::Database,
    windows::{DesktopHost, focus_window, hwnd_from_handle, round_window_corners},
};
use serde::{Deserialize, Serialize};
use tray_icon::{
    Icon, MouseButton, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};
use uuid::Uuid;
use windows::Win32::Foundation::HWND;

const PREFERENCES_KEY: &str = "fluent_todo_preferences";

fn main() -> eframe::Result {
    let icon = load_egui_icon();
    let viewport = egui::ViewportBuilder::default()
        .with_title(APP_NAME)
        .with_app_id("fluent-todo")
        .with_inner_size([430.0, 720.0])
        .with_min_inner_size([360.0, 520.0])
        .with_resizable(true)
        .with_decorations(false)
        .with_icon(Arc::new(icon));

    let options = eframe::NativeOptions {
        viewport,
        centered: true,
        ..Default::default()
    };

    eframe::run_native(
        APP_NAME,
        options,
        Box::new(|creation| {
            let app = FluentTodoApp::new(creation)
                .map_err(|error| -> Box<dyn std::error::Error + Send + Sync> { error.into() })?;
            Ok(Box::new(app))
        }),
    )
}

fn load_egui_icon() -> egui::IconData {
    let image = image::load_from_memory(include_bytes!("../assets/app-icon.png"))
        .expect("embedded app icon should be valid")
        .into_rgba8();
    let (width, height) = image.dimensions();
    egui::IconData {
        rgba: image.into_raw(),
        width,
        height,
    }
}

fn load_tray_icon() -> Result<Icon> {
    let image = image::load_from_memory(include_bytes!("../assets/app-icon.png"))?.into_rgba8();
    let (width, height) = image.dimensions();
    Icon::from_rgba(image.into_raw(), width, height).context("Unable to create the tray icon")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Preferences {
    filter: TodoFilter,
    desktop_pinned: bool,
    #[serde(default)]
    language: Language,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            filter: TodoFilter::All,
            desktop_pinned: false,
            language: Language::Chinese,
        }
    }
}

#[derive(Debug)]
enum ShellEvent {
    Open,
    TogglePin,
    Quit,
}

struct TrayState {
    icon: TrayIcon,
    open_item: MenuItem,
    pin_item: CheckMenuItem,
    quit_item: MenuItem,
}

impl TrayState {
    fn new(pinned: bool, language: Language) -> Result<Self> {
        let open = MenuItem::with_id(
            "open",
            language.pick("打开 Fluent Todo", "Open Fluent Todo"),
            true,
            None,
        );
        let pin = CheckMenuItem::with_id(
            "pin",
            language.pick("固定在桌面", "Pin to desktop"),
            true,
            pinned,
            None,
        );
        let separator = PredefinedMenuItem::separator();
        let quit = MenuItem::with_id("quit", language.pick("退出", "Quit"), true, None);
        let menu = Menu::with_items(&[&open, &pin, &separator, &quit])?;
        let icon = TrayIconBuilder::new()
            .with_tooltip(language.pick(
                "Fluent Todo · 待办与临期提醒",
                "Fluent Todo · Tasks and deadline reminders",
            ))
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_icon(load_tray_icon()?)
            .build()?;

        Ok(Self {
            icon,
            open_item: open,
            pin_item: pin,
            quit_item: quit,
        })
    }

    fn set_language(&self, language: Language) -> Result<()> {
        self.open_item
            .set_text(language.pick("打开 Fluent Todo", "Open Fluent Todo"));
        self.pin_item
            .set_text(language.pick("固定在桌面", "Pin to desktop"));
        self.quit_item.set_text(language.pick("退出", "Quit"));
        self.icon.set_tooltip(Some(language.pick(
            "Fluent Todo · 待办与临期提醒",
            "Fluent Todo · Tasks and deadline reminders",
        )))?;
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum MessageKind {
    Success,
    Error,
    Info,
}

struct StatusMessage {
    kind: MessageKind,
    text: String,
    created_at: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReminderChoice {
    None,
    AtDeadline,
    FifteenMinutes,
    OneHour,
    OneDay,
    Custom,
}

impl ReminderChoice {
    const ALL: [Self; 6] = [
        Self::None,
        Self::AtDeadline,
        Self::FifteenMinutes,
        Self::OneHour,
        Self::OneDay,
        Self::Custom,
    ];

    fn label(self, language: Language) -> &'static str {
        match self {
            Self::None => language.pick("不提醒", "No reminder"),
            Self::AtDeadline => language.pick("截止时提醒", "At deadline"),
            Self::FifteenMinutes => language.pick("提前 15 分钟", "15 minutes before"),
            Self::OneHour => language.pick("提前 1 小时", "1 hour before"),
            Self::OneDay => language.pick("提前 1 天", "1 day before"),
            Self::Custom => language.pick("自定义", "Custom"),
        }
    }

    fn from_minutes(value: Option<i64>) -> Self {
        match value {
            None => Self::None,
            Some(0) => Self::AtDeadline,
            Some(15) => Self::FifteenMinutes,
            Some(60) => Self::OneHour,
            Some(1_440) => Self::OneDay,
            Some(_) => Self::Custom,
        }
    }

    fn minutes(self, custom: &str, language: Language) -> std::result::Result<Option<i64>, String> {
        match self {
            Self::None => Ok(None),
            Self::AtDeadline => Ok(Some(0)),
            Self::FifteenMinutes => Ok(Some(15)),
            Self::OneHour => Ok(Some(60)),
            Self::OneDay => Ok(Some(1_440)),
            Self::Custom => {
                let value = custom.trim().parse::<i64>().map_err(|_| {
                    language
                        .pick("请输入有效的提前分钟数", "Enter a valid number of minutes")
                        .to_owned()
                })?;
                if !(0..=525_600).contains(&value) {
                    return Err(language
                        .pick(
                            "自定义提醒需在 0 到 525600 分钟之间",
                            "Custom reminder must be between 0 and 525600 minutes",
                        )
                        .to_owned());
                }
                Ok(Some(value))
            }
        }
    }
}

struct TodoEditor {
    id: Option<Uuid>,
    title: String,
    note: String,
    due_enabled: bool,
    deadline: DeadlineParts,
    reminder: ReminderChoice,
    custom_minutes: String,
    error: Option<String>,
}

#[derive(Clone, Copy)]
struct DeadlineParts {
    year: i32,
    month: i32,
    day: i32,
    hour: i32,
    minute: i32,
}

impl DeadlineParts {
    fn from_datetime(value: DateTime<Local>) -> Self {
        Self {
            year: value.year(),
            month: value.month() as i32,
            day: value.day() as i32,
            hour: chrono::Timelike::hour(&value) as i32,
            minute: chrono::Timelike::minute(&value) as i32,
        }
    }

    fn clamp_day(&mut self) {
        self.day = self.day.clamp(1, days_in_month(self.year, self.month));
    }

    fn as_naive(self) -> Option<chrono::NaiveDateTime> {
        NaiveDate::from_ymd_opt(self.year, self.month as u32, self.day as u32)?.and_hms_opt(
            self.hour as u32,
            self.minute as u32,
            0,
        )
    }
}

impl TodoEditor {
    fn create() -> Self {
        let suggested = Local::now() + chrono::Duration::hours(1);
        Self {
            id: None,
            title: String::new(),
            note: String::new(),
            due_enabled: false,
            deadline: DeadlineParts::from_datetime(suggested),
            reminder: ReminderChoice::FifteenMinutes,
            custom_minutes: "30".to_owned(),
            error: None,
        }
    }

    fn edit(todo: &Todo) -> Self {
        Self {
            id: Some(todo.id),
            title: todo.title.clone(),
            note: todo.note.clone(),
            due_enabled: todo.due_at.is_some(),
            deadline: DeadlineParts::from_datetime(todo.due_at.unwrap_or_else(Local::now)),
            reminder: ReminderChoice::from_minutes(todo.remind_before_minutes),
            custom_minutes: todo.remind_before_minutes.unwrap_or(30).to_string(),
            error: None,
        }
    }

    fn parsed_due(
        &self,
        language: Language,
    ) -> std::result::Result<Option<DateTime<Local>>, String> {
        if !self.due_enabled {
            return Ok(None);
        }
        let naive = self.deadline.as_naive().ok_or_else(|| {
            language
                .pick(
                    "请选择有效的截止日期与时间",
                    "Select a valid deadline date and time",
                )
                .to_owned()
        })?;
        Local
            .from_local_datetime(&naive)
            .single()
            .map(Some)
            .ok_or_else(|| {
                language
                    .pick(
                        "该本地时间不存在或存在歧义，请换一个时间",
                        "This local time is invalid or ambiguous; choose another time",
                    )
                    .to_owned()
            })
    }
}

struct FluentTodoApp {
    database: Database,
    todos: Vec<Todo>,
    preferences: Preferences,
    quick_add: String,
    search: String,
    editor: Option<TodoEditor>,
    delete_candidate: Option<Uuid>,
    message: Option<StatusMessage>,
    shell_events: Arc<Mutex<VecDeque<ShellEvent>>>,
    tray: TrayState,
    desktop_host: DesktopHost,
    hwnd: HWND,
    initial_pin_at: Option<Instant>,
    last_reminder_check: Instant,
    quitting: bool,
}

impl FluentTodoApp {
    fn new(creation: &eframe::CreationContext<'_>) -> Result<Self> {
        configure_fonts(&creation.egui_ctx);
        configure_style(&creation.egui_ctx);

        let database = Database::open_default()?;
        let todos = database.list()?;
        let preferences: Preferences = creation
            .storage
            .and_then(|storage| eframe::get_value(storage, PREFERENCES_KEY))
            .unwrap_or_default();
        let hwnd = hwnd_from_handle(creation)?;
        round_window_corners(hwnd);

        let shell_events = Arc::new(Mutex::new(VecDeque::new()));
        install_shell_handlers(shell_events.clone(), creation.egui_ctx.clone());
        let tray = TrayState::new(preferences.desktop_pinned, preferences.language)?;
        let desktop_host = DesktopHost::new(hwnd);
        // Winit performs a final native-window configuration immediately
        // after app construction. Delay persisted desktop attachment so it is
        // not silently reset back to a top-level window during startup.
        let initial_pin_at = preferences
            .desktop_pinned
            .then(|| Instant::now() + StdDuration::from_millis(500));

        Ok(Self {
            database,
            todos,
            preferences,
            quick_add: String::new(),
            search: String::new(),
            editor: None,
            delete_candidate: None,
            message: None,
            shell_events,
            tray,
            desktop_host,
            hwnd,
            initial_pin_at,
            last_reminder_check: Instant::now() - StdDuration::from_secs(60),
            quitting: false,
        })
    }

    fn set_message(&mut self, kind: MessageKind, text: impl Into<String>) {
        self.message = Some(StatusMessage {
            kind,
            text: text.into(),
            created_at: Instant::now(),
        });
    }

    fn toggle_language(&mut self) {
        self.preferences.language = self.preferences.language.toggled();
        let language = self.preferences.language;
        match self.tray.set_language(language) {
            Ok(()) => self.set_message(
                MessageKind::Info,
                language.pick("界面语言已切换为中文", "Interface language set to English"),
            ),
            Err(error) => self.set_message(
                MessageKind::Error,
                format!(
                    "{}: {error}",
                    language.pick("更新托盘语言失败", "Failed to update tray language")
                ),
            ),
        }
    }

    fn reload(&mut self) {
        let language = self.preferences.language;
        match self.database.list() {
            Ok(todos) => self.todos = todos,
            Err(error) => self.set_message(
                MessageKind::Error,
                format!(
                    "{}: {error}",
                    language.pick("读取任务失败", "Failed to load tasks")
                ),
            ),
        }
    }

    fn quick_create(&mut self) {
        let language = self.preferences.language;
        let title = self.quick_add.trim();
        if title.is_empty() {
            return;
        }
        let todo = Todo::new(title, Local::now());
        match self.database.save(&todo) {
            Ok(()) => {
                self.quick_add.clear();
                self.reload();
                self.set_message(
                    MessageKind::Success,
                    language.pick("任务已添加", "Task added"),
                );
            }
            Err(error) => self.set_message(
                MessageKind::Error,
                format!("{}: {error}", language.pick("保存失败", "Failed to save")),
            ),
        }
    }

    fn save_editor(&mut self) -> bool {
        let language = self.preferences.language;
        let Some(editor) = self.editor.as_mut() else {
            return false;
        };
        if editor.title.trim().is_empty() {
            editor.error = Some(
                language
                    .pick("任务标题不能为空", "Task title cannot be empty")
                    .to_owned(),
            );
            return false;
        }
        let due_at = match editor.parsed_due(language) {
            Ok(value) => value,
            Err(error) => {
                editor.error = Some(error);
                return false;
            }
        };
        let remind_before_minutes = if due_at.is_some() {
            match editor.reminder.minutes(&editor.custom_minutes, language) {
                Ok(value) => value,
                Err(error) => {
                    editor.error = Some(error);
                    return false;
                }
            }
        } else {
            None
        };

        let now = Local::now();
        let mut todo = editor
            .id
            .and_then(|id| self.todos.iter().find(|todo| todo.id == id).cloned())
            .unwrap_or_else(|| Todo::new(&editor.title, now));
        let reminder_changed =
            todo.due_at != due_at || todo.remind_before_minutes != remind_before_minutes;
        todo.title = editor.title.trim().to_owned();
        todo.note = editor.note.trim().to_owned();
        todo.due_at = due_at;
        todo.remind_before_minutes = remind_before_minutes;
        todo.updated_at = now;
        if reminder_changed {
            todo.reset_reminder();
        }

        match self.database.save(&todo) {
            Ok(()) => {
                self.editor = None;
                self.reload();
                self.set_message(
                    MessageKind::Success,
                    language.pick("任务已保存", "Task saved"),
                );
                true
            }
            Err(error) => {
                if let Some(editor) = self.editor.as_mut() {
                    editor.error = Some(format!(
                        "{}: {error}",
                        language.pick("保存失败", "Failed to save")
                    ));
                }
                false
            }
        }
    }

    fn toggle_completed(&mut self, id: Uuid) {
        let language = self.preferences.language;
        let Some(mut todo) = self.todos.iter().find(|todo| todo.id == id).cloned() else {
            return;
        };
        todo.completed = !todo.completed;
        todo.updated_at = Local::now();
        match self.database.save(&todo) {
            Ok(()) => self.reload(),
            Err(error) => self.set_message(
                MessageKind::Error,
                format!("{}: {error}", language.pick("更新失败", "Failed to update")),
            ),
        }
    }

    fn delete_todo(&mut self, id: Uuid) {
        let language = self.preferences.language;
        match self.database.delete(id) {
            Ok(true) => {
                self.delete_candidate = None;
                self.reload();
                self.set_message(
                    MessageKind::Info,
                    language.pick("任务已删除", "Task deleted"),
                );
            }
            Ok(false) => self.delete_candidate = None,
            Err(error) => self.set_message(
                MessageKind::Error,
                format!("{}: {error}", language.pick("删除失败", "Failed to delete")),
            ),
        }
    }

    fn toggle_desktop_pin(&mut self) {
        let language = self.preferences.language;
        self.initial_pin_at = None;
        let requested = !self.desktop_host.is_pinned();
        match self.desktop_host.set_pinned(requested) {
            Ok(()) => {
                self.preferences.desktop_pinned = requested;
                self.tray.pin_item.set_checked(requested);
                let text = if requested {
                    language.pick("已固定在桌面", "Pinned to desktop")
                } else {
                    language.pick("已解除桌面固定", "Desktop pin removed")
                };
                self.set_message(MessageKind::Success, text);
            }
            Err(error) => self.set_message(
                MessageKind::Error,
                format!(
                    "{}: {error}",
                    language.pick("桌面固定失败", "Desktop pin failed")
                ),
            ),
        }
    }

    fn show_window(&mut self, ctx: &egui::Context) {
        let language = self.preferences.language;
        self.initial_pin_at = None;
        let was_pinned = self.desktop_host.is_pinned() || self.preferences.desktop_pinned;
        let unpinned = if self.desktop_host.is_pinned() {
            match self.desktop_host.set_pinned(false) {
                Ok(()) => true,
                Err(error) => {
                    self.set_message(
                        MessageKind::Error,
                        format!(
                            "{}: {error}",
                            language.pick("解除桌面固定失败", "Failed to remove desktop pin")
                        ),
                    );
                    false
                }
            }
        } else {
            true
        };
        if unpinned {
            self.preferences.desktop_pinned = false;
            self.tray.pin_item.set_checked(false);
        }
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        focus_window(self.hwnd);
        if was_pinned && unpinned {
            self.set_message(
                MessageKind::Info,
                language.pick(
                    "已取消桌面固定并置于前台",
                    "Desktop pin removed; window brought to front",
                ),
            );
        }
    }

    fn process_shell_events(&mut self, ctx: &egui::Context) {
        let events: Vec<_> = self
            .shell_events
            .lock()
            .map(|mut queue| queue.drain(..).collect())
            .unwrap_or_default();
        for event in events {
            match event {
                ShellEvent::Open => self.show_window(ctx),
                ShellEvent::TogglePin => self.toggle_desktop_pin(),
                ShellEvent::Quit => {
                    self.quitting = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        }
    }

    fn check_reminders(&mut self) {
        if self.last_reminder_check.elapsed() < StdDuration::from_secs(15) {
            return;
        }
        self.last_reminder_check = Instant::now();
        let now = Local::now();
        let language = self.preferences.language;
        let due: Vec<_> = due_notifications(&self.todos, now)
            .into_iter()
            .take(5)
            .cloned()
            .collect();
        let sender = WindowsNotificationSender;
        for todo in due {
            match sender.send_deadline(&todo, now, language) {
                Ok(()) => {
                    if let Some(due_at) = todo.due_at
                        && let Err(error) = self.database.mark_reminder_sent(todo.id, due_at)
                    {
                        self.set_message(
                            MessageKind::Error,
                            format!(
                                "{}: {error}",
                                language.pick("提醒状态保存失败", "Failed to save reminder state")
                            ),
                        );
                    }
                }
                Err(error) => self.set_message(MessageKind::Error, error.to_string()),
            }
        }
        self.reload();
    }

    fn render(&mut self, ui: &mut egui::Ui) {
        let palette = Palette::for_ui(ui);
        egui::Frame::new()
            .fill(palette.background)
            .inner_margin(Margin::same(0))
            .show(ui, |ui| {
                self.title_bar(ui, palette);
                ui.add_space(4.0);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            ui.add_space(20.0);
                            ui.vertical(|ui| {
                                ui.set_width((ui.available_width() - 20.0).max(0.0));
                                self.summary_card(ui, palette);
                                ui.add_space(14.0);
                                self.quick_add_row(ui, palette);
                                ui.add_space(12.0);
                                self.filter_row(ui, palette);
                                ui.add_space(10.0);
                                self.search_row(ui, palette);
                                ui.add_space(10.0);
                                self.todo_list(ui, palette);
                                ui.add_space(24.0);
                            });
                            ui.add_space(20.0);
                        });
                    });
            });
    }

    fn title_bar(&mut self, ui: &mut egui::Ui, palette: Palette) {
        let language = self.preferences.language;
        egui::Frame::new()
            .fill(palette.surface)
            .inner_margin(Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let drag_width = (ui.available_width() - 217.0).max(80.0);
                    let pinned = self.desktop_host.is_pinned();
                    let drag_sense = if pinned {
                        Sense::hover()
                    } else {
                        Sense::click_and_drag()
                    };
                    let (drag_rect, drag_response) =
                        ui.allocate_exact_size(Vec2::new(drag_width, 30.0), drag_sense);
                    ui.painter().text(
                        drag_rect.left_center(),
                        Align2::LEFT_CENTER,
                        APP_NAME,
                        FontId::proportional(15.0),
                        palette.text,
                    );
                    if !pinned && drag_response.drag_started() {
                        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
                    }

                    let pin_text = if self.desktop_host.is_pinned() {
                        language.pick("已固定", "Pinned")
                    } else {
                        language.pick("固定", "Pin")
                    };
                    if compact_button(ui, pin_text, palette.accent_soft, palette.accent).clicked() {
                        self.toggle_desktop_pin();
                    }
                    if compact_button(
                        ui,
                        language.switch_label(),
                        palette.surface_alt,
                        palette.muted,
                    )
                    .on_hover_text(language.pick("切换到英文", "Switch to Chinese"))
                    .clicked()
                    {
                        self.toggle_language();
                    }
                    if icon_button(ui, "—", palette)
                        .on_hover_text(language.pick("最小化", "Minimize"))
                        .clicked()
                    {
                        ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true));
                    }
                    if icon_button(ui, "×", palette)
                        .on_hover_text(language.pick("隐藏到托盘", "Hide to tray"))
                        .clicked()
                    {
                        ui.ctx().send_viewport_cmd(ViewportCommand::Visible(false));
                        self.set_message(
                            MessageKind::Info,
                            language.pick(
                                "Fluent Todo 正在托盘中继续提醒",
                                "Fluent Todo is still running in the tray",
                            ),
                        );
                    }
                });
            });
    }

    fn summary_card(&self, ui: &mut egui::Ui, palette: Palette) {
        let now = Local::now();
        let language = self.preferences.language;
        let total = self.todos.len();
        let completed = self.todos.iter().filter(|todo| todo.completed).count();
        let open = total - completed;
        let progress = if total == 0 {
            0.0
        } else {
            completed as f32 / total as f32
        };

        egui::Frame::new()
            .fill(palette.hero)
            .corner_radius(18)
            .inner_margin(Margin::same(18))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(greeting(now, language))
                                .size(22.0)
                                .strong()
                                .color(Color32::WHITE),
                        );
                        ui.add_space(3.0);
                        ui.label(
                            RichText::new(format_date(now, language))
                                .size(13.0)
                                .color(Color32::from_white_alpha(210)),
                        );
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(if language == Language::English {
                                format!("{open} open {}", if open == 1 { "task" } else { "tasks" })
                            } else {
                                format!("{open} 项待办")
                            })
                            .size(14.0)
                            .strong()
                            .color(Color32::WHITE),
                        );
                    });
                });
                ui.add_space(18.0);
                ui.add(
                    egui::ProgressBar::new(progress)
                        .desired_width(ui.available_width())
                        .desired_height(7.0)
                        .fill(Color32::from_rgb(113, 235, 211))
                        .corner_radius(6.0),
                );
                ui.add_space(7.0);
                ui.label(
                    RichText::new(if total == 0 {
                        language
                            .pick("从一个清晰的小目标开始吧", "Start with one clear goal")
                            .to_owned()
                    } else {
                        if language == Language::English {
                            format!("Completed {completed} / {total}")
                        } else {
                            format!("已完成 {completed} / {total}")
                        }
                    })
                    .size(12.0)
                    .color(Color32::from_white_alpha(205)),
                );
            });
    }

    fn quick_add_row(&mut self, ui: &mut egui::Ui, palette: Palette) {
        let language = self.preferences.language;
        egui::Frame::new()
            .fill(palette.surface)
            .corner_radius(14)
            .stroke(Stroke::new(1.0, palette.border))
            .inner_margin(Margin::symmetric(12, 9))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let input_width = (ui.available_width() - 142.0).max(100.0);
                    let response = ui.add_sized(
                        [input_width, 34.0],
                        TextEdit::singleline(&mut self.quick_add)
                            .hint_text(language.pick("快速添加一个任务…", "Quickly add a task…"))
                            .frame(egui::Frame::NONE),
                    );
                    let enter = response.lost_focus()
                        && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    if accent_button(ui, language.pick("添加", "Add"), palette).clicked() || enter
                    {
                        self.quick_create();
                    }
                    let detail_response =
                        secondary_action_button(ui, language.pick("详细", "Details"), palette)
                            .on_hover_text(language.pick(
                                "新建任务并设置备注、截止时间和提醒",
                                "Create with note, deadline, and reminder",
                            ));
                    if detail_response.clicked() {
                        self.editor = Some(TodoEditor::create());
                    }
                });
            });
    }

    fn filter_row(&mut self, ui: &mut egui::Ui, palette: Palette) {
        let now = Local::now();
        let language = self.preferences.language;
        let has_upcoming = self
            .todos
            .iter()
            .any(|todo| TodoFilter::Upcoming.matches(todo, now));
        ui.horizontal_wrapped(|ui| {
            for filter in TodoFilter::ALL {
                let selected = self.preferences.filter == filter;
                let button =
                    egui::Button::new(RichText::new(filter.label(language)).size(12.5).color(
                        if selected {
                            Color32::WHITE
                        } else {
                            palette.muted
                        },
                    ))
                    .fill(if selected {
                        palette.accent
                    } else {
                        palette.surface_alt
                    })
                    .stroke(Stroke::NONE)
                    .corner_radius(10)
                    .min_size(Vec2::new(
                        if language == Language::English {
                            68.0
                        } else {
                            74.0
                        },
                        31.0,
                    ));
                let response = ui.add(button);
                if filter == TodoFilter::Upcoming && has_upcoming {
                    let center = response.rect.right_top() + Vec2::new(-5.0, 5.0);
                    ui.painter()
                        .circle_filled(center, 4.2, Color32::from_rgb(235, 67, 82));
                    ui.painter().circle_stroke(
                        center,
                        4.2,
                        Stroke::new(
                            1.2,
                            if selected {
                                palette.accent
                            } else {
                                palette.surface_alt
                            },
                        ),
                    );
                }
                if response.clicked() {
                    self.preferences.filter = filter;
                }
            }
        });
    }

    fn search_row(&mut self, ui: &mut egui::Ui, palette: Palette) {
        let language = self.preferences.language;
        egui::Frame::new()
            .fill(palette.surface_alt)
            .corner_radius(10)
            .inner_margin(Margin::symmetric(10, 5))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(language.pick("查找", "Find"))
                            .size(12.0)
                            .color(palette.muted),
                    );
                    let input_width = ui.available_width().max(80.0);
                    ui.add_sized(
                        [input_width, 29.0],
                        TextEdit::singleline(&mut self.search)
                            .hint_text(language.pick("搜索标题或备注", "Search titles or notes"))
                            .frame(egui::Frame::NONE),
                    );
                });
            });
    }

    fn todo_list(&mut self, ui: &mut egui::Ui, palette: Palette) {
        let now = Local::now();
        let language = self.preferences.language;
        let needle = self.search.trim().to_lowercase();
        let visible: Vec<_> = self
            .todos
            .iter()
            .filter(|todo| self.preferences.filter.matches(todo, now))
            .filter(|todo| {
                needle.is_empty()
                    || todo.title.to_lowercase().contains(&needle)
                    || todo.note.to_lowercase().contains(&needle)
            })
            .cloned()
            .collect();

        if visible.is_empty() {
            egui::Frame::new()
                .fill(palette.surface)
                .corner_radius(16)
                .stroke(Stroke::new(1.0, palette.border))
                .inner_margin(Margin::same(28))
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new("✓").size(34.0).color(palette.accent));
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(language.pick("这里很清爽", "All clear"))
                                .size(16.0)
                                .strong()
                                .color(palette.text),
                        );
                        ui.label(
                            RichText::new(empty_hint(self.preferences.filter, language))
                                .size(12.0)
                                .color(palette.muted),
                        );
                    });
                });
            return;
        }

        enum Action {
            Toggle(Uuid),
            Edit(Uuid),
            Delete(Uuid),
        }
        let mut action = None;
        for todo in visible {
            egui::Frame::new()
                .fill(palette.surface)
                .corner_radius(14)
                .stroke(Stroke::new(
                    1.0,
                    if todo.is_overdue(now) {
                        palette.danger_soft
                    } else {
                        palette.border
                    },
                ))
                .inner_margin(Margin::same(13))
                .show(ui, |ui| {
                    ui.horizontal_top(|ui| {
                        let mut checked = todo.completed;
                        if ui.checkbox(&mut checked, "").changed() {
                            action = Some(Action::Toggle(todo.id));
                        }
                        ui.vertical(|ui| {
                            ui.set_width((ui.available_width() - 78.0).max(90.0));
                            let mut title =
                                RichText::new(&todo.title)
                                    .size(15.0)
                                    .color(if todo.completed {
                                        palette.muted
                                    } else {
                                        palette.text
                                    });
                            if todo.completed {
                                title = title.strikethrough();
                            }
                            ui.label(title);
                            if !todo.note.is_empty() {
                                ui.add_space(3.0);
                                ui.label(RichText::new(&todo.note).size(12.0).color(palette.muted));
                            }
                            if let Some(due_at) = todo.due_at {
                                ui.add_space(7.0);
                                let (label, color) =
                                    due_label(due_at, now, todo.completed, palette, language);
                                ui.label(RichText::new(label).size(11.5).strong().color(color));
                            }
                        });
                        ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
                            if small_text_button(
                                ui,
                                language.pick("删除", "Delete"),
                                palette.danger,
                                palette,
                            )
                            .clicked()
                            {
                                action = Some(Action::Delete(todo.id));
                            }
                            if small_text_button(
                                ui,
                                language.pick("编辑", "Edit"),
                                palette.accent,
                                palette,
                            )
                            .clicked()
                            {
                                action = Some(Action::Edit(todo.id));
                            }
                        });
                    });
                });
            ui.add_space(8.0);
        }

        match action {
            Some(Action::Toggle(id)) => self.toggle_completed(id),
            Some(Action::Edit(id)) => {
                if let Some(todo) = self.todos.iter().find(|todo| todo.id == id) {
                    self.editor = Some(TodoEditor::edit(todo));
                }
            }
            Some(Action::Delete(id)) => self.delete_candidate = Some(id),
            None => {}
        }
    }

    fn editor_window(&mut self, ctx: &egui::Context) {
        let language = self.preferences.language;
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        let mut save = false;
        let mut cancel = false;
        egui::Window::new(if editor.id.is_some() {
            language.pick("编辑任务", "Edit task")
        } else {
            language.pick("新建任务", "New task")
        })
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .collapsible(false)
        .resizable(false)
        .default_width(360.0)
        .show(ctx, |ui| {
            ui.label(RichText::new(language.pick("任务标题", "Task title")).strong());
            ui.add_sized(
                [ui.available_width(), 36.0],
                TextEdit::singleline(&mut editor.title)
                    .hint_text(language.pick("要完成什么？", "What needs to be done?")),
            );
            ui.add_space(10.0);
            ui.label(RichText::new(language.pick("备注", "Notes")).strong());
            ui.add_sized(
                [ui.available_width(), 72.0],
                TextEdit::multiline(&mut editor.note)
                    .hint_text(language.pick("补充一些细节（可选）", "Add details (optional)")),
            );
            ui.add_space(10.0);
            ui.checkbox(
                &mut editor.due_enabled,
                language.pick("设置截止时间（DDL）", "Set deadline"),
            );
            if editor.due_enabled {
                let palette = Palette::for_ui(ui);
                ui.add_space(8.0);
                ui.label(
                    RichText::new(language.pick(
                        "滚动或上下拖动选择截止日期与时间",
                        "Scroll or drag vertically to choose a date and time",
                    ))
                    .size(11.5)
                    .color(palette.muted),
                );
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    wheel_picker(
                        ui,
                        language.pick("年", "Year"),
                        &mut editor.deadline.year,
                        2000,
                        2100,
                        66.0,
                        false,
                        palette,
                        language,
                    );
                    wheel_picker(
                        ui,
                        language.pick("月", "Month"),
                        &mut editor.deadline.month,
                        1,
                        12,
                        50.0,
                        true,
                        palette,
                        language,
                    );
                    editor.deadline.clamp_day();
                    let max_day = days_in_month(editor.deadline.year, editor.deadline.month);
                    wheel_picker(
                        ui,
                        language.pick("日", "Day"),
                        &mut editor.deadline.day,
                        1,
                        max_day,
                        50.0,
                        true,
                        palette,
                        language,
                    );
                    wheel_picker(
                        ui,
                        language.pick("时", "Hour"),
                        &mut editor.deadline.hour,
                        0,
                        23,
                        50.0,
                        true,
                        palette,
                        language,
                    );
                    wheel_picker(
                        ui,
                        language.pick("分", "Min"),
                        &mut editor.deadline.minute,
                        0,
                        59,
                        50.0,
                        true,
                        palette,
                        language,
                    );
                });
                ui.add_space(9.0);
                ui.horizontal(|ui| {
                    ui.label(language.pick("提醒", "Reminder"));
                    egui::ComboBox::from_id_salt("reminder_choice")
                        .selected_text(editor.reminder.label(language))
                        .show_ui(ui, |ui| {
                            for choice in ReminderChoice::ALL {
                                ui.selectable_value(
                                    &mut editor.reminder,
                                    choice,
                                    choice.label(language),
                                );
                            }
                        });
                    if editor.reminder == ReminderChoice::Custom {
                        ui.add(
                            TextEdit::singleline(&mut editor.custom_minutes)
                                .desired_width(64.0)
                                .hint_text(language.pick("分钟", "min")),
                        );
                        ui.label(language.pick("分钟前", "minutes before"));
                    }
                });
            }
            if let Some(error) = &editor.error {
                ui.add_space(8.0);
                ui.colored_label(Color32::from_rgb(211, 65, 82), error);
            }
            ui.add_space(16.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button(language.pick("保存", "Save")).clicked() {
                    save = true;
                }
                if ui.button(language.pick("取消", "Cancel")).clicked() {
                    cancel = true;
                }
            });
        });
        if save {
            self.save_editor();
        }
        if cancel {
            self.editor = None;
        }
    }

    fn delete_window(&mut self, ctx: &egui::Context) {
        let language = self.preferences.language;
        let Some(id) = self.delete_candidate else {
            return;
        };
        let title = self
            .todos
            .iter()
            .find(|todo| todo.id == id)
            .map(|todo| todo.title.as_str())
            .unwrap_or(language.pick("这个任务", "this task"));
        let mut confirm = false;
        let mut cancel = false;
        egui::Window::new(language.pick("删除任务", "Delete task"))
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.label(if language == Language::English {
                    format!("Delete “{title}”? This action cannot be undone.")
                } else {
                    format!("确定删除“{title}”吗？此操作无法撤销。")
                });
                ui.add_space(14.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(language.pick("确认删除", "Delete")).clicked() {
                        confirm = true;
                    }
                    if ui.button(language.pick("取消", "Cancel")).clicked() {
                        cancel = true;
                    }
                });
            });
        if confirm {
            self.delete_todo(id);
        }
        if cancel {
            self.delete_candidate = None;
        }
    }

    fn status_overlay(&mut self, ctx: &egui::Context) {
        if self
            .message
            .as_ref()
            .is_some_and(|message| message.created_at.elapsed() > StdDuration::from_secs(4))
        {
            self.message = None;
            return;
        }
        let Some(message) = &self.message else {
            return;
        };
        let color = match message.kind {
            MessageKind::Success => Color32::from_rgb(22, 151, 116),
            MessageKind::Error => Color32::from_rgb(202, 61, 78),
            MessageKind::Info => Color32::from_rgb(60, 106, 202),
        };
        egui::Area::new("status_message".into())
            .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, -20.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(color)
                    .corner_radius(11)
                    .inner_margin(Margin::symmetric(15, 9))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(&message.text)
                                .size(12.0)
                                .color(Color32::WHITE),
                        );
                    });
            });
    }
}

impl eframe::App for FluentTodoApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let language = self.preferences.language;
        if self
            .initial_pin_at
            .is_some_and(|pin_at| Instant::now() >= pin_at)
        {
            self.initial_pin_at = None;
            match self.desktop_host.set_pinned(true) {
                Ok(()) => self.desktop_host.show(),
                Err(error) => {
                    self.preferences.desktop_pinned = false;
                    self.tray.pin_item.set_checked(false);
                    self.set_message(
                        MessageKind::Error,
                        format!(
                            "{}: {error}",
                            language.pick("恢复桌面固定失败", "Failed to restore desktop pin")
                        ),
                    );
                }
            }
        }
        if ctx.input(|input| input.viewport().close_requested()) && !self.quitting {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            self.set_message(
                MessageKind::Info,
                language.pick(
                    "应用已隐藏到托盘，提醒仍会继续",
                    "App hidden to tray; reminders remain active",
                ),
            );
        }
        self.process_shell_events(ctx);
        self.check_reminders();
        ctx.request_repaint_after(StdDuration::from_secs(1));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.render(ui);
        self.editor_window(ui.ctx());
        self.delete_window(ui.ctx());
        self.status_overlay(ui.ctx());
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, PREFERENCES_KEY, &self.preferences);
    }
}

fn install_shell_handlers(queue: Arc<Mutex<VecDeque<ShellEvent>>>, context: egui::Context) {
    let tray_queue = queue.clone();
    let tray_context = context.clone();
    TrayIconEvent::set_event_handler(Some(move |event| {
        let should_open = matches!(
            event,
            TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                ..
            }
        );
        if should_open {
            if let Ok(mut events) = tray_queue.lock() {
                events.push_back(ShellEvent::Open);
            }
            tray_context.request_repaint();
        }
    }));

    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        let action = match event.id.0.as_str() {
            "open" => Some(ShellEvent::Open),
            "pin" => Some(ShellEvent::TogglePin),
            "quit" => Some(ShellEvent::Quit),
            _ => None,
        };
        if let Some(action) = action {
            if let Ok(mut events) = queue.lock() {
                events.push_back(action);
            }
            context.request_repaint();
        }
    }));
}

fn configure_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\Deng.ttf") {
        fonts
            .font_data
            .insert("dengxian".to_owned(), Arc::new(FontData::from_owned(bytes)));
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            fonts
                .families
                .entry(family)
                .or_default()
                .insert(0, "dengxian".to_owned());
        }
    }
    ctx.set_fonts(fonts);
}

fn configure_style(ctx: &egui::Context) {
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        ctx.style_mut_of(theme, |style| {
            style.spacing.item_spacing = Vec2::new(8.0, 8.0);
            style.spacing.button_padding = Vec2::new(12.0, 7.0);
            style.visuals.widgets.noninteractive.corner_radius = 9.into();
            style.visuals.widgets.inactive.corner_radius = 9.into();
            style.visuals.widgets.hovered.corner_radius = 9.into();
            style.visuals.widgets.active.corner_radius = 9.into();
            style.visuals.selection.bg_fill = Color32::from_rgb(72, 104, 224);
        });
    }
}

#[derive(Clone, Copy)]
struct Palette {
    background: Color32,
    surface: Color32,
    surface_alt: Color32,
    hero: Color32,
    text: Color32,
    muted: Color32,
    border: Color32,
    accent: Color32,
    accent_soft: Color32,
    warning: Color32,
    danger: Color32,
    danger_soft: Color32,
}

impl Palette {
    fn for_ui(ui: &egui::Ui) -> Self {
        if ui.visuals().dark_mode {
            Self {
                background: Color32::from_rgb(19, 21, 29),
                surface: Color32::from_rgb(29, 32, 43),
                surface_alt: Color32::from_rgb(37, 41, 55),
                hero: Color32::from_rgb(65, 83, 199),
                text: Color32::from_rgb(239, 241, 248),
                muted: Color32::from_rgb(157, 164, 184),
                border: Color32::from_rgb(51, 56, 73),
                accent: Color32::from_rgb(101, 126, 244),
                accent_soft: Color32::from_rgb(44, 54, 91),
                warning: Color32::from_rgb(240, 177, 82),
                danger: Color32::from_rgb(239, 102, 119),
                danger_soft: Color32::from_rgb(116, 53, 64),
            }
        } else {
            Self {
                background: Color32::from_rgb(244, 246, 252),
                surface: Color32::WHITE,
                surface_alt: Color32::from_rgb(238, 241, 249),
                hero: Color32::from_rgb(76, 91, 211),
                text: Color32::from_rgb(31, 35, 52),
                muted: Color32::from_rgb(110, 118, 142),
                border: Color32::from_rgb(224, 228, 239),
                accent: Color32::from_rgb(76, 99, 226),
                accent_soft: Color32::from_rgb(231, 235, 255),
                warning: Color32::from_rgb(192, 119, 20),
                danger: Color32::from_rgb(202, 61, 78),
                danger_soft: Color32::from_rgb(246, 198, 205),
            }
        }
    }
}

fn days_in_month(year: i32, month: i32) -> i32 {
    match month {
        2 if year % 400 == 0 || (year % 4 == 0 && year % 100 != 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

#[allow(clippy::too_many_arguments)]
fn wheel_picker(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut i32,
    min: i32,
    max: i32,
    width: f32,
    pad_two: bool,
    palette: Palette,
    language: Language,
) -> egui::Response {
    ui.allocate_ui_with_layout(
        Vec2::new(width, 104.0),
        Layout::top_down(Align::Center),
        |ui| {
            ui.label(RichText::new(label).size(10.5).color(palette.muted));
            let (rect, response) =
                ui.allocate_exact_size(Vec2::new(width, 84.0), Sense::click_and_drag());

            let mut step = 0;
            if response.hovered() {
                let scroll = ui.ctx().input_mut(|input| {
                    let scroll = input.smooth_scroll_delta.y;
                    input.smooth_scroll_delta.y = 0.0;
                    scroll
                });
                if scroll.abs() > 0.5 {
                    step = if scroll > 0.0 { -1 } else { 1 };
                }
            }
            let drag_state_id = response.id.with("drag_accumulator");
            if response.drag_started() {
                ui.data_mut(|data| data.insert_temp(drag_state_id, 0.0_f32));
            }
            if response.dragged() {
                let pointer_delta = ui.input(|input| input.pointer.delta().y);
                let mut accumulator = ui
                    .data(|data| data.get_temp::<f32>(drag_state_id))
                    .unwrap_or_default();
                step += picker_drag_steps(&mut accumulator, pointer_delta);
                ui.data_mut(|data| data.insert_temp(drag_state_id, accumulator));
            }
            if response.drag_stopped() {
                ui.data_mut(|data| data.remove::<f32>(drag_state_id));
            }
            if response.clicked()
                && let Some(pointer) = response.interact_pointer_pos()
            {
                if pointer.y < rect.center().y - 9.0 {
                    step = -1;
                } else if pointer.y > rect.center().y + 9.0 {
                    step = 1;
                }
            }
            if step != 0 {
                *value = wrap_picker_value(*value, step, min, max);
                let started_at = ui.input(|input| input.time);
                let initial_offset = 26.0 * step.clamp(-4, 4) as f32;
                ui.data_mut(|data| {
                    data.insert_temp(
                        response.id.with("scroll_animation"),
                        (started_at, initial_offset),
                    );
                });
                ui.ctx().request_repaint();
            }

            let animation_id = response.id.with("scroll_animation");
            let now = ui.input(|input| input.time);
            let animation_offset = ui
                .data(|data| data.get_temp::<(f64, f32)>(animation_id))
                .map_or(0.0, |(started_at, initial_offset)| {
                    let progress = ((now - started_at) / 0.16).clamp(0.0, 1.0) as f32;
                    if progress < 1.0 {
                        ui.ctx().request_repaint();
                        initial_offset * (1.0 - progress).powi(3)
                    } else {
                        ui.data_mut(|data| data.remove::<(f64, f32)>(animation_id));
                        0.0
                    }
                });
            let format_value = |number: i32| {
                if pad_two {
                    format!("{number:02}")
                } else {
                    number.to_string()
                }
            };
            let painter = ui.painter_at(rect);
            painter.rect_filled(
                rect,
                10.0,
                if response.hovered() {
                    palette.accent_soft
                } else {
                    palette.surface_alt
                },
            );
            let selected_rect =
                egui::Rect::from_center_size(rect.center(), Vec2::new(rect.width() - 6.0, 28.0));
            painter.rect_filled(selected_rect, 7.0, palette.surface);
            for relative in -5..=5 {
                let position =
                    rect.center() + Vec2::new(0.0, relative as f32 * 26.0 + animation_offset);
                if position.y < rect.top() - 4.0 || position.y > rect.bottom() + 4.0 {
                    continue;
                }
                let distance = (position.y - rect.center().y).abs();
                let emphasis = (1.0 - distance / 26.0).clamp(0.0, 1.0);
                let edge_fade = (1.0 - distance / (rect.height() * 0.62)).clamp(0.22, 1.0);
                let color = if emphasis > 0.5 {
                    palette.accent
                } else {
                    palette.muted.gamma_multiply(edge_fade)
                };
                painter.text(
                    position,
                    Align2::CENTER_CENTER,
                    format_value(wrap_picker_value(*value, relative, min, max)),
                    FontId::proportional(11.0 + 5.0 * emphasis),
                    color,
                );
            }
            response
                .on_hover_cursor(egui::CursorIcon::ResizeVertical)
                .on_hover_text(language.pick(
                    "按住上下拖动、滚动鼠标滚轮，或点击上下数值",
                    "Drag vertically, use the mouse wheel, or click the values",
                ))
        },
    )
    .inner
}

fn wrap_picker_value(value: i32, step: i32, min: i32, max: i32) -> i32 {
    min + (value - min + step).rem_euclid(max - min + 1)
}

fn picker_drag_steps(accumulator: &mut f32, delta_y: f32) -> i32 {
    const PIXELS_PER_STEP: f32 = 18.0;
    *accumulator += delta_y;
    let mut steps = 0;
    while *accumulator <= -PIXELS_PER_STEP {
        *accumulator += PIXELS_PER_STEP;
        steps += 1;
    }
    while *accumulator >= PIXELS_PER_STEP {
        *accumulator -= PIXELS_PER_STEP;
        steps -= 1;
    }
    steps
}

fn accent_button(ui: &mut egui::Ui, text: &str, palette: Palette) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).strong().color(Color32::WHITE))
            .fill(palette.accent)
            .stroke(Stroke::NONE)
            .corner_radius(10)
            .min_size(Vec2::new(66.0, 34.0)),
    )
}

fn secondary_action_button(ui: &mut egui::Ui, text: &str, palette: Palette) -> egui::Response {
    ui.add(
        egui::Button::new(
            RichText::new(text)
                .size(12.5)
                .strong()
                .color(palette.accent),
        )
        .fill(palette.accent_soft)
        .stroke(Stroke::NONE)
        .corner_radius(10)
        .min_size(Vec2::new(60.0, 34.0)),
    )
}

fn compact_button(ui: &mut egui::Ui, text: &str, fill: Color32, color: Color32) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).size(11.5).strong().color(color))
            .fill(fill)
            .stroke(Stroke::NONE)
            .corner_radius(9)
            .min_size(Vec2::new(51.0, 29.0)),
    )
}

fn icon_button(ui: &mut egui::Ui, text: &str, palette: Palette) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).size(16.0).color(palette.muted))
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::NONE)
            .corner_radius(8)
            .min_size(Vec2::new(30.0, 29.0)),
    )
}

fn small_text_button(
    ui: &mut egui::Ui,
    text: &str,
    color: Color32,
    palette: Palette,
) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).size(11.0).color(color))
            .fill(palette.surface_alt)
            .stroke(Stroke::NONE)
            .corner_radius(8),
    )
}

fn greeting(now: DateTime<Local>, language: Language) -> &'static str {
    match now.hour() {
        0..=5 => language.pick("夜深了，慢慢来", "Late night"),
        6..=10 => language.pick("早上好，开始行动吧", "Good morning"),
        11..=13 => language.pick("中午好，保持节奏", "Good afternoon"),
        14..=18 => language.pick("下午好，继续专注", "Good afternoon"),
        _ => language.pick("晚上好，轻松收尾", "Good evening"),
    }
}

fn format_date(now: DateTime<Local>, language: Language) -> String {
    let weekday = match (language, now.weekday().number_from_monday()) {
        (Language::Chinese, 1) => "星期一",
        (Language::Chinese, 2) => "星期二",
        (Language::Chinese, 3) => "星期三",
        (Language::Chinese, 4) => "星期四",
        (Language::Chinese, 5) => "星期五",
        (Language::Chinese, 6) => "星期六",
        (Language::Chinese, _) => "星期日",
        (Language::English, 1) => "Monday",
        (Language::English, 2) => "Tuesday",
        (Language::English, 3) => "Wednesday",
        (Language::English, 4) => "Thursday",
        (Language::English, 5) => "Friday",
        (Language::English, 6) => "Saturday",
        (Language::English, _) => "Sunday",
    };
    if language == Language::English {
        let month = [
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ][now.month0() as usize];
        format!("{month} {}, {} · {weekday}", now.day(), now.year())
    } else {
        format!(
            "{}年{}月{}日 · {weekday}",
            now.year(),
            now.month(),
            now.day()
        )
    }
}

fn due_label(
    due: DateTime<Local>,
    now: DateTime<Local>,
    completed: bool,
    palette: Palette,
    language: Language,
) -> (String, Color32) {
    if completed {
        return (
            if language == Language::English {
                format!("Due {}", due.format("%b %d, %H:%M"))
            } else {
                format!("截止 {}", due.format("%m月%d日 %H:%M"))
            },
            palette.muted,
        );
    }
    if due < now {
        (
            if language == Language::English {
                format!("Overdue · {}", due.format("%b %d, %H:%M"))
            } else {
                format!("已逾期 · {}", due.format("%m月%d日 %H:%M"))
            },
            palette.danger,
        )
    } else if due.date_naive() == now.date_naive() {
        (
            if language == Language::English {
                format!("Due today at {}", due.format("%H:%M"))
            } else {
                format!("今天 {} 截止", due.format("%H:%M"))
            },
            palette.warning,
        )
    } else {
        (
            if language == Language::English {
                format!("Due {}", due.format("%b %d, %H:%M"))
            } else {
                format!("{} 截止", due.format("%m月%d日 %H:%M"))
            },
            palette.accent,
        )
    }
}

fn empty_hint(filter: TodoFilter, language: Language) -> &'static str {
    match filter {
        TodoFilter::Today => language.pick(
            "今天没有设置截止时间的任务",
            "No tasks with a deadline today",
        ),
        TodoFilter::Upcoming => language.pick(
            "未来 24 小时内没有即将到期的任务",
            "No tasks due within the next 24 hours",
        ),
        TodoFilter::All => language.pick(
            "添加一项待办，开始推进你的计划",
            "Add a task and move your plan forward",
        ),
        TodoFilter::Completed => language.pick(
            "完成任务后，它们会出现在这里",
            "Completed tasks will appear here",
        ),
    }
}

trait DateTimeHour {
    fn hour(&self) -> u32;
}

impl DateTimeHour for DateTime<Local> {
    fn hour(&self) -> u32 {
        chrono::Timelike::hour(self)
    }
}

#[cfg(test)]
mod ui_tests {
    use super::{days_in_month, picker_drag_steps, wrap_picker_value};

    #[test]
    fn date_picker_handles_leap_years() {
        assert_eq!(days_in_month(2028, 2), 29);
        assert_eq!(days_in_month(2100, 2), 28);
        assert_eq!(days_in_month(2026, 4), 30);
    }

    #[test]
    fn wheel_picker_wraps_at_both_ends() {
        assert_eq!(wrap_picker_value(12, 1, 1, 12), 1);
        assert_eq!(wrap_picker_value(0, -1, 0, 59), 59);
    }

    #[test]
    fn dragging_picker_converts_distance_to_steps() {
        let mut accumulator = 0.0;
        assert_eq!(picker_drag_steps(&mut accumulator, -10.0), 0);
        assert_eq!(picker_drag_steps(&mut accumulator, -12.0), 1);
        assert_eq!(picker_drag_steps(&mut accumulator, 40.0), -2);
    }
}
