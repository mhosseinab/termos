use crate::git::{GitState, GitTab};
use crate::config::{config_path, data_dir, save_config, CustomAppConfig, TermosConfig};
use crate::notifications::{
    drain_external_clipboard, drain_external_notifications, Toast,
};
use crate::project::load_project_recipe;
use crate::pty_term::PtyTerminal;
use crate::session::{load_session, resolve_app_by_name, restore_into_app, save_session};
use crate::store::{filtered_store_indices, is_installed, EntryKind, PkgManager, STORE_CATALOG, STORE_CATEGORIES};
use crate::sysinfo::SysTelemetry;
use crate::theme::{self, ThemePreset};
use crate::ui::wallpaper::{discover_custom_wallpapers, WallpaperKind};
use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use std::collections::HashMap;
use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

pub const WORKSPACE_COUNT: usize = 4;

#[cfg(test)]
mod paste_tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InputModal {
    QuickTray,
    Palette,
    AddApp,
    Project,
    Help,
    Clipboard,
    Launcher,
}

fn append_paste_to_field(field: &mut String, text: &str, max_chars: usize) {
    let remaining = max_chars.saturating_sub(field.chars().count());
    let clean = crate::notifications::sanitize_ipc_text(text);
    field.extend(clean.chars().take(remaining));
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BuiltInApp {
    Files,
    Terminal,
    Code,
    Git,
    Messages,
    Ai,
    Monitor,
    Notes,
    Store,
    Settings,
}

impl BuiltInApp {
    pub const ALL: [BuiltInApp; 10] = [
        BuiltInApp::Files,
        BuiltInApp::Terminal,
        BuiltInApp::Code,
        BuiltInApp::Git,
        BuiltInApp::Messages,
        BuiltInApp::Ai,
        BuiltInApp::Monitor,
        BuiltInApp::Notes,
        BuiltInApp::Store,
        BuiltInApp::Settings,
    ];

    pub const DEFAULT_DOCK: [&'static str; 7] = [
        "files",
        "terminal",
        "code",
        "git",
        "messages",
        "store",
        "settings",
    ];

    pub fn slug(self) -> &'static str {
        match self {
            BuiltInApp::Files => "files",
            BuiltInApp::Terminal => "terminal",
            BuiltInApp::Code => "code",
            BuiltInApp::Git => "git",
            BuiltInApp::Messages => "messages",
            BuiltInApp::Ai => "ai",
            BuiltInApp::Monitor => "monitor",
            BuiltInApp::Notes => "notes",
            BuiltInApp::Store => "store",
            BuiltInApp::Settings => "settings",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LauncherEntry {
    App(AppId),
    StoreInstalled(usize),
}

#[derive(Debug, Clone)]
pub struct NoteFile {
    pub name: String,
    pub path: PathBuf,
}

pub struct TerminalTab {
    pub title: String,
    pub primary: PtyTerminal,
    pub split: Option<PtyTerminal>,
    pub focus_split: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AppId {
    BuiltIn(BuiltInApp),
    Custom(usize),
}

#[derive(Debug, Clone)]
pub struct WindowState {
    pub id: AppId,
    pub rect: Option<Rect>,
    pub minimized: bool,
    pub maximized: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapZone {
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Fullscreen,
}

pub fn snap_rect(zone: SnapZone, desk: Rect) -> Rect {
    let half_w = desk.width / 2;
    let right_w = desk.width.saturating_sub(half_w);
    let half_h = desk.height / 2;
    let bottom_h = desk.height.saturating_sub(half_h);
    match zone {
        SnapZone::Left => Rect::new(desk.x, desk.y, half_w, desk.height),
        SnapZone::Right => Rect::new(desk.x + half_w, desk.y, right_w, desk.height),
        SnapZone::TopLeft => Rect::new(desk.x, desk.y, half_w, half_h),
        SnapZone::TopRight => Rect::new(desk.x + half_w, desk.y, right_w, half_h),
        SnapZone::BottomLeft => Rect::new(desk.x, desk.y + half_h, half_w, bottom_h),
        SnapZone::BottomRight => Rect::new(desk.x + half_w, desk.y + half_h, right_w, bottom_h),
        SnapZone::Fullscreen => desk,
    }
}

pub fn detect_edge_snap_zone(col: u16, row: u16, desk: Rect) -> Option<SnapZone> {
    if desk.width < 32 || desk.height < 12 {
        return None;
    }
    let at_left = col <= desk.x.saturating_add(2);
    let at_right = col >= desk.x.saturating_add(desk.width).saturating_sub(3);
    let at_top = row <= desk.y.saturating_add(1);
    let at_bottom = row >= desk.y.saturating_add(desk.height).saturating_sub(2);
    match (at_left, at_right, at_top, at_bottom) {
        (true, _, true, _) => Some(SnapZone::TopLeft),
        (_, true, true, _) => Some(SnapZone::TopRight),
        (true, _, _, true) => Some(SnapZone::BottomLeft),
        (_, true, _, true) => Some(SnapZone::BottomRight),
        (true, _, _, _) => Some(SnapZone::Left),
        (_, true, _, _) => Some(SnapZone::Right),
        (_, _, true, _) if row <= desk.y => Some(SnapZone::Fullscreen),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy)]
pub enum DragMode {
    Move {
        id: AppId,
        offset_x: u16,
        offset_y: u16,
    },
    Resize {
        id: AppId,
        start_col: u16,
        start_row: u16,
        orig_w: u16,
        orig_h: u16,
    },
}

#[derive(Debug, Default, Clone)]
pub struct Workspace {
    pub windows: Vec<WindowState>,
    pub focused: Option<AppId>,
}

impl Workspace {
    pub fn visible_windows(&self) -> Vec<&WindowState> {
        if let Some(maxed) = self
            .windows
            .iter()
            .rev()
            .find(|w| !w.minimized && w.maximized)
        {
            return vec![maxed];
        }
        self.windows.iter().filter(|w| !w.minimized).collect()
    }

    pub fn has_open_windows(&self) -> bool {
        !self.windows.is_empty()
    }

    pub fn bring_to_front(&mut self, id: AppId) {
        let Some(pos) = self.windows.iter().position(|w| w.id == id) else {
            return;
        };
        for w in &mut self.windows {
            if w.id != id {
                w.maximized = false;
            }
        }
        let mut win = self.windows.remove(pos);
        win.minimized = false;
        self.windows.push(win);
        self.focused = Some(id);
    }

    pub fn open_or_focus(&mut self, id: AppId, desktop_area: Rect) {
        if let Some(pos) = self.windows.iter().position(|w| w.id == id) {
            for w in &mut self.windows {
                if w.id != id {
                    w.maximized = false;
                }
            }
            let mut win = self.windows.remove(pos);
            win.minimized = false;
            self.windows.push(win);
            self.focused = Some(id);
            return;
        }
        for w in &mut self.windows {
            w.maximized = false;
        }
        let rect = default_floating_rect(self.windows.len(), desktop_area);
        self.windows.push(WindowState {
            id,
            rect: Some(rect),
            minimized: false,
            maximized: false,
        });
        self.focused = Some(id);
    }

    pub fn toggle_minimize(&mut self, id: AppId) {
        if let Some(win) = self.windows.iter_mut().find(|w| w.id == id) {
            win.minimized = !win.minimized;
            if win.minimized && self.focused == Some(id) {
                self.focused = self
                    .windows
                    .iter()
                    .rev()
                    .find(|w| !w.minimized)
                    .map(|w| w.id);
            } else if !win.minimized {
                self.bring_to_front(id);
            }
        }
    }

    pub fn toggle_maximize(&mut self, id: AppId) {
        let currently_max = self
            .windows
            .iter()
            .find(|w| w.id == id)
            .map(|w| w.maximized)
            .unwrap_or(false);
        for w in &mut self.windows {
            w.maximized = w.id == id && !currently_max;
        }
        self.bring_to_front(id);
    }

    pub fn close(&mut self, id: AppId) {
        self.windows.retain(|w| w.id != id);
        if self.focused == Some(id) {
            self.focused = self
                .windows
                .iter()
                .rev()
                .find(|w| !w.minimized)
                .map(|w| w.id);
        }
    }

    pub fn auto_tile(&mut self, desktop_area: Rect) {
        let vis_ids: Vec<AppId> = self
            .windows
            .iter()
            .filter(|w| !w.minimized)
            .map(|w| w.id)
            .take(16)
            .collect();
        if vis_ids.is_empty() || desktop_area.width < 30 || desktop_area.height < 10 {
            return;
        }
        let n = vis_ids.len() as u16;
        let pad_x = 2u16;
        let pad_y = 1u16;
        let gap = 2u16;
        let inner_w = desktop_area.width.saturating_sub(pad_x.saturating_mul(2));
        let inner_h = desktop_area.height.saturating_sub(pad_y.saturating_mul(2));
        let max_cols = (inner_w.saturating_add(gap) / (24 + gap)).max(1);
        let cols = n.min(max_cols).max(1);
        let rows = n.div_ceil(cols).max(1);
        let each_w = inner_w
            .saturating_sub(gap.saturating_mul(cols.saturating_sub(1)))
            / cols;
        let each_w = each_w.max(24).min(inner_w.max(1));
        let each_h = inner_h
            .saturating_sub(rows.saturating_sub(1))
            / rows;
        let each_h = each_h.max(8).min(inner_h.max(1));

        for w in &mut self.windows {
            w.maximized = false;
        }
        for (i, id) in vis_ids.into_iter().enumerate() {
            if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
                let col = (i as u16) % cols;
                let row = (i as u16) / cols;
                let rx = desktop_area
                    .x
                    .saturating_add(pad_x)
                    .saturating_add(col.saturating_mul(each_w.saturating_add(gap)))
                    .min(desktop_area.x.saturating_add(desktop_area.width.saturating_sub(each_w)));
                let ry = desktop_area
                    .y
                    .saturating_add(pad_y)
                    .saturating_add(row.saturating_mul(each_h.saturating_add(1)))
                    .min(desktop_area.y.saturating_add(desktop_area.height.saturating_sub(each_h)));
                w.rect = Some(Rect::new(rx, ry, each_w, each_h));
            }
        }
    }
}

pub fn default_floating_rect(existing_count: usize, area: Rect) -> Rect {
    if area.width < 30 || area.height < 12 {
        return Rect::new(4, 2, 86, 24);
    }
    let max_w = area.width.saturating_sub(6).max(1);
    let max_h = area.height.saturating_sub(2).max(1);
    let w = ((area.width as u32 * 74 / 100) as u16).clamp(52.min(max_w), max_w);
    let h = ((area.height as u32 * 80 / 100) as u16).clamp(16.min(max_h), max_h);
    let base_x = area.x + (area.width.saturating_sub(w)) / 2;
    let base_y = area.y + (area.height.saturating_sub(h)) / 2;
    let cascade = (existing_count % 4) as u16;
    let x = (base_x + cascade * 4).min(area.x + area.width.saturating_sub(w + 1));
    let y = (base_y + cascade * 2).min(area.y + area.height.saturating_sub(h + 1));
    Rect::new(x, y, w, h)
}

#[derive(Debug, Default, Clone)]
pub struct WindowHit {
    pub id: Option<AppId>,
    pub rect: Rect,
    pub inner: Rect,
    pub titlebar_drag: Rect,
    pub min_btn: Rect,
    pub max_btn: Rect,
    pub close_btn: Rect,
    pub resize_handle: Rect,
}

#[derive(Debug, Default, Clone)]
pub struct HitRegions {
    pub ws_tabs: Vec<(Rect, usize)>,
    pub wallpaper_btn: Option<Rect>,
    pub dock_apps: Vec<(Rect, AppId)>,
    pub dock_launcher: Option<Rect>,
    pub launcher_modal: Option<Rect>,
    pub launcher_rows: Vec<(Rect, LauncherEntry)>,
    pub launcher_pin_btns: Vec<(Rect, LauncherEntry)>,
    pub monitor_rows: Vec<(Rect, usize)>,
    pub store_rows: Vec<(Rect, usize)>,
    pub store_action_btns: Vec<(Rect, usize)>,
    pub store_uninstall_btns: Vec<(Rect, usize)>,
    pub store_open_btns: Vec<(Rect, usize)>,
    pub store_category_tabs: Vec<(Rect, usize)>,
    pub store_search_box: Option<Rect>,
    pub store_console_close: Option<Rect>,
    pub store_console_area: Option<Rect>,
    pub git_tabs: Vec<(Rect, GitTab)>,
    pub git_action_btns: Vec<(Rect, &'static str)>,
    pub git_list_rows: Vec<(Rect, usize)>,
    pub git_stage_btns: Vec<(Rect, usize)>,
    pub git_commit_box: Option<Rect>,
    pub git_diff_area: Option<Rect>,
    pub monitor_tabs: Vec<(Rect, usize)>,
    pub monitor_kill_btns: Vec<(Rect, u32)>,
    pub notes_sidebar_area: Option<Rect>,
    pub notes_editor_area: Option<Rect>,
    pub notes_sidebar_rows: Vec<(Rect, usize)>,
    pub notes_checkboxes: Vec<(Rect, usize)>,
    pub notes_new_btn: Option<Rect>,
    pub settings_theme_btns: Vec<(Rect, ThemePreset)>,
    pub settings_wp_btns: Vec<(Rect, String)>,
    pub settings_fps_btns: Vec<(Rect, u8)>,
    pub settings_action_btns: Vec<(Rect, &'static str)>,
    pub settings_editor_btns: Vec<(Rect, &'static str)>,
    pub ai_install_btn: Option<Rect>,
    pub files_install_btn: Option<Rect>,
    pub messages_install_btn: Option<Rect>,
    pub code_picker_btns: Vec<(Rect, &'static str)>,
    pub code_switch_btn: Option<Rect>,
    pub term_tabs: Vec<(Rect, usize)>,
    pub term_close_btns: Vec<(Rect, usize)>,
    pub term_new_tab_btn: Option<Rect>,
    pub term_split_btn: Option<Rect>,
    pub term_primary_pane: Option<Rect>,
    pub term_split_pane: Option<Rect>,
    pub toasts: Vec<(Rect, u64)>,
    pub clipboard_modal: Option<Rect>,
    pub clipboard_rows: Vec<(Rect, usize)>,
    pub project_modal: Option<Rect>,
    pub project_rows: Vec<(Rect, usize)>,
    pub help_modal: Option<Rect>,
    pub add_app_modal: Option<Rect>,
    pub palette_modal: Option<Rect>,
    pub palette_rows: Vec<(Rect, usize)>,
    pub quick_tray_btn: Option<Rect>,
    pub quit_btn: Option<Rect>,
    pub quick_tray_modal: Option<Rect>,
    pub quick_tray_vol_btns: Vec<(Rect, i8)>,
    pub quick_tray_theme_btns: Vec<(Rect, ThemePreset)>,
    pub quick_tray_wp_btns: Vec<(Rect, &'static str)>,
    pub quick_tray_fps_btns: Vec<(Rect, u8)>,
    pub quick_tray_action_btns: Vec<(Rect, &'static str)>,
    pub windows: Vec<WindowHit>,
    pub desktop_area: Rect,
}

pub struct App {
    pub should_quit: bool,
    pub active_ws: usize,
    pub workspaces: [Workspace; WORKSPACE_COUNT],
    pub telemetry: SysTelemetry,
    pub wallpaper: WallpaperKind,
    pub custom_wallpapers: Vec<PathBuf>,
    pub tick_count: u64,
    pub config: TermosConfig,
    pub config_save_protected: bool,

    pub launcher_open: bool,
    pub launcher_query: String,
    pub launcher_selected: usize,
    pub launcher_cols: usize,

    pub clipboard_open: bool,
    pub clipboard_history: Vec<String>,
    pub clipboard_selected: usize,

    pub toasts: Vec<Toast>,

    pub shell_path: String,
    pub custom_apps: Vec<CustomAppConfig>,
    pub hx_config_path: PathBuf,
    pub yazi_config_dir: PathBuf,
    pub open_req_path: PathBuf,
    pub notes_path: PathBuf,
    pub notes_saved_flash: u8,

    pub ptys: HashMap<AppId, PtyTerminal>,
    pub pty_spawn_failed: std::collections::HashSet<AppId>,
    pub proc_selected: usize,
    pub port_selected: usize,
    pub monitor_tab: usize,
    pub monitor_query: String,
    pub monitor_search_active: bool,
    pub notes_files: Vec<NoteFile>,
    pub active_note: usize,
    pub notes_scroll: Option<usize>,
    pub notes_dirty: bool,
    pub notes_save_protected: Option<String>,
    pub next_term_tab_id: usize,
    pub term_tabs: Vec<TerminalTab>,
    pub active_term_tab: usize,
    pub term_spawn_failed: bool,
    pub term_body_width: u16,
    pub term_search_open: bool,
    pub term_search_query: String,
    pub term_search_matches: Vec<usize>,
    pub term_search_idx: usize,
    pub term_selection: Option<((u16, u16), (u16, u16))>,
    pub term_selecting: bool,
    pub store_selected: usize,
    pub store_category: usize,
    pub pkg_manager: PkgManager,
    pub git: GitState,
    pub store_query: String,
    pub store_search_active: bool,
    pub store_console_pty: Option<PtyTerminal>,
    pub store_console_title: String,
    pub store_console_focused: bool,
    pub store_installing: Option<(usize, bool)>,
    pub store_install_failed: std::collections::HashSet<usize>,
    pub pending_store_install: Option<(usize, std::time::Instant)>,
    pub pending_store_uninstall: Option<(usize, std::time::Instant)>,
    pub pending_kill_pid: Option<(u32, u64, std::time::Instant)>,
    pub code_is_hx: bool,
    pub code_picker_open: bool,
    pub help_open: bool,
    pub project_open: bool,
    pub project_query: String,
    pub project_selected: usize,
    pub project_candidates: Vec<PathBuf>,
    pub add_app_open: bool,
    pub add_app_name: String,
    pub add_app_cmd: String,
    pub add_app_field: usize,
    pub low_battery_warned: bool,
    pub palette_open: bool,
    pub palette_query: String,
    pub palette_selected: usize,
    pub quick_tray_open: bool,
    pub is_ssh: bool,
    pub audio_volume: Option<(u8, bool)>,
    pub notes_lines: Vec<String>,
    pub drag: Option<DragMode>,
    pub hits: HitRegions,
}

impl App {
    pub fn new(config: &TermosConfig, initial_workspace: Option<usize>, fresh: bool) -> Result<Self> {
        let custom_wallpapers = discover_custom_wallpapers();
        let wallpaper = WallpaperKind::from_spec(&config.general.wallpaper, &custom_wallpapers);
        let hx_config_path = ensure_helix_config();
        let open_req_path = data_dir().join(format!("open_file.{}.req", std::process::id()));
        remove_private_regular_file(&open_req_path);
        let yazi_config_dir = ensure_yazi_bridge(&open_req_path);
        theme::set_preset(ThemePreset::from_slug(&config.theme.name));
        let notes_files = discover_notes_files();
        let notes_path = notes_files
            .first()
            .map(|n| n.path.clone())
            .unwrap_or_else(|| data_dir().join("notes.md"));
        let (notes_lines, notes_save_protected) = match load_notes(&notes_path) {
            NoteLoadResult::Loaded(lines) => (lines, None),
            NoteLoadResult::Protected { lines, reason } => (lines, Some(reason)),
        };

        let mut app = Self {
            should_quit: false,
            active_ws: initial_workspace
                .unwrap_or(config.general.default_workspace)
                .saturating_sub(1)
                .min(WORKSPACE_COUNT - 1),
            workspaces: [
                Workspace::default(),
                Workspace::default(),
                Workspace::default(),
                Workspace::default(),
            ],
            telemetry: SysTelemetry::new(),
            wallpaper,
            custom_wallpapers,
            tick_count: 0,
            config: config.clone(),
            config_save_protected: false,
            launcher_open: false,
            launcher_query: String::new(),
            launcher_selected: 0,
            launcher_cols: 3,
            clipboard_open: false,
            clipboard_history: vec![
                "cargo test && cargo clippy -- -D warnings".to_string(),
                "termos notify \"Build\" \"All tests passed\"".to_string(),
            ],
            clipboard_selected: 0,
            toasts: Vec::new(),
            shell_path: resolve_shell_path(&config.general.shell),
            custom_apps: config.apps.clone(),
            hx_config_path,
            yazi_config_dir,
            open_req_path,
            notes_path,
            notes_saved_flash: 0,
            ptys: HashMap::new(),
            pty_spawn_failed: std::collections::HashSet::new(),
            proc_selected: 0,
            port_selected: 0,
            monitor_tab: 0,
            monitor_query: String::new(),
            monitor_search_active: false,
            notes_files,
            active_note: 0,
            notes_scroll: None,
            notes_dirty: false,
            notes_save_protected,
            next_term_tab_id: 1,
            term_tabs: Vec::new(),
            active_term_tab: 0,
            term_spawn_failed: false,
            term_body_width: 90,
            term_search_open: false,
            term_search_query: String::new(),
            term_search_matches: Vec::new(),
            term_search_idx: 0,
            term_selection: None,
            term_selecting: false,
            store_selected: 0,
            store_category: 0,
            pkg_manager: PkgManager::detect(),
            git: GitState::new(&env::current_dir().unwrap_or_else(|_| PathBuf::from("."))),
            store_query: String::new(),
            store_search_active: false,
            store_console_pty: None,
            store_console_title: String::new(),
            store_console_focused: false,
            store_installing: None,
            store_install_failed: std::collections::HashSet::new(),
            pending_store_install: None,
            pending_store_uninstall: None,
            pending_kill_pid: None,
            code_is_hx: false,
            code_picker_open: false,
            help_open: false,
            project_open: false,
            project_query: String::new(),
            project_selected: 0,
            project_candidates: Vec::new(),
            add_app_open: false,
            add_app_name: String::new(),
            add_app_cmd: String::new(),
            add_app_field: 0,
            low_battery_warned: false,
            palette_open: false,
            palette_query: String::new(),
            palette_selected: 0,
            quick_tray_open: false,
            is_ssh: env::var_os("SSH_CONNECTION").is_some_and(|v| !v.is_empty())
                || env::var_os("SSH_TTY").is_some_and(|v| !v.is_empty()),
            audio_volume: None,
            notes_lines,
            drag: None,
            hits: HitRegions::default(),
        };

        if !fresh {
            if let Ok(cwd) = env::current_dir() {
                if let Some(recipe) = load_project_recipe(&cwd) {
                    app.apply_project_recipe(recipe);
                } else if let Some(saved) = load_session() {
                    restore_into_app(&mut app, saved);
                    let has_any = app.workspaces.iter().any(|w| !w.windows.is_empty());
                    if has_any {
                        app.push_toast(
                            "Session Restored",
                            "Previous SSH/desktop layout restored",
                            None,
                            None,
                        );
                    }
                }
            }
        }

        if let Some(ws) = initial_workspace {
            app.active_ws = ws.saturating_sub(1).min(WORKSPACE_COUNT - 1);
        }
        if !fresh {
            crate::notifications::spawn_update_check();
        }

        Ok(app)
    }

    fn apply_project_recipe(&mut self, recipe: crate::project::ProjectRecipe) {
        if let Some(wp) = &recipe.wallpaper {
            if let Some(resolved) = WallpaperKind::try_from_spec(wp, &self.custom_wallpapers) {
                self.wallpaper = resolved;
            }
        }
        let default_desk = if self.hits.desktop_area.width >= 30 && self.hits.desktop_area.height >= 10 {
            self.hits.desktop_area
        } else {
            Rect::new(0, 1, 140, 33)
        };
        let mut any_explicit_rect = false;
        for spec in &recipe.windows {
            let ws_idx = spec.workspace.saturating_sub(1).min(WORKSPACE_COUNT - 1);
            if let Some(id) = resolve_app_by_name(self, &spec.app) {
                if !matches!(id, AppId::Custom(_)) {
                    self.workspaces[ws_idx].open_or_focus(id, default_desk);
                    if let Some(win) = self.workspaces[ws_idx].windows.iter_mut().find(|w| w.id == id) {
                        if let (Some(x), Some(y), Some(w), Some(h)) = (spec.x, spec.y, spec.w, spec.h) {
                            win.rect = Some(Rect::new(
                                x.min(1000),
                                y.min(300),
                                w.clamp(24, 1000),
                                h.clamp(8, 300),
                            ));
                            any_explicit_rect = true;
                        }
                        win.minimized = spec.minimized;
                        win.maximized = spec.maximized && !spec.minimized;
                    }
                }
            }
        }
        if let Some(active_ws) = recipe.active_ws {
            self.active_ws = active_ws.saturating_sub(1).min(WORKSPACE_COUNT - 1);
        }
        if recipe.tile && !any_explicit_rect {
            for ws in &mut self.workspaces {
                ws.auto_tile(default_desk);
            }
        }
        self.push_toast(
            format!("Project: {}", recipe.name),
            "Loaded workspace recipe from .termos.toml",
            Some(self.active_ws),
            None,
        );
    }

    pub fn save_current_project_layout(&mut self) {
        let Ok(cwd) = env::current_dir() else {
            return;
        };
        let name = cwd
            .file_name()
            .map(|s| {
                crate::notifications::sanitize_ipc_text(&s.to_string_lossy())
                    .chars()
                    .take(64)
                    .collect::<String>()
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "project".to_string());
        let mut windows = Vec::new();
        for (ws_idx, ws) in self.workspaces.iter().enumerate() {
            for win in &ws.windows {
                let (x, y, w, h) = match win.rect {
                    Some(r) => (Some(r.x), Some(r.y), Some(r.width), Some(r.height)),
                    None => (None, None, None, None),
                };
                windows.push(crate::project::ProjectWindowSpec {
                    workspace: ws_idx + 1,
                    app: self.app_title(win.id),
                    x,
                    y,
                    w,
                    h,
                    minimized: win.minimized,
                    maximized: win.maximized,
                });
            }
        }
        let recipe = crate::project::ProjectRecipe {
            name,
            wallpaper: Some(self.wallpaper.id_string()),
            active_ws: Some(self.active_ws + 1),
            tile: false,
            windows,
        };
        match crate::project::save_project_recipe(&cwd, &recipe) {
            Ok(_) => self.push_toast(
                "Project Layout Saved",
                "Saved current windows & geometry to .termos.toml",
                Some(self.active_ws),
                None,
            ),
            Err(e) => self.push_toast(
                "Save Layout Failed",
                crate::notifications::sanitize_ipc_text(&e.to_string()),
                Some(self.active_ws),
                None,
            ),
        }
    }

    pub fn push_toast(
        &mut self,
        title: impl Into<String>,
        body: impl Into<String>,
        target_ws: Option<usize>,
        target_app: Option<AppId>,
    ) {
        self.toasts.insert(0, Toast::new(title, body, target_ws, target_app));
        self.toasts.truncate(4);
    }

    pub fn app_title(&self, id: AppId) -> String {
        match id {
            AppId::BuiltIn(BuiltInApp::Files) => "Files".to_string(),
            AppId::BuiltIn(BuiltInApp::Terminal) => "Terminal".to_string(),
            AppId::BuiltIn(BuiltInApp::Code) => "Code".to_string(),
            AppId::BuiltIn(BuiltInApp::Git) => "Git".to_string(),
            AppId::BuiltIn(BuiltInApp::Monitor) => "Monitor".to_string(),
            AppId::BuiltIn(BuiltInApp::Notes) => "Notes".to_string(),
            AppId::BuiltIn(BuiltInApp::Messages) => "Messages".to_string(),
            AppId::BuiltIn(BuiltInApp::Ai) => "AI".to_string(),
            AppId::BuiltIn(BuiltInApp::Store) => "Store".to_string(),
            AppId::BuiltIn(BuiltInApp::Settings) => "Settings".to_string(),
            AppId::Custom(i) => self
                .custom_apps
                .get(i)
                .map(|c| c.name.clone())
                .unwrap_or_else(|| "App".to_string()),
        }
    }

    pub fn app_window_title(&self, id: AppId) -> String {
        match id {
            AppId::BuiltIn(BuiltInApp::Files) => "Files — yazi".to_string(),
            AppId::BuiltIn(BuiltInApp::Terminal) => "Terminal — bash".to_string(),
            AppId::BuiltIn(BuiltInApp::Code) => match self.config.general.code_editor.as_deref() {
                Some("hx") => "Code — Helix (hx)".to_string(),
                Some("nvim") => "Code — Neovim (nvim)".to_string(),
                Some("micro") => "Code — Micro (micro)".to_string(),
                _ => "Code — Choose Editor".to_string(),
            },
            AppId::BuiltIn(BuiltInApp::Git) => format!("Git — {} ({})", self.git.repo_name, self.git.branch),
            AppId::BuiltIn(BuiltInApp::Monitor) => "System Monitor".to_string(),
            AppId::BuiltIn(BuiltInApp::Messages) => "Messages — TuiMessenger".to_string(),
            AppId::BuiltIn(BuiltInApp::Ai) => "AI Workspace — Herdr".to_string(),
            AppId::BuiltIn(BuiltInApp::Store) => "App Store — TUI Packages".to_string(),
            AppId::BuiltIn(BuiltInApp::Settings) => "Settings — Theme & Desktop".to_string(),
            AppId::BuiltIn(BuiltInApp::Notes) => {
                let name = self
                    .notes_files
                    .get(self.active_note)
                    .map(|n| n.name.as_str())
                    .unwrap_or("notes.md");
                if self.notes_save_protected.is_some() {
                    format!("Notes — {name} (read-only)")
                } else if self.notes_saved_flash > 0 {
                    format!("Notes — {name} (saved)")
                } else {
                    format!("Notes — {name}")
                }
            }
            AppId::Custom(i) => self
                .custom_apps
                .get(i)
                .map(|c| format!("{} — {}", c.name, c.command))
                .unwrap_or_else(|| "Custom App".to_string()),
        }
    }

    pub fn app_description(&self, id: AppId) -> String {
        match id {
            AppId::BuiltIn(BuiltInApp::Files) => "yazi file explorer (opens files in Code)".to_string(),
            AppId::BuiltIn(BuiltInApp::Terminal) => "Interactive bash shell (PTY)".to_string(),
            AppId::BuiltIn(BuiltInApp::Code) => "Code editor (Helix / Neovim / Micro — Alt+Shift+C to switch)".to_string(),
            AppId::BuiltIn(BuiltInApp::Git) => "Native visual Git workbench (graph, diffs, staging, branches)".to_string(),
            AppId::BuiltIn(BuiltInApp::Monitor) => "Live CPU, memory, and processes".to_string(),
            AppId::BuiltIn(BuiltInApp::Notes) => "Persistent markdown scratchpad".to_string(),
            AppId::BuiltIn(BuiltInApp::Messages) => "WhatsApp, Telegram, Slack, Signal & IG".to_string(),
            AppId::BuiltIn(BuiltInApp::Ai) => "Multi-agent AI workspace powered by Herdr".to_string(),
            AppId::BuiltIn(BuiltInApp::Store) => "Browse, install, and pin TUI apps".to_string(),
            AppId::BuiltIn(BuiltInApp::Settings) => "Themes, wallpapers & workspace preferences".to_string(),
            AppId::Custom(i) => self
                .custom_apps
                .get(i)
                .map(|c| {
                    if c.description.is_empty() {
                        format!("Custom app ({})", c.command)
                    } else {
                        c.description.clone()
                    }
                })
                .unwrap_or_default(),
        }
    }

    pub fn app_shortcut(&self, id: AppId) -> &'static str {
        match id {
            AppId::BuiltIn(BuiltInApp::Files) => "Alt+F",
            AppId::BuiltIn(BuiltInApp::Terminal) => "Alt+T",
            AppId::BuiltIn(BuiltInApp::Code) => "Alt+C",
            AppId::BuiltIn(BuiltInApp::Git) => "Alt+I",
            AppId::BuiltIn(BuiltInApp::Monitor) => "Alt+M",
            AppId::BuiltIn(BuiltInApp::Notes) => "Alt+N",
            AppId::BuiltIn(BuiltInApp::Messages) => "Alt+D",
            AppId::BuiltIn(BuiltInApp::Ai) => "Alt+A",
            AppId::BuiltIn(BuiltInApp::Store) => "Alt+S",
            AppId::BuiltIn(BuiltInApp::Settings) => "Alt+,",
            AppId::Custom(_) => "Custom",
        }
    }

    pub fn is_builtin_pinned(&self, b: BuiltInApp) -> bool {
        match &self.config.general.pinned_builtins {
            Some(list) => list.iter().any(|s| s.eq_ignore_ascii_case(b.slug())),
            None => BuiltInApp::DEFAULT_DOCK.contains(&b.slug()),
        }
    }

    pub fn dock_apps(&self) -> Vec<AppId> {
        let mut out: Vec<AppId> = Vec::new();
        for b in BuiltInApp::ALL {
            let id = AppId::BuiltIn(b);
            let is_open = self.current_ws().windows.iter().any(|w| w.id == id);
            if self.is_builtin_pinned(b) || is_open {
                out.push(id);
            }
        }
        for (idx, cfg) in self.custom_apps.iter().enumerate() {
            let id = AppId::Custom(idx);
            let is_open = self.current_ws().windows.iter().any(|w| w.id == id);
            if cfg.pinned || is_open {
                out.push(id);
            }
        }
        out
    }

    pub fn all_apps(&self) -> Vec<AppId> {
        let mut out: Vec<AppId> = BuiltInApp::ALL.into_iter().map(AppId::BuiltIn).collect();
        for idx in 0..self.custom_apps.len() {
            out.push(AppId::Custom(idx));
        }
        out
    }

    pub fn filtered_launcher_entries(&self) -> Vec<LauncherEntry> {
        let q = self.launcher_query.trim().to_lowercase();
        let mut out: Vec<LauncherEntry> = Vec::new();
        for id in self.all_apps() {
            if q.is_empty()
                || self.app_title(id).to_lowercase().contains(&q)
                || self.app_description(id).to_lowercase().contains(&q)
            {
                out.push(LauncherEntry::App(id));
            }
        }
        // Also surface every installed Store TUI app not already represented as a built-in or custom app
        for (idx, entry) in STORE_CATALOG.iter().enumerate() {
            if entry.kind != EntryKind::TuiApp || !entry.is_installed() {
                continue;
            }
            if matches!(entry.binary, "yazi" | "hx" | "nvim" | "micro" | "herdr" | "tuimessenger") {
                continue;
            }
            if self.custom_apps.iter().any(|c| c.command == entry.binary) {
                continue;
            }
            if q.is_empty()
                || entry.name.to_lowercase().contains(&q)
                || entry.binary.to_lowercase().contains(&q)
                || entry.description.to_lowercase().contains(&q)
            {
                out.push(LauncherEntry::StoreInstalled(idx));
            }
        }
        out
    }

    pub fn is_launcher_entry_pinned(&self, entry: LauncherEntry) -> bool {
        match entry {
            LauncherEntry::App(AppId::BuiltIn(b)) => self.is_builtin_pinned(b),
            LauncherEntry::App(AppId::Custom(i)) => self.custom_apps.get(i).is_some_and(|c| c.pinned),
            LauncherEntry::StoreInstalled(_) => false,
        }
    }

    pub fn is_launcher_entry_ready(&self, entry: LauncherEntry) -> bool {
        match entry {
            LauncherEntry::App(AppId::BuiltIn(BuiltInApp::Files)) => is_installed("yazi"),
            LauncherEntry::App(AppId::BuiltIn(BuiltInApp::Code)) => {
                is_installed("hx") || is_installed("nvim") || is_installed("micro")
            }
            LauncherEntry::App(AppId::BuiltIn(BuiltInApp::Messages)) => is_installed("tuimessenger"),
            LauncherEntry::App(AppId::BuiltIn(BuiltInApp::Ai)) => is_installed("herdr"),
            LauncherEntry::App(AppId::BuiltIn(_)) => true,
            LauncherEntry::App(AppId::Custom(i)) => {
                self.custom_apps.get(i).is_some_and(|c| is_installed(&c.command))
            }
            LauncherEntry::StoreInstalled(_) => true,
        }
    }

    pub fn launcher_entry_meta(&self, entry: LauncherEntry) -> (&'static str, String, String, &'static str) {
        match entry {
            LauncherEntry::App(AppId::BuiltIn(b)) => {
                let icon = match b {
                    BuiltInApp::Files => "▤",
                    BuiltInApp::Terminal => "▸",
                    BuiltInApp::Code => "⌘",
                    BuiltInApp::Git => "⌥",
                    BuiltInApp::Messages => "✉",
                    BuiltInApp::Ai => "◈",
                    BuiltInApp::Monitor => "∿",
                    BuiltInApp::Notes => "✎",
                    BuiltInApp::Store => "⊞",
                    BuiltInApp::Settings => "⚙",
                };
                let id = AppId::BuiltIn(b);
                (icon, self.app_title(id), self.app_description(id), self.app_shortcut(id))
            }
            LauncherEntry::App(AppId::Custom(i)) => {
                let id = AppId::Custom(i);
                ("◎", self.app_title(id), self.app_description(id), "")
            }
            LauncherEntry::StoreInstalled(cat_idx) => {
                let e = &STORE_CATALOG[cat_idx];
                ("◎", e.name.to_string(), e.description.to_string(), "Store")
            }
        }
    }

    pub fn toggle_launcher_entry_pin(&mut self, entry: LauncherEntry) {
        match entry {
            LauncherEntry::App(AppId::BuiltIn(b)) => {
                let mut list = self.config.general.pinned_builtins.clone().unwrap_or_else(|| {
                    BuiltInApp::DEFAULT_DOCK.iter().map(|s| s.to_string()).collect()
                });
                let slug = b.slug();
                if let Some(pos) = list.iter().position(|s| s.eq_ignore_ascii_case(slug)) {
                    list.remove(pos);
                    self.push_toast(self.app_title(AppId::BuiltIn(b)), "Removed from dock", None, None);
                } else {
                    list.push(slug.to_string());
                    self.push_toast(self.app_title(AppId::BuiltIn(b)), "Pinned to dock", None, None);
                }
                self.config.general.pinned_builtins = Some(list);
                if !self.config_save_protected {
                    if let Ok(p) = config_path() {
                        let _ = save_config(&p, &self.config);
                    }
                }
            }
            LauncherEntry::App(AppId::Custom(i)) => {
                if let Some(cfg) = self.custom_apps.get_mut(i) {
                    cfg.pinned = !cfg.pinned;
                    let state = if cfg.pinned { "Pinned to dock" } else { "Removed from dock" };
                    let name = cfg.name.clone();
                    self.config.apps = self.custom_apps.clone();
                    self.config.sanitize();
                    self.custom_apps = self.config.apps.clone();
                    if !self.config_save_protected {
                        if let Ok(p) = config_path() {
                            let _ = save_config(&p, &self.config);
                        }
                    }
                    self.push_toast(name, state, None, None);
                }
            }
            LauncherEntry::StoreInstalled(cat_idx) => {
                self.trigger_store_action(cat_idx);
            }
        }
    }

    pub fn launch_launcher_entry(&mut self, entry: LauncherEntry) {
        self.launcher_open = false;
        self.launcher_query.clear();
        match entry {
            LauncherEntry::App(id) => self.open_app(id),
            LauncherEntry::StoreInstalled(cat_idx) => self.open_store_app(cat_idx),
        }
    }

    pub fn current_ws(&self) -> &Workspace {
        &self.workspaces[self.active_ws]
    }

    pub fn current_ws_mut(&mut self) -> &mut Workspace {
        &mut self.workspaces[self.active_ws]
    }

    pub fn ensure_pty(&mut self, id: AppId) {
        if self.ptys.contains_key(&id) || self.pty_spawn_failed.contains(&id) {
            return;
        }
        match id {
            AppId::BuiltIn(BuiltInApp::Files) => {
                if let Some(bin) = find_bin(&["yazi"]) {
                    let yazi_cfg = self.yazi_config_dir.to_string_lossy().to_string();
                    let open_req = self.open_req_path.to_string_lossy().to_string();
                    match PtyTerminal::spawn(
                        &bin,
                        &[],
                        &[
                            ("YAZI_CONFIG_HOME", &yazi_cfg),
                            ("TERMOS_OPEN_REQ", &open_req),
                        ],
                        90,
                        26,
                        None,
                    ) {
                        Ok(pty) => {
                            self.ptys.insert(id, pty);
                        }
                        Err(e) => {
                            self.pty_spawn_failed.insert(id);
                            self.push_toast("Files (Yazi)", format!("Failed to launch: {e}"), None, None);
                        }
                    }
                } else {
                    self.pty_spawn_failed.insert(id);
                }
            }
            AppId::BuiltIn(BuiltInApp::Terminal) => {
                self.ensure_term_tab();
            }
            AppId::BuiltIn(BuiltInApp::Code) => {
                if let Some(ed) = self.config.general.code_editor.clone() {
                    if find_bin(&[&ed]).is_some() {
                        let target = if PathBuf::from("src/main.rs").exists() {
                            "src/main.rs"
                        } else {
                            "."
                        };
                        if !self.spawn_code_with_file(target) {
                            self.pty_spawn_failed.insert(id);
                        }
                    } else {
                        self.pty_spawn_failed.insert(id);
                    }
                } else {
                    self.pty_spawn_failed.insert(id);
                }
            }
            AppId::Custom(idx) => {
                if let Some(cfg) = self.custom_apps.get(idx).cloned() {
                    if let Some(bin) = find_bin(&[&cfg.command]) {
                        let arg_refs: Vec<&str> = cfg.args.iter().map(String::as_str).collect();
                        match PtyTerminal::spawn(&bin, &arg_refs, &[], 90, 26, None) {
                            Ok(pty) => {
                                self.ptys.insert(id, pty);
                            }
                            Err(e) => {
                                self.pty_spawn_failed.insert(id);
                                self.push_toast(cfg.name, format!("Failed to launch: {e}"), None, None);
                            }
                        }
                    } else {
                        self.pty_spawn_failed.insert(id);
                        self.push_toast(cfg.name, format!("Command not found: {}", cfg.command), None, None);
                    }
                }
            }
            AppId::BuiltIn(BuiltInApp::Git) => {
                let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                self.git.refresh(&cwd);
            }
            AppId::BuiltIn(BuiltInApp::Messages) => {
                if let Some(bin) = find_bin(&["tuimessenger"]) {
                    if let Ok(pty) = PtyTerminal::spawn(&bin, &["tui"], &[], 110, 30, None) {
                        self.ptys.insert(id, pty);
                    } else {
                        self.pty_spawn_failed.insert(id);
                    }
                } else {
                    self.pty_spawn_failed.insert(id);
                }
            }
            AppId::BuiltIn(BuiltInApp::Ai) => {
                if let Some(herdr) = find_bin(&["herdr"]) {
                    if let Ok(pty) = PtyTerminal::spawn(&herdr, &[], &[], 110, 30, None) {
                        self.ptys.insert(id, pty);
                    } else {
                        self.pty_spawn_failed.insert(id);
                    }
                } else {
                    self.pty_spawn_failed.insert(id);
                }
            }
            AppId::BuiltIn(BuiltInApp::Monitor | BuiltInApp::Notes | BuiltInApp::Store | BuiltInApp::Settings) => {}
        }
    }

    fn spawn_code_with_file(&mut self, file_path: &str) -> bool {
        let id = AppId::BuiltIn(BuiltInApp::Code);
        let preferred = self.config.general.code_editor.as_deref();
        let order: [&str; 3] = match preferred {
            Some("nvim") => ["nvim", "hx", "micro"],
            Some("micro") => ["micro", "hx", "nvim"],
            _ => ["hx", "nvim", "micro"],
        };
        let safe_path = if file_path.starts_with('-') || file_path.starts_with('+') {
            format!("./{file_path}")
        } else {
            file_path.to_string()
        };
        for ed in order {
            let Some(bin) = find_bin(&[ed]) else { continue };
            let spawned = match ed {
                "hx" => {
                    let cfg = self.hx_config_path.to_string_lossy().to_string();
                    PtyTerminal::spawn(&bin, &["-c", &cfg, "--", file_path], &[], 100, 26, None)
                }
                "nvim" => PtyTerminal::spawn(&bin, &["--", file_path], &[], 100, 26, None),
                _ => PtyTerminal::spawn(&bin, &[&safe_path], &[], 100, 26, None),
            };
            if let Ok(pty) = spawned {
                self.ptys.insert(id, pty);
                self.code_is_hx = ed == "hx";
                self.pty_spawn_failed.remove(&id);
                return true;
            }
        }
        false
    }

    pub fn focus_store_item_and_trigger(&mut self, idx: usize) {
        self.store_category = 0;
        self.store_query.clear();
        self.store_search_active = false;
        self.store_selected = idx;
        self.open_app(AppId::BuiltIn(BuiltInApp::Store));
        self.trigger_store_action(idx);
    }

    pub fn select_code_editor(&mut self, bin: &str) {
        if is_installed(bin) {
            let changed = self.config.general.code_editor.as_deref() != Some(bin);
            self.config.general.code_editor = Some(bin.to_string());
            self.config.sanitize();
            if !self.config_save_protected {
                if let Ok(p) = config_path() {
                    let _ = save_config(&p, &self.config);
                }
            }
            self.code_picker_open = false;
            let code_id = AppId::BuiltIn(BuiltInApp::Code);
            if changed || !self.ptys.contains_key(&code_id) {
                self.ptys.remove(&code_id);
                self.pty_spawn_failed.remove(&code_id);
                self.ensure_pty(code_id);
            }
            let desk = self.hits.desktop_area;
            self.workspaces[self.active_ws].open_or_focus(code_id, desk);
        } else if let Some(idx) = STORE_CATALOG.iter().position(|e| e.binary == bin) {
            self.focus_store_item_and_trigger(idx);
        }
    }

    pub fn close_window(&mut self, id: AppId) {
        self.drag = None;
        self.current_ws_mut().close(id);
        let still_open = self
            .workspaces
            .iter()
            .any(|ws| ws.windows.iter().any(|w| w.id == id));
        if !still_open {
            match id {
                AppId::BuiltIn(BuiltInApp::Terminal) => {
                    self.term_tabs.clear();
                    self.active_term_tab = 0;
                    self.term_spawn_failed = false;
                }
                AppId::BuiltIn(BuiltInApp::Store) => {
                    self.store_console_pty = None;
                    self.store_console_focused = false;
                    self.store_installing = None;
                    self.pending_store_install = None;
                    self.pending_store_uninstall = None;
                }
                AppId::BuiltIn(BuiltInApp::Monitor) => {
                self.telemetry.refresh(true);
                    self.pending_kill_pid = None;
                }
                other => {
                    self.ptys.remove(&other);
                    self.pty_spawn_failed.remove(&other);
                }
            }
        }
    }

    pub fn open_app(&mut self, id: AppId) {
        self.pty_spawn_failed.remove(&id);
        if id == AppId::BuiltIn(BuiltInApp::Terminal) {
            self.term_spawn_failed = false;
        }
        self.ensure_pty(id);
        let desk = self.hits.desktop_area;
        self.workspaces[self.active_ws].open_or_focus(id, desk);
    }

    fn reap_exited_ptys(&mut self) {
        // Reap exited split panes & terminal tabs
        let mut exited_tabs = Vec::new();
        for (idx, tab) in self.term_tabs.iter_mut().enumerate() {
            if let Some(ref mut sp) = tab.split {
                if sp.has_exited() {
                    tab.split = None;
                    tab.focus_split = false;
                }
            }
            if tab.primary.has_exited() {
                if let Some(sp) = tab.split.take() {
                    tab.primary = sp;
                    tab.focus_split = false;
                } else {
                    exited_tabs.push(idx);
                }
            }
        }
        for idx in exited_tabs.into_iter().rev() {
            if self.term_tabs.len() > 1 {
                self.close_terminal_tab(idx);
            } else {
                self.term_tabs.clear();
                self.active_term_tab = 0;
                self.term_spawn_failed = false;
                for ws in &mut self.workspaces {
                    ws.close(AppId::BuiltIn(BuiltInApp::Terminal));
                }
            }
        }
        // Reap exited standalone PTYs
        let exited_ptys: Vec<AppId> = self
            .ptys
            .iter_mut()
            .filter_map(|(&id, pty)| if pty.has_exited() { Some(id) } else { None })
            .collect();
        for id in exited_ptys {
            self.ptys.remove(&id);
            if id == AppId::BuiltIn(BuiltInApp::Code) {
                self.code_is_hx = false;
            }
            for ws in &mut self.workspaces {
                ws.close(id);
            }
        }
        if let Some(ref mut cpty) = self.store_console_pty {
            if cpty.has_exited() {
                self.store_console_focused = false;
                if let Some((cat_idx, is_uninstall)) = self.store_installing.take() {
                    let ok = cpty.exit_success().unwrap_or(false);
                    if let Some(entry) = STORE_CATALOG.get(cat_idx) {
                        if is_uninstall {
                            self.store_install_failed.remove(&cat_idx);
                            self.custom_apps
                                .retain(|c| !(c.command == entry.binary && c.args.is_empty()));
                            if self.config.general.code_editor.as_deref() == Some(entry.binary) {
                                self.config.general.code_editor = None;
                            }
                            self.config.apps = self.custom_apps.clone();
                            self.config.sanitize();
                            self.custom_apps = self.config.apps.clone();
                            if !self.config_save_protected {
                                if let Ok(p) = config_path() {
                                    let _ = save_config(&p, &self.config);
                                }
                            }
                            self.push_toast(
                                format!("Uninstalled {}", entry.name),
                                if ok { "Removed cleanly" } else { "Cleanup completed" },
                                Some(self.active_ws),
                                Some(AppId::BuiltIn(BuiltInApp::Store)),
                            );
                        } else {
                            let now_installed = entry.is_installed();
                            if ok && now_installed {
                                self.store_install_failed.remove(&cat_idx);
                                if entry.binary == "yazi" {
                                    self.pty_spawn_failed.remove(&AppId::BuiltIn(BuiltInApp::Files));
                                } else if matches!(entry.binary, "hx" | "nvim" | "micro") {
                                    self.pty_spawn_failed.remove(&AppId::BuiltIn(BuiltInApp::Code));
                                } else if entry.binary == "herdr" {
                                    self.pty_spawn_failed.remove(&AppId::BuiltIn(BuiltInApp::Ai));
                                } else if entry.binary == "tuimessenger" {
                                    self.pty_spawn_failed.remove(&AppId::BuiltIn(BuiltInApp::Messages));
                                }
                                self.push_toast(
                                    format!("Installed {}", entry.name),
                                    "Ready to launch",
                                    Some(self.active_ws),
                                    Some(AppId::BuiltIn(BuiltInApp::Store)),
                                );
                            } else {
                                self.store_install_failed.insert(cat_idx);
                                self.push_toast(
                                    format!("Install Failed: {}", entry.name),
                                    "Click Uninstall to clean up or Retry",
                                    Some(self.active_ws),
                                    Some(AppId::BuiltIn(BuiltInApp::Store)),
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    pub(crate) fn active_modal(&self) -> Option<InputModal> {
        // Reverse of the overlay drawing order in ui::draw: only the topmost
        // visible modal owns input, even when shortcuts leave multiple open.
        [
            (self.quick_tray_open, InputModal::QuickTray),
            (self.palette_open, InputModal::Palette),
            (self.add_app_open, InputModal::AddApp),
            (self.project_open, InputModal::Project),
            (self.help_open, InputModal::Help),
            (self.clipboard_open, InputModal::Clipboard),
            (self.launcher_open, InputModal::Launcher),
        ]
        .into_iter()
        .find_map(|(open, modal)| open.then_some(modal))
    }

    pub fn handle_paste(&mut self, text: String) {
        if let Some(modal) = self.active_modal() {
            match modal {
                InputModal::Palette => {
                    append_paste_to_field(&mut self.palette_query, &text, 96);
                    self.palette_selected = 0;
                }
                InputModal::AddApp => {
                    if self.add_app_field == 0 {
                        append_paste_to_field(&mut self.add_app_name, &text, 32);
                    } else if self.add_app_field == 1 {
                        append_paste_to_field(&mut self.add_app_cmd, &text, 96);
                    }
                }
                InputModal::Project => {
                    append_paste_to_field(&mut self.project_query, &text, 128);
                    self.project_selected = 0;
                }
                InputModal::Launcher => {
                    append_paste_to_field(&mut self.launcher_query, &text, 128);
                    self.launcher_selected = 0;
                }
                InputModal::QuickTray | InputModal::Help | InputModal::Clipboard => {}
            }
            // A modal without a text field still consumes paste. Never fall
            // through to the focused app behind it.
            return;
        }
        let Some(focused) = self.current_ws().focused else {
            return;
        };
        match focused {
            AppId::BuiltIn(BuiltInApp::Notes) => {
                self.append_notes_text(&text);
            }
            AppId::BuiltIn(BuiltInApp::Terminal) if self.term_search_open => {
                append_paste_to_field(&mut self.term_search_query, &text, 128);
                self.update_terminal_search_matches();
            }
            AppId::BuiltIn(BuiltInApp::Terminal) => {
                if let Some(pty) = self.active_term_pty_mut() {
                    pty.paste_text(&text);
                }
            }
            AppId::BuiltIn(BuiltInApp::Code) if self.code_picker_open => {}
            AppId::BuiltIn(BuiltInApp::Store) if self.store_console_focused => {
                if let Some(ref mut pty) = self.store_console_pty {
                    pty.paste_text(&text);
                }
            }
            AppId::BuiltIn(BuiltInApp::Monitor | BuiltInApp::Store | BuiltInApp::Settings | BuiltInApp::Git) => {}
            pty_id => {
                if let Some(pty) = self.ptys.get_mut(&pty_id) {
                    pty.paste_text(&text);
                }
            }
        }
    }

    pub fn has_active_pty(&self) -> bool {
        !self.ptys.is_empty() || !self.term_tabs.is_empty() || self.store_console_pty.is_some()
    }

    pub fn any_pty_dirty(&self) -> bool {
        self.ptys.values().any(PtyTerminal::take_dirty)
            || self.term_tabs.iter().any(|t| {
                t.primary.take_dirty() || t.split.as_ref().is_some_and(PtyTerminal::take_dirty)
            })
            || self.store_console_pty.as_ref().is_some_and(PtyTerminal::take_dirty)
    }

    pub fn on_tick(&mut self) {
        self.tick_count = self.tick_count.wrapping_add(1);
        self.reap_exited_ptys();
        let monitor_visible = self
            .current_ws()
            .windows
            .iter()
            .any(|w| w.id == AppId::BuiltIn(BuiltInApp::Monitor) && !w.minimized);
        self.telemetry.refresh(monitor_visible);
        if let Some(bat) = self.telemetry.battery_pct {
            if !self.telemetry.battery_charging && bat <= 15 && !self.low_battery_warned {
                self.low_battery_warned = true;
                self.push_toast("Low Battery", format!("Battery at {bat}% — plug in charger"), None, None);
            } else if self.telemetry.battery_charging || bat > 20 {
                self.low_battery_warned = false;
            }
        }
        if self.notes_saved_flash > 0 {
            self.notes_saved_flash -= 1;
        }
        self.toasts.retain(|t| !t.is_expired());
        if self
            .pending_store_install
            .is_some_and(|(_, at)| at.elapsed() >= std::time::Duration::from_secs(15))
        {
            self.pending_store_install = None;
        }
        if self
            .pending_store_uninstall
            .is_some_and(|(_, at)| at.elapsed() >= std::time::Duration::from_secs(15))
        {
            self.pending_store_uninstall = None;
        }
        if self
            .pending_kill_pid
            .is_some_and(|(_, _, at)| at.elapsed() >= std::time::Duration::from_secs(10))
        {
            self.pending_kill_pid = None;
        }
        self.poll_open_file_request();
        self.poll_external_bus();
    }

    fn poll_external_bus(&mut self) {
        for (title, body) in drain_external_notifications() {
            self.push_toast(
                title,
                body,
                Some(self.active_ws),
                Some(AppId::BuiltIn(BuiltInApp::Terminal)),
            );
        }
        for t in crate::notifications::drain_bg_toasts() {
            self.toasts.insert(0, t);
            self.toasts.truncate(4);
        }
        for clip in drain_external_clipboard() {
            self.clipboard_history.retain(|x| x != &clip);
            self.clipboard_history.insert(0, clip.clone());
            self.clipboard_history.truncate(20);
            self.push_toast("Clipboard Saved", clip, None, None);
        }
    }

    fn poll_open_file_request(&mut self) {
        if fs::symlink_metadata(&self.open_req_path).is_err() {
            return;
        }
        if let Some(parent) = self.open_req_path.parent() {
            if crate::config::verify_private_dir(parent).is_err() {
                return;
            }
        }
        use std::sync::atomic::{AtomicU64, Ordering};
        static REQ_SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = REQ_SEQ.fetch_add(1, Ordering::Relaxed);
        let draining = self
            .open_req_path
            .with_extension(format!("draining.{}.{seq}", std::process::id()));
        if fs::rename(&self.open_req_path, &draining).is_err() {
            return;
        }
        let raw = match crate::config::read_owned_regular_file_capped(&draining, 4096) {
            Ok(s) => {
                let _ = fs::remove_file(&draining);
                s
            }
            Err(_) => {
                let _ = fs::remove_file(&draining);
                return;
            }
        };
        let target = raw.trim_end_matches(&['\r', '\n'][..]);
        if target.is_empty() || target.chars().any(|c| c.is_control()) {
            return;
        }
        if let Some(dir_str) = target.strip_prefix("dir:") {
            let dir_path = PathBuf::from(dir_str);
            let target_dir = if dir_path.is_dir() {
                dir_path
            } else if let Some(parent) = dir_path.parent() {
                parent.to_path_buf()
            } else {
                return;
            };
            if env::set_current_dir(&target_dir).is_ok() {
                self.git.refresh(&target_dir);
                self.new_terminal_tab();
                self.open_app(AppId::BuiltIn(BuiltInApp::Terminal));
                self.push_toast("Terminal", format!("Opened {}", target_dir.display()), None, None);
            }
            return;
        }
        if let Ok(meta) = fs::metadata(target) {
            if !meta.file_type().is_file() && !meta.file_type().is_dir() {
                return;
            }
        }

        let needs_respawn = target.starts_with('~')
            || target.starts_with('-')
            || target.chars().any(|c| {
                matches!(c, '%' | '*' | '?' | '[' | ']')
                    || (c.is_whitespace() && c != ' ')
            });
        let code_id = AppId::BuiltIn(BuiltInApp::Code);
        if needs_respawn && self.ptys.contains_key(&code_id) {
            self.push_toast(
                "Code Busy",
                "Close Code before opening filenames with special characters",
                Some(self.active_ws),
                Some(code_id),
            );
            return;
        }
        let opened = if self.code_is_hx && !needs_respawn {
            if let Some(pty) = self.ptys.get_mut(&code_id) {
                let mut escaped = String::with_capacity(target.len() + 8);
                for ch in target.chars() {
                    if matches!(ch, ' ' | '\\' | '"' | '\'') {
                        escaped.push('\\');
                    }
                    escaped.push(ch);
                }
                let cmd = format!("\x1b\x1b:open {escaped}\r");
                pty.write_bytes(cmd.as_bytes());
                true
            } else {
                self.spawn_code_with_file(target)
            }
        } else {
            self.spawn_code_with_file(target)
        };
        if opened {
            let desk = self.hits.desktop_area;
            self.workspaces[self.active_ws].open_or_focus(code_id, desk);
            self.push_toast(
                "Opened in Code",
                target.to_string(),
                Some(self.active_ws),
                Some(code_id),
            );
        } else {
            self.push_toast("Code", "Install hx or micro to open files", None, None);
        }
    }

    pub fn trigger_store_action(&mut self, idx: usize) {
        let Some(entry) = STORE_CATALOG.get(idx) else {
            return;
        };
        if entry.is_installed() {
            if entry.kind != EntryKind::TuiApp {
                self.open_store_app(idx);
                return;
            }
            if matches!(entry.binary, "yazi" | "hx" | "nvim" | "micro" | "herdr" | "tuimessenger") {
                self.push_toast(entry.name, "Built-in dock app (switch Code via Alt+Shift+C)", None, None);
                return;
            }
            let default_args: Vec<String> = if entry.binary == "w3m" {
                vec!["https://lite.duckduckgo.com/lite/".to_string()]
            } else {
                vec![]
            };
            // Pin / unpin to bottom dock and persist to config.toml
            if let Some(existing) = self
                .custom_apps
                .iter_mut()
                .find(|c| c.command == entry.binary)
            {
                if existing.args.is_empty() && !default_args.is_empty() {
                    existing.args = default_args;
                }
                existing.pinned = !existing.pinned;
                let state = if existing.pinned { "Pinned to dock" } else { "Unpinned" };
                self.push_toast(entry.name, state, None, None);
            } else if self.custom_apps.len() >= 64 {
                self.push_toast(entry.name, "Maximum 64 custom apps reached", None, None);
                return;
            } else {
                self.custom_apps.push(CustomAppConfig {
                    name: entry.name.to_string(),
                    command: entry.binary.to_string(),
                    args: default_args,
                    description: entry.description.to_string(),
                    pinned: true,
                });
                self.push_toast(entry.name, "Added & pinned to dock", None, None);
            }
            self.config.apps = self.custom_apps.clone();
            self.config.sanitize();
            self.custom_apps = self.config.apps.clone();
            if !self.config_save_protected {
                if let Ok(p) = config_path() {
                    let _ = save_config(&p, &self.config);
                }
            }
        } else {
            let install_cmd = entry.install_command(self.pkg_manager);
            let armed = self.pending_store_install.is_some_and(|(p_idx, at)| {
                p_idx == idx && at.elapsed() < std::time::Duration::from_secs(15)
            });
            if !armed {
                self.pending_store_install = Some((idx, std::time::Instant::now()));
                self.push_toast(
                    format!("Confirm Install: {}", entry.name),
                    format!("Press Enter/Install again to run: {install_cmd}"),
                    Some(self.active_ws),
                    Some(AppId::BuiltIn(BuiltInApp::Store)),
                );
                return;
            }
            if self
                .store_console_pty
                .as_mut()
                .is_some_and(|p| !p.has_exited())
            {
                self.push_toast(
                    "Store Console Busy",
                    "Wait for the running install to finish or press Esc to cancel",
                    Some(self.active_ws),
                    Some(AppId::BuiltIn(BuiltInApp::Store)),
                );
                return;
            }
            self.pending_store_install = None;
            self.pending_store_uninstall = None;
            self.store_install_failed.remove(&idx);
            let sh_name = entry.name.replace('\'', "'\\''");
            let sh_pkg = self.pkg_manager.label().replace('\'', "'\\''");
            let sh_cmd = install_cmd.replace('\'', "'\\''");
            let banner = format!(
                "echo '>>> termos store: installing {sh_name} via {sh_pkg}'; echo '$ {sh_cmd}'; {install_cmd}"
            );
            self.store_console_title = format!("{} ({})", entry.name, self.pkg_manager.label());
            self.store_console_focused = true;
            match PtyTerminal::spawn_with_scrollback("/bin/sh", &["-c", &banner], &[], 96, 10, None, 256) {
                Ok(pty) => {
                    self.store_installing = Some((idx, false));
                    self.store_console_pty = Some(pty);
                    self.push_toast(
                        format!("Installing {}", entry.name),
                        install_cmd,
                        Some(self.active_ws),
                        Some(AppId::BuiltIn(BuiltInApp::Store)),
                    );
                }
                Err(e) => {
                    self.store_console_pty = None;
                    self.push_toast(
                        format!("Install Failed: {}", entry.name),
                        e.to_string(),
                        Some(self.active_ws),
                        Some(AppId::BuiltIn(BuiltInApp::Store)),
                    );
                }
            }
        }
    }

    pub fn trigger_store_update(&mut self, idx: usize) {
        let Some(entry) = STORE_CATALOG.get(idx) else {
            return;
        };
        if !entry.is_installed() {
            return;
        }
        if self
            .store_console_pty
            .as_mut()
            .is_some_and(|p| !p.has_exited())
        {
            self.push_toast(
                "Store Console Busy",
                "Wait for the running command to finish or press Esc to cancel",
                Some(self.active_ws),
                Some(AppId::BuiltIn(BuiltInApp::Store)),
            );
            return;
        }
        let upd_cmd = entry.update_command(self.pkg_manager);
        let sh_name = entry.name.replace('\'', "'\\''");
        let sh_cmd = upd_cmd.replace('\'', "'\\''");
        let banner = format!(
            "echo '>>> termos store: updating {sh_name}'; echo '$ {sh_cmd}'; {upd_cmd}"
        );
        self.store_console_title = format!("Update {}", entry.name);
        self.store_console_focused = true;
        match PtyTerminal::spawn_with_scrollback("/bin/sh", &["-c", &banner], &[], 96, 10, None, 256) {
            Ok(pty) => {
                self.store_installing = Some((idx, false));
                self.store_console_pty = Some(pty);
                self.push_toast(
                    format!("Updating {}", entry.name),
                    "Running update in Store console",
                    Some(self.active_ws),
                    Some(AppId::BuiltIn(BuiltInApp::Store)),
                );
            }
            Err(e) => {
                self.store_console_pty = None;
                self.push_toast(
                    format!("Update Failed: {}", entry.name),
                    e.to_string(),
                    Some(self.active_ws),
                    Some(AppId::BuiltIn(BuiltInApp::Store)),
                );
            }
        }
    }

    pub fn snap_focused_window(&mut self, left: bool) {
        self.snap_focused_zone(if left { SnapZone::Left } else { SnapZone::Right });
    }

    pub fn snap_window_to_zone(&mut self, id: AppId, zone: SnapZone) {
        let desk = self.hits.desktop_area;
        if desk.width < 20 || desk.height < 8 {
            return;
        }
        self.drag = None;
        if zone == SnapZone::Fullscreen {
            self.current_ws_mut().toggle_maximize(id);
            return;
        }
        let rect = snap_rect(zone, desk);
        if let Some(w) = self.current_ws_mut().windows.iter_mut().find(|w| w.id == id) {
            w.maximized = false;
            w.minimized = false;
            w.rect = Some(rect);
        }
    }

    pub fn snap_focused_zone(&mut self, zone: SnapZone) {
        let Some(fid) = self.current_ws().focused else { return };
        self.snap_window_to_zone(fid, zone);
    }

    pub fn move_focused_window_to_ws(&mut self, target_ws: usize) {
        if target_ws >= WORKSPACE_COUNT || target_ws == self.active_ws {
            return;
        }
        let Some(fid) = self.current_ws().focused else {
            return;
        };
        let win = {
            let ws = self.current_ws_mut();
            let pos = ws.windows.iter().position(|w| w.id == fid);
            let w = pos.map(|i| ws.windows.remove(i));
            ws.focused = ws.windows.last().map(|x| x.id);
            w
        };
        if let Some(mut w) = win {
            w.minimized = false;
            self.workspaces[target_ws].windows.retain(|x| x.id != w.id);
            self.workspaces[target_ws].windows.push(w);
            self.workspaces[target_ws].focused = Some(fid);
            self.active_ws = target_ws;
            self.push_toast(
                "Moved Window",
                format!("{} → Workspace {}", self.app_title(fid), target_ws + 1),
                None,
                None,
            );
        }
    }

    pub fn toggle_quick_tray(&mut self) {
        self.quick_tray_open = !self.quick_tray_open;
        if self.quick_tray_open {
            self.audio_volume = crate::sysinfo::read_audio_volume();
            self.launcher_open = false;
            self.palette_open = false;
            self.clipboard_open = false;
            self.help_open = false;
            self.project_open = false;
            self.add_app_open = false;
        }
    }

    pub fn all_palette_commands() -> &'static [(&'static str, &'static str, &'static str)] {
        &[
            ("Window", "Toggle True Fullscreen", "Alt+Z"),
            ("Window", "Auto-Tile Workspace", "Alt+G"),
            ("Window", "Snap Window Left Half", "Alt+Left"),
            ("Window", "Snap Window Right Half", "Alt+Right"),
            ("Window", "Cycle Open Windows", "Alt+Tab"),
            ("Window", "Move Window to Workspace 1", "Alt+Shift+1"),
            ("Window", "Move Window to Workspace 2", "Alt+Shift+2"),
            ("Window", "Move Window to Workspace 3", "Alt+Shift+3"),
            ("Window", "Move Window to Workspace 4", "Alt+Shift+4"),
            ("App", "Open Applications Grid", "Ctrl+P"),
            ("App", "Open Files (Yazi)", "Alt+F"),
            ("App", "Open Terminal", "Alt+T"),
            ("App", "Open Code Editor", "Alt+C"),
            ("App", "Switch Code Editor (Helix/Neovim/Micro)", "Alt+Shift+C"),
            ("App", "Open Git Workbench", "Alt+I"),
            ("App", "Open Messages (TuiMessenger)", "Alt+D"),
            ("App", "Open System Monitor", "Alt+M"),
            ("App", "Open Notes", "Alt+N"),
            ("App", "Open Dev & AI Store", "Alt+S"),
            ("App", "Open Settings", "Alt+,"),
            ("Tool", "Switch Project Directory", "Alt+P"),
            ("Tool", "Keyboard Shortcuts Cheat Sheet", "Alt+H"),
            ("Tool", "Clipboard History", "Alt+V"),
            ("Tool", "Add Custom Dock App", ""),
            ("Theme", "Theme: Graphite", ""),
            ("Theme", "Theme: Nord", ""),
            ("Theme", "Theme: Gruvbox", ""),
            ("Theme", "Theme: Ink", ""),
            ("Wallpaper", "Wallpaper: Contour (2x4 Braille)", ""),
            ("Wallpaper", "Wallpaper: Starfield (2x4 Braille)", ""),
            ("Wallpaper", "Wallpaper: Minimal (Dithered)", ""),
            ("Wallpaper", "Wallpaper: Alpine (2x2 Quadrant)", ""),
            ("Wallpaper", "Wallpaper: Matrix (Digital Rain)", ""),
            ("Wallpaper", "Wallpaper: Nebula (2x2 Quadrant)", ""),
            ("Window", "Snap Top-Left Quarter", "Drag TL"),
            ("Window", "Snap Top-Right Quarter", "Drag TR"),
            ("Window", "Snap Bottom-Left Quarter", "Drag BL"),
            ("Window", "Snap Bottom-Right Quarter", "Drag BR"),
            ("Tool", "Save Project Layout (.termos.toml)", ""),
        ]
    }

    pub fn set_wallpaper_fps(&mut self, fps: u8) {
        self.config.general.wallpaper_fps = fps.min(30);
        if !self.config_save_protected
            && let Ok(p) = config_path()
        {
            let _ = save_config(&p, &self.config);
        }
    }

    pub fn has_fullscreen_window(&self) -> bool {
        self.current_ws().focused.is_some_and(|fid| {
            self.current_ws()
                .windows
                .iter()
                .any(|w| w.id == fid && !w.minimized && w.maximized)
        })
    }

    pub fn is_desktop_covered(&self) -> bool {
        self.has_fullscreen_window()
    }

    pub fn wallpaper_pause_reason(&self) -> Option<&'static str> {
        if self.is_desktop_covered() {
            return Some("Fullscreen");
        }
        if self.config.general.wallpaper_power_save
            && !self.telemetry.battery_charging
            && self.telemetry.battery_pct.is_some_and(|b| b <= 15)
        {
            return Some("Battery");
        }
        None
    }

    pub fn effective_wallpaper_fps(&self) -> u8 {
        let configured = self.config.general.wallpaper_fps.min(30);
        if !self.wallpaper.is_animated() || configured == 0 {
            return 0;
        }
        if self.wallpaper_pause_reason().is_some() {
            return 0;
        }
        if self.config.general.wallpaper_power_save
            && (self.is_ssh
                || (!self.telemetry.battery_charging
                    && self.telemetry.battery_pct.is_some_and(|b| b <= 40)))
        {
            return configured.min(10);
        }
        configured
    }

    pub fn wallpaper_frame_interval(&self) -> Option<std::time::Duration> {
        let fps = self.effective_wallpaper_fps();
        if fps == 0 {
            None
        } else {
            Some(std::time::Duration::from_millis((1000 / u64::from(fps)).max(16)))
        }
    }

    pub fn filtered_palette_commands(&self) -> Vec<(usize, &'static str, &'static str, &'static str)> {
        let q = self.palette_query.trim().to_lowercase();
        Self::all_palette_commands()
            .iter()
            .enumerate()
            .filter(|(_, (cat, lbl, hint))| {
                q.is_empty()
                    || cat.to_lowercase().contains(&q)
                    || lbl.to_lowercase().contains(&q)
                    || hint.to_lowercase().contains(&q)
            })
            .map(|(i, (c, l, h))| (i, *c, *l, *h))
            .collect()
    }

    pub fn execute_palette_command(&mut self, idx: usize) {
        self.palette_open = false;
        self.palette_query.clear();
        self.palette_selected = 0;
        let desk = self.hits.desktop_area;
        match idx {
            0 => {
                if let Some(f) = self.current_ws().focused {
                    self.current_ws_mut().toggle_maximize(f);
                }
            }
            1 => self.current_ws_mut().auto_tile(desk),
            2 => self.snap_focused_window(true),
            3 => self.snap_focused_window(false),
            4 => self.cycle_window_focus(),
            5 => self.move_focused_window_to_ws(0),
            6 => self.move_focused_window_to_ws(1),
            7 => self.move_focused_window_to_ws(2),
            8 => self.move_focused_window_to_ws(3),
            9 => {
                self.launcher_open = true;
                self.launcher_query.clear();
                self.launcher_selected = 0;
            }
            10 => self.open_app(AppId::BuiltIn(BuiltInApp::Files)),
            11 => self.open_app(AppId::BuiltIn(BuiltInApp::Terminal)),
            12 => self.open_app(AppId::BuiltIn(BuiltInApp::Code)),
            13 => {
                self.code_picker_open = true;
                self.open_app(AppId::BuiltIn(BuiltInApp::Code));
            }
            14 => self.open_app(AppId::BuiltIn(BuiltInApp::Git)),
            15 => self.open_app(AppId::BuiltIn(BuiltInApp::Messages)),
            16 => self.open_app(AppId::BuiltIn(BuiltInApp::Monitor)),
            17 => self.open_app(AppId::BuiltIn(BuiltInApp::Notes)),
            18 => self.open_app(AppId::BuiltIn(BuiltInApp::Store)),
            19 => self.open_app(AppId::BuiltIn(BuiltInApp::Settings)),
            20 => self.open_project_switcher(),
            21 => self.help_open = true,
            22 => {
                self.clipboard_open = true;
                self.clipboard_selected = 0;
            }
            23 => {
                self.add_app_open = true;
                self.add_app_name.clear();
                self.add_app_cmd.clear();
                self.add_app_field = 0;
            }
            24 => self.apply_theme_preset(ThemePreset::Graphite),
            25 => self.apply_theme_preset(ThemePreset::Nord),
            26 => self.apply_theme_preset(ThemePreset::Gruvbox),
            27 => self.apply_theme_preset(ThemePreset::Ink),
            28..=33 => {
                let slugs = ["contour", "starfield", "minimal", "alpine", "matrix", "nebula"];
                let slug = slugs[idx - 28];
                self.wallpaper = WallpaperKind::from_spec(slug, &self.custom_wallpapers);
                self.config.general.wallpaper = slug.to_string();
                if !self.config_save_protected
                    && let Ok(p) = config_path()
                {
                    let _ = save_config(&p, &self.config);
                }
            }
            34 => self.snap_focused_zone(SnapZone::TopLeft),
            35 => self.snap_focused_zone(SnapZone::TopRight),
            36 => self.snap_focused_zone(SnapZone::BottomLeft),
            37 => self.snap_focused_zone(SnapZone::BottomRight),
            38 => self.save_current_project_layout(),
            _ => {}
        }
    }

    pub fn cycle_window_focus(&mut self) {
        let ws = self.current_ws_mut();
        let visible_ids: Vec<AppId> = ws.windows.iter().filter(|w| !w.minimized).map(|w| w.id).collect();
        if visible_ids.len() < 2 {
            return;
        }
        let next_id = visible_ids[0];
        ws.bring_to_front(next_id);
    }

    pub fn open_project_switcher(&mut self) {
        let mut dirs_found: Vec<PathBuf> = Vec::new();
        if let Ok(cwd) = env::current_dir() {
            dirs_found.push(cwd.clone());
            if let Some(parent) = cwd.parent() {
                dirs_found.push(parent.to_path_buf());
                if let Ok(rd) = fs::read_dir(parent) {
                    for e in rd.flatten().take(48) {
                        let p = e.path();
                        if p.is_dir() && is_project_dir(&p) && !dirs_found.contains(&p) {
                            dirs_found.push(p);
                        }
                    }
                }
            }
        }
        if let Some(home) = dirs::home_dir() {
            for sub in ["projects", "Projects", "code", "dev", "src", "Documents"] {
                let root = home.join(sub);
                if let Ok(rd) = fs::read_dir(&root) {
                    for e in rd.flatten().take(48) {
                        let p = e.path();
                        if p.is_dir() && is_project_dir(&p) && !dirs_found.contains(&p) {
                            dirs_found.push(p);
                        }
                    }
                }
            }
        }
        self.project_candidates = dirs_found;
        self.project_query.clear();
        self.project_selected = 0;
        self.project_open = true;
        self.launcher_open = false;
        self.clipboard_open = false;
        self.help_open = false;
        self.add_app_open = false;
    }

    pub fn filtered_projects(&self) -> Vec<(usize, PathBuf)> {
        let q = self.project_query.trim().to_lowercase();
        self.project_candidates
            .iter()
            .enumerate()
            .filter(|(_, p)| q.is_empty() || p.to_string_lossy().to_lowercase().contains(&q))
            .map(|(i, p)| (i, p.clone()))
            .collect()
    }

    pub fn switch_project_dir(&mut self, dir: PathBuf) {
        if !dir.is_dir() {
            self.push_toast("Project Switcher", format!("Directory not found: {}", dir.display()), None, None);
            return;
        }
        if let Err(e) = env::set_current_dir(&dir) {
            self.push_toast("Project Switcher", format!("Failed: {e}"), None, None);
            return;
        }
        self.project_open = false;
        self.git.refresh(&dir);
        self.push_toast("Project Switched", dir.display().to_string(), None, None);
    }

    pub fn submit_add_custom_app(&mut self) {
        let name = self.add_app_name.trim().to_string();
        let cmd = self.add_app_cmd.trim().to_string();
        if name.is_empty() || cmd.is_empty() {
            self.push_toast("Add Custom App", "Enter both a Name and a Command", None, None);
            return;
        }
        if self.custom_apps.len() >= 64 {
            self.push_toast("Add Custom App", "Maximum 64 custom apps reached", None, None);
            return;
        }
        let mut parts = cmd.split_whitespace();
        let Some(bin) = parts.next() else { return };
        let args: Vec<String> = parts.map(String::from).collect();
        self.custom_apps.push(CustomAppConfig {
            name: name.clone(),
            command: bin.to_string(),
            args,
            description: format!("Custom app ({bin})"),
            pinned: true,
        });
        self.config.apps = self.custom_apps.clone();
        self.config.sanitize();
        self.custom_apps = self.config.apps.clone();
        if !self.config_save_protected {
            if let Ok(p) = config_path() {
                let _ = save_config(&p, &self.config);
            }
        }
        self.add_app_open = false;
        self.add_app_name.clear();
        self.add_app_cmd.clear();
        self.add_app_field = 0;
        self.push_toast("Custom App Added", format!("{name} pinned to dock"), None, None);
    }

    pub fn trigger_store_uninstall(&mut self, idx: usize) {
        let Some(entry) = STORE_CATALOG.get(idx) else {
            return;
        };
        let installed = entry.is_installed();
        let failed = self.store_install_failed.contains(&idx);
        if !installed && !failed {
            return;
        }
        let uninst_cmd = entry.uninstall_command(self.pkg_manager);
        let armed = self.pending_store_uninstall.is_some_and(|(p_idx, at)| {
            p_idx == idx && at.elapsed() < std::time::Duration::from_secs(15)
        });
        if !armed {
            self.pending_store_uninstall = Some((idx, std::time::Instant::now()));
            self.pending_store_install = None;
            self.push_toast(
                format!("Confirm Uninstall: {}", entry.name),
                "Click Uninstall (or press u) again to remove/clean up",
                Some(self.active_ws),
                Some(AppId::BuiltIn(BuiltInApp::Store)),
            );
            return;
        }
        if self
            .store_console_pty
            .as_mut()
            .is_some_and(|p| !p.has_exited())
        {
            self.push_toast(
                "Store Console Busy",
                "Wait for the running command to finish or press Esc to cancel",
                Some(self.active_ws),
                Some(AppId::BuiltIn(BuiltInApp::Store)),
            );
            return;
        }
        self.pending_store_uninstall = None;
        let sh_name = entry.name.replace('\'', "'\\''");
        let sh_cmd = uninst_cmd.replace('\'', "'\\''");
        let banner = format!(
            "echo '>>> termos store: uninstalling {sh_name}'; echo '$ {sh_cmd}'; {uninst_cmd}"
        );
        self.store_console_title = format!("Uninstall {}", entry.name);
        self.store_console_focused = true;
        match PtyTerminal::spawn_with_scrollback("/bin/sh", &["-c", &banner], &[], 96, 10, None, 256) {
            Ok(pty) => {
                self.store_installing = Some((idx, true));
                self.store_console_pty = Some(pty);
                self.push_toast(
                    format!("Uninstalling {}", entry.name),
                    "Cleaning up binaries and packages",
                    Some(self.active_ws),
                    Some(AppId::BuiltIn(BuiltInApp::Store)),
                );
            }
            Err(e) => {
                self.store_console_pty = None;
                self.push_toast(
                    format!("Uninstall Failed: {}", entry.name),
                    e.to_string(),
                    Some(self.active_ws),
                    Some(AppId::BuiltIn(BuiltInApp::Store)),
                );
            }
        }
    }

    pub fn open_store_app(&mut self, catalog_idx: usize) {
        let Some(entry) = STORE_CATALOG.get(catalog_idx) else {
            return;
        };
        if matches!(entry.kind, EntryKind::Language | EntryKind::CliTool | EntryKind::Pack) {
            if self
                .store_console_pty
                .as_mut()
                .is_some_and(|p| !p.has_exited())
            {
                self.push_toast(
                    "Store Console Busy",
                    "Wait for the running command to finish or press Esc to cancel",
                    Some(self.active_ws),
                    Some(AppId::BuiltIn(BuiltInApp::Store)),
                );
                return;
            }
            let check = if entry.kind == EntryKind::Pack {
                let mut parts = vec![format!("echo '=== {} status ==='", entry.name)];
                for b in entry.pack_binaries() {
                    parts.push(format!(
                        r#"if p=$(command -v '{b}' 2>/dev/null); then echo "  [OK] {b} -> $p"; else echo "  [MISSING] {b}"; fi"#
                    ));
                }
                parts.join("; ")
            } else if entry.binary == "bat" {
                r#"b=$(command -v bat || command -v batcat); echo "$b" && "$b" --version"#.to_string()
            } else {
                let bin_sh = entry.binary.replace('\'', "'\\''");
                let ver_flag = match entry.binary {
                    "go" | "zig" => "version",
                    "java" => "-version",
                    _ => "--version",
                };
                format!("command -v '{bin_sh}' && '{bin_sh}' {ver_flag}")
            };
            self.store_console_title = format!("{} check", entry.name);
            self.store_console_focused = false;
            match PtyTerminal::spawn_with_scrollback("/bin/sh", &["-c", &check], &[], 96, 10, None, 256) {
                Ok(pty) => self.store_console_pty = Some(pty),
                Err(e) => {
                    self.store_console_pty = None;
                    self.push_toast(
                        format!("Check Failed: {}", entry.name),
                        e.to_string(),
                        Some(self.active_ws),
                        Some(AppId::BuiltIn(BuiltInApp::Store)),
                    );
                }
            }
            return;
        }
        if matches!(entry.binary, "hx" | "nvim" | "micro") {
            self.select_code_editor(entry.binary);
            return;
        }
        if let Some(built_in) = match entry.binary {
            "yazi" => Some(AppId::BuiltIn(BuiltInApp::Files)),
            "herdr" => Some(AppId::BuiltIn(BuiltInApp::Ai)),
            "tuimessenger" => Some(AppId::BuiltIn(BuiltInApp::Messages)),
            _ => None,
        } {
            self.open_app(built_in);
            return;
        }
        let default_args: Vec<String> = if entry.binary == "w3m" {
            vec!["https://lite.duckduckgo.com/lite/".to_string()]
        } else {
            vec![]
        };
        let custom_idx = if let Some(pos) = self
            .custom_apps
            .iter()
            .position(|c| c.command == entry.binary)
        {
            if self.custom_apps[pos].args.is_empty() && !default_args.is_empty() {
                self.custom_apps[pos].args = default_args;
            }
            pos
        } else if self.custom_apps.len() >= 64 {
            self.push_toast(entry.name, "Maximum 64 custom apps reached", None, None);
            return;
        } else {
            self.custom_apps.push(CustomAppConfig {
                name: entry.name.to_string(),
                command: entry.binary.to_string(),
                args: default_args,
                description: entry.description.to_string(),
                pinned: false,
            });
            self.custom_apps.len() - 1
        };
        self.open_app(AppId::Custom(custom_idx));
    }

    pub fn paste_clipboard_item(&mut self, idx: usize) {
        let Some(text) = self.clipboard_history.get(idx).cloned() else {
            return;
        };
        self.clipboard_open = false;
        self.handle_paste(text);
    }


    pub fn handle_key(&mut self, key: KeyEvent) {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('q') {
            save_session(self);
            self.should_quit = true;
            return;
        }
        if (key.modifiers.contains(KeyModifiers::ALT) && key.code == KeyCode::Char(' '))
            || (key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('p'))
        {
            self.launcher_open = !self.launcher_open;
            self.clipboard_open = false;
            self.drag = None;
            self.launcher_query.clear();
            self.launcher_selected = 0;
            return;
        }

        if key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::Char('k' | 'K')) {
            self.palette_open = !self.palette_open;
            self.palette_query.clear();
            self.palette_selected = 0;
            self.launcher_open = false;
            self.quick_tray_open = false;
            self.clipboard_open = false;
            self.help_open = false;
            self.project_open = false;
            self.add_app_open = false;
            return;
        }

        if key.modifiers.contains(KeyModifiers::ALT) {
            match key.code {
                KeyCode::Char(c @ ('!' | '@' | '#' | '$')) => {
                    let target = match c {
                        '!' => 0,
                        '@' => 1,
                        '#' => 2,
                        _ => 3,
                    };
                    self.move_focused_window_to_ws(target);
                    return;
                }
                KeyCode::Char(c @ '1'..='4') if key.modifiers.contains(KeyModifiers::SHIFT) => {
                    self.move_focused_window_to_ws((c as u8 - b'1') as usize);
                    return;
                }
                KeyCode::Char(c @ '1'..='4') => {
                    self.active_ws = (c as u8 - b'1') as usize;
                    self.launcher_open = false;
                    self.launcher_query.clear();
                    self.launcher_selected = 0;
                    self.clipboard_open = false;
                    self.drag = None;
                    self.pending_kill_pid = None;
                    return;
                }
                KeyCode::Char('v' | 'V') => {
                    self.clipboard_open = !self.clipboard_open;
                    self.launcher_open = false;
                    self.drag = None;
                    self.launcher_query.clear();
                    self.launcher_selected = 0;
                    self.clipboard_selected = 0;
                    return;
                }
                KeyCode::Char('b' | 'B') => {
                    self.wallpaper = self.wallpaper.next(&self.custom_wallpapers);
                    return;
                }
                KeyCode::Char('g' | 'G') => {
                    self.drag = None;
                    let desk = self.hits.desktop_area;
                    self.workspaces[self.active_ws].auto_tile(desk);
                    return;
                }
                KeyCode::Left => {
                    self.snap_focused_window(true);
                    return;
                }
                KeyCode::Right => {
                    self.snap_focused_window(false);
                    return;
                }
                KeyCode::Up => {
                    self.drag = None;
                    if let Some(focused) = self.current_ws().focused {
                        self.current_ws_mut().toggle_maximize(focused);
                    }
                    return;
                }
                KeyCode::Tab => {
                    self.cycle_window_focus();
                    return;
                }
                KeyCode::Char('h' | 'H') => {
                    self.help_open = !self.help_open;
                    self.launcher_open = false;
                    self.clipboard_open = false;
                    self.project_open = false;
                    self.add_app_open = false;
                    return;
                }
                KeyCode::Char('p' | 'P') => {
                    if self.project_open {
                        self.project_open = false;
                    } else {
                        self.open_project_switcher();
                    }
                    return;
                }
                KeyCode::Char('C') if key.modifiers.contains(KeyModifiers::SHIFT) => {
                    self.code_picker_open = !self.code_picker_open;
                    self.open_app(AppId::BuiltIn(BuiltInApp::Code));
                    return;
                }
                KeyCode::Char(shortcut @ ('f' | 'F' | 't' | 'T' | 'c' | 'C' | 'i' | 'I' | 'd' | 'D' | 'm' | 'M' | 'n' | 'N' | 's' | 'S' | 'a' | 'A' | ',')) => {
                    let target = match shortcut {
                        'f' | 'F' => BuiltInApp::Files,
                        't' | 'T' => BuiltInApp::Terminal,
                        'c' | 'C' => BuiltInApp::Code,
                        'i' | 'I' => BuiltInApp::Git,
                        'd' | 'D' => BuiltInApp::Messages,
                        'm' | 'M' => BuiltInApp::Monitor,
                        'n' | 'N' => BuiltInApp::Notes,
                        's' | 'S' => BuiltInApp::Store,
                        'a' | 'A' => BuiltInApp::Ai,
                        _ => BuiltInApp::Settings,
                    };
                    self.open_app(AppId::BuiltIn(target));
                    self.launcher_open = false;
                    self.launcher_query.clear();
                    self.launcher_selected = 0;
                    self.clipboard_open = false;
                    self.drag = None;
                    return;
                }
                KeyCode::Char('z' | 'Z') => {
                    self.drag = None;
                    if let Some(focused) = self.current_ws().focused {
                        self.current_ws_mut().toggle_maximize(focused);
                    }
                    return;
                }
                KeyCode::Char('w' | 'W') => {
                    if let Some(focused) = self.current_ws().focused {
                        self.close_window(focused);
                    }
                    return;
                }
                _ => {}
            }
        }

        let modal = self.active_modal();
        if modal == Some(InputModal::QuickTray) {
            if key.code == KeyCode::Esc {
                self.quick_tray_open = false;
            }
            return;
        }
        if modal == Some(InputModal::Palette) {
            let items = self.filtered_palette_commands();
            match key.code {
                KeyCode::Esc => {
                    self.palette_open = false;
                    self.palette_query.clear();
                }
                KeyCode::Up => {
                    self.palette_selected = self.palette_selected.saturating_sub(1);
                }
                KeyCode::Down if !items.is_empty() => {
                    self.palette_selected = (self.palette_selected + 1).min(items.len() - 1);
                }
                KeyCode::Enter => {
                    if let Some(&(cmd_idx, _, _, _)) = items.get(self.palette_selected) {
                        self.execute_palette_command(cmd_idx);
                    }
                }
                KeyCode::Backspace => {
                    self.palette_query.pop();
                    self.palette_selected = 0;
                }
                KeyCode::Char(c)
                    if !c.is_control()
                        && !key.modifiers.contains(KeyModifiers::CONTROL)
                        && self.palette_query.chars().count() < 96 =>
                {
                    self.palette_query.push(c);
                    self.palette_selected = 0;
                }
                _ => {}
            }
            return;
        }
        if modal == Some(InputModal::Help) {
            if matches!(key.code, KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q')) {
                self.help_open = false;
            }
            return;
        }
        if modal == Some(InputModal::AddApp) {
            match key.code {
                KeyCode::Esc => {
                    self.add_app_open = false;
                }
                KeyCode::Tab | KeyCode::Down | KeyCode::Up => {
                    self.add_app_field = 1 - self.add_app_field;
                }
                KeyCode::Enter => {
                    if self.add_app_field == 0 && self.add_app_cmd.is_empty() {
                        self.add_app_field = 1;
                    } else {
                        self.submit_add_custom_app();
                    }
                }
                KeyCode::Backspace => {
                    if self.add_app_field == 0 {
                        self.add_app_name.pop();
                    } else {
                        self.add_app_cmd.pop();
                    }
                }
                KeyCode::Char(c) if !c.is_control() && !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    if self.add_app_field == 0 && self.add_app_name.chars().count() < 32 {
                        self.add_app_name.push(c);
                    } else if self.add_app_field == 1 && self.add_app_cmd.chars().count() < 96 {
                        self.add_app_cmd.push(c);
                    }
                }
                _ => {}
            }
            return;
        }
        if modal == Some(InputModal::Project) {
            let filtered = self.filtered_projects();
            match key.code {
                KeyCode::Esc => {
                    self.project_open = false;
                }
                KeyCode::Up => {
                    self.project_selected = self.project_selected.saturating_sub(1);
                }
                KeyCode::Down if !filtered.is_empty() => {
                    self.project_selected = (self.project_selected + 1).min(filtered.len() - 1);
                }
                KeyCode::Enter => {
                    if let Some((_, p)) = filtered.get(self.project_selected) {
                        self.switch_project_dir(p.clone());
                    } else if !self.project_query.trim().is_empty() {
                        let raw = self.project_query.trim();
                        let expanded = if let Some(rest) = raw.strip_prefix("~/") {
                            dirs::home_dir().map(|h| h.join(rest)).unwrap_or_else(|| PathBuf::from(raw))
                        } else {
                            PathBuf::from(raw)
                        };
                        self.switch_project_dir(expanded);
                    }
                }
                KeyCode::Backspace => {
                    self.project_query.pop();
                    self.project_selected = 0;
                }
                KeyCode::Char(c)
                    if !c.is_control()
                        && !key.modifiers.contains(KeyModifiers::CONTROL)
                        && self.project_query.chars().count() < 128 =>
                {
                    self.project_query.push(c);
                    self.project_selected = 0;
                }
                _ => {}
            }
            return;
        }
        if modal == Some(InputModal::Clipboard) {
            match key.code {
                KeyCode::Esc => self.clipboard_open = false,
                KeyCode::Up => {
                    self.clipboard_selected = self.clipboard_selected.saturating_sub(1);
                }
                KeyCode::Down if !self.clipboard_history.is_empty() => {
                    self.clipboard_selected =
                        (self.clipboard_selected + 1).min(self.clipboard_history.len() - 1);
                }
                KeyCode::Enter => self.paste_clipboard_item(self.clipboard_selected),
                _ => {}
            }
            return;
        }

        if modal == Some(InputModal::Launcher) {
            self.handle_launcher_key(key);
            return;
        }

        let Some(focused) = self.current_ws().focused else {
            if key.code == KeyCode::Char(' ') {
                self.launcher_open = true;
                self.launcher_query.clear();
                self.launcher_selected = 0;
            }
            return;
        };

        match focused {
            AppId::BuiltIn(BuiltInApp::Monitor) => self.handle_monitor_key(key),
            AppId::BuiltIn(BuiltInApp::Notes) => self.handle_notes_key(key),
            AppId::BuiltIn(BuiltInApp::Store) => self.handle_store_key(key),
            AppId::BuiltIn(BuiltInApp::Git) => self.handle_git_key(key),
            AppId::BuiltIn(BuiltInApp::Terminal) => self.handle_terminal_key(key),
            AppId::BuiltIn(BuiltInApp::Settings) => self.handle_settings_key(key),
            AppId::BuiltIn(BuiltInApp::Files) if !self.ptys.contains_key(&AppId::BuiltIn(BuiltInApp::Files)) => {
                if key.code == KeyCode::Enter {
                    if let Some(idx) = STORE_CATALOG.iter().position(|e| e.binary == "yazi") {
                        self.focus_store_item_and_trigger(idx);
                    }
                }
            }
            AppId::BuiltIn(BuiltInApp::Messages) if !self.ptys.contains_key(&AppId::BuiltIn(BuiltInApp::Messages)) => {
                if key.code == KeyCode::Enter {
                    if let Some(idx) = STORE_CATALOG.iter().position(|e| e.binary == "tuimessenger") {
                        self.focus_store_item_and_trigger(idx);
                    }
                }
            }
            AppId::BuiltIn(BuiltInApp::Code) if self.code_picker_open || !self.ptys.contains_key(&AppId::BuiltIn(BuiltInApp::Code)) => {
                match key.code {
                    KeyCode::Char('1') => self.select_code_editor("hx"),
                    KeyCode::Char('2') => self.select_code_editor("nvim"),
                    KeyCode::Char('3') => self.select_code_editor("micro"),
                    KeyCode::Esc if self.ptys.contains_key(&AppId::BuiltIn(BuiltInApp::Code)) => {
                        self.code_picker_open = false;
                    }
                    _ => {}
                }
            }
            pty_id => {
                if let Some(pty) = self.ptys.get_mut(&pty_id) {
                    forward_key_to_pty(pty, key);
                }
            }
        }
    }

    fn handle_git_key(&mut self, key: KeyEvent) {
        if self.git.commit_editing {
            match key.code {
                KeyCode::Esc => self.git.commit_editing = false,
                KeyCode::Enter => {
                    if let Some(msg) = self.git.commit_staged() {
                        self.push_toast(
                            "termos Git",
                            msg,
                            Some(self.active_ws),
                            Some(AppId::BuiltIn(BuiltInApp::Git)),
                        );
                    }
                }
                KeyCode::Backspace => {
                    self.git.commit_msg.pop();
                }
                KeyCode::Char(c)
                    if !key.modifiers.contains(KeyModifiers::CONTROL)
                        && !key.modifiers.contains(KeyModifiers::ALT)
                        && !c.is_control()
                        && self.git.commit_msg.chars().count() < 512 =>
                {
                    self.git.commit_msg.push(c);
                }
                _ => {}
            }
            return;
        }

        match key.code {
            KeyCode::Char('1') => self.git.set_tab(GitTab::Changes),
            KeyCode::Char('2') => self.git.set_tab(GitTab::Graph),
            KeyCode::Char('3') => self.git.set_tab(GitTab::Branches),
            KeyCode::Char('4') => self.git.set_tab(GitTab::Stash),
            KeyCode::Tab => self.git.set_tab(self.git.tab.next()),
            KeyCode::BackTab => self.git.set_tab(self.git.tab.prev()),
            KeyCode::Down | KeyCode::Char('j') => self.git.move_selection(1),
            KeyCode::Up | KeyCode::Char('k') => self.git.move_selection(-1),
            KeyCode::PageDown => self.git.scroll_diff(10),
            KeyCode::PageUp => self.git.scroll_diff(-10),
            KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.git.scroll_diff(10);
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.git.scroll_diff(-10);
            }
            KeyCode::Char(' ') if self.git.tab == GitTab::Changes => {
                self.git.toggle_stage_selected();
            }
            KeyCode::Char('a') if self.git.tab == GitTab::Changes => {
                self.git.stage_all();
            }
            KeyCode::Char('c') if self.git.tab == GitTab::Changes => {
                self.git.commit_editing = true;
            }
            KeyCode::Char('x') if self.git.tab == GitTab::Changes => {
                self.git.discard_selected();
            }
            KeyCode::Char('s') => {
                if let Some(msg) = self.git.stash_push() {
                    self.push_toast(
                        "termos Git",
                        msg,
                        Some(self.active_ws),
                        Some(AppId::BuiltIn(BuiltInApp::Git)),
                    );
                }
            }
            KeyCode::Enter => match self.git.tab {
                GitTab::Changes => {
                    self.git.toggle_stage_selected();
                }
                GitTab::Branches => {
                    if let Some(msg) = self.git.checkout_selected_branch() {
                        self.push_toast(
                            "termos Git",
                            msg,
                            Some(self.active_ws),
                            Some(AppId::BuiltIn(BuiltInApp::Git)),
                        );
                    }
                }
                GitTab::Stash => {
                    if let Some(msg) = self.git.stash_pop_selected() {
                        self.push_toast(
                            "termos Git",
                            msg,
                            Some(self.active_ws),
                            Some(AppId::BuiltIn(BuiltInApp::Git)),
                        );
                    }
                }
                GitTab::Graph => self.git.scroll_diff(6),
            },
            KeyCode::Char('r') => {
                let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                self.git.refresh(&cwd);
                self.git.status_notice = Some(("Synced repository".to_string(), false));
            }
            KeyCode::Char('P') => {
                if let Some(msg) = self.git.git_push() {
                    self.push_toast("termos Git", msg, Some(self.active_ws), Some(AppId::BuiltIn(BuiltInApp::Git)));
                }
            }
            KeyCode::Char('p') => {
                if let Some(msg) = self.git.git_pull() {
                    self.push_toast("termos Git", msg, Some(self.active_ws), Some(AppId::BuiltIn(BuiltInApp::Git)));
                }
            }
            _ => {}
        }
    }

    fn handle_git_mouse(&mut self, kind: MouseEventKind, col: u16, row: u16) {
        match kind {
            MouseEventKind::Down(MouseButton::Left) => {
                for (r, tab) in self.hits.git_tabs.clone() {
                    if rect_contains(r, col, row) {
                        self.git.set_tab(tab);
                        return;
                    }
                }
                for (r, action) in self.hits.git_action_btns.clone() {
                    if rect_contains(r, col, row) {
                        let res = match action {
                            "stage_all" => self.git.stage_all(),
                            "push" => self.git.git_push(),
                            "pull" => self.git.git_pull(),
                            "commit" => self.git.commit_staged(),
                            "stash_push" => self.git.stash_push(),
                            "refresh" => {
                                let cwd = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                                self.git.refresh(&cwd);
                                Some("Synced repository".to_string())
                            }
                            _ => None,
                        };
                        if let Some(msg) = res {
                            self.push_toast(
                                "termos Git",
                                msg,
                                Some(self.active_ws),
                                Some(AppId::BuiltIn(BuiltInApp::Git)),
                            );
                        }
                        return;
                    }
                }
                if let Some(box_rect) = self.hits.git_commit_box {
                    if rect_contains(box_rect, col, row) {
                        self.git.commit_editing = true;
                        return;
                    }
                }
                self.git.commit_editing = false;

                for (r, idx) in self.hits.git_stage_btns.clone() {
                    if rect_contains(r, col, row) {
                        self.git.selected_file = idx;
                        self.git.toggle_stage_selected();
                        return;
                    }
                }
                for (r, idx) in self.hits.git_list_rows.clone() {
                    if rect_contains(r, col, row) {
                        match self.git.tab {
                            GitTab::Changes => { self.git.pending_discard = None; self.git.selected_file = idx; }
                            GitTab::Graph => self.git.selected_commit = idx,
                            GitTab::Branches => self.git.selected_branch = idx,
                            GitTab::Stash => self.git.selected_stash = idx,
                        }
                        self.git.load_active_diff();
                        return;
                    }
                }
            }
            MouseEventKind::ScrollDown => {
                if self
                    .hits
                    .git_diff_area
                    .is_some_and(|r| rect_contains(r, col, row))
                {
                    self.git.scroll_diff(3);
                } else {
                    self.git.move_selection(1);
                }
            }
            MouseEventKind::ScrollUp => {
                if self
                    .hits
                    .git_diff_area
                    .is_some_and(|r| rect_contains(r, col, row))
                {
                    self.git.scroll_diff(-3);
                } else {
                    self.git.move_selection(-1);
                }
            }
            _ => {}
        }
    }

    fn handle_launcher_key(&mut self, key: KeyEvent) {
        let entries = self.filtered_launcher_entries();
        let cols = self.launcher_cols.max(1);
        match key.code {
            KeyCode::Esc => {
                self.launcher_open = false;
                self.launcher_query.clear();
            }
            KeyCode::Left => {
                self.launcher_selected = self.launcher_selected.saturating_sub(1);
            }
            KeyCode::Right if !entries.is_empty() => {
                self.launcher_selected = (self.launcher_selected + 1).min(entries.len() - 1);
            }
            KeyCode::Up => {
                self.launcher_selected = self.launcher_selected.saturating_sub(cols);
            }
            KeyCode::Down if !entries.is_empty() => {
                self.launcher_selected = (self.launcher_selected + cols).min(entries.len() - 1);
            }
            KeyCode::Tab => {
                if let Some(&entry) = entries.get(self.launcher_selected) {
                    self.toggle_launcher_entry_pin(entry);
                }
            }
            KeyCode::Enter => {
                if let Some(&entry) = entries.get(self.launcher_selected) {
                    self.launch_launcher_entry(entry);
                }
            }
            KeyCode::Backspace => {
                self.launcher_query.pop();
                self.launcher_selected = 0;
            }
            KeyCode::Char(c)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT)
                    && !c.is_control()
                    && self.launcher_query.chars().count() < 128 =>
            {
                self.launcher_query.push(c);
                self.launcher_selected = 0;
            }
            _ => {}
        }
    }

    fn handle_monitor_key(&mut self, key: KeyEvent) {
        if self.monitor_search_active {
            match key.code {
                KeyCode::Esc | KeyCode::Enter => self.monitor_search_active = false,
                KeyCode::Backspace => {
                    self.monitor_query.pop();
                    self.proc_selected = 0;
                    self.pending_kill_pid = None;
                }
                KeyCode::Char(c)
                    if !key.modifiers.contains(KeyModifiers::CONTROL)
                        && !key.modifiers.contains(KeyModifiers::ALT)
                        && !c.is_control()
                        && self.monitor_query.chars().count() < 128 =>
                {
                    self.monitor_query.push(c);
                    self.proc_selected = 0;
                    self.pending_kill_pid = None;
                }
                _ => {}
            }
            return;
        }
        match key.code {
            KeyCode::Char('1') => {
                self.monitor_tab = 0;
                self.pending_kill_pid = None;
            }
            KeyCode::Char('2') => {
                self.monitor_tab = 1;
                self.pending_kill_pid = None;
            }
            KeyCode::Char('/') => {
                self.monitor_tab = 0;
                self.monitor_search_active = true;
                self.pending_kill_pid = None;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.pending_kill_pid = None;
                if self.monitor_tab == 0 {
                    let len = self.filtered_process_pids().len();
                    if len > 0 {
                        self.proc_selected = self.proc_selected.min(len - 1).saturating_sub(1);
                    } else {
                        self.proc_selected = 0;
                    }
                } else if !self.telemetry.ports.is_empty() {
                    self.port_selected = self
                        .port_selected
                        .min(self.telemetry.ports.len() - 1)
                        .saturating_sub(1);
                } else {
                    self.port_selected = 0;
                }
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.pending_kill_pid = None;
                if self.monitor_tab == 0 {
                    let len = self.filtered_process_pids().len();
                    if len > 0 {
                        self.proc_selected = (self.proc_selected + 1).min(len - 1);
                    }
                } else if self.monitor_tab == 1 && !self.telemetry.ports.is_empty() {
                    self.port_selected =
                        (self.port_selected + 1).min(self.telemetry.ports.len() - 1);
                }
            }
            KeyCode::Char('x') => {
                let target_pid = if self.monitor_tab == 0 {
                    let pids = self.filtered_process_pids();
                    if !pids.is_empty() {
                        self.proc_selected = self.proc_selected.min(pids.len() - 1);
                    }
                    pids.get(self.proc_selected).copied()
                } else {
                    if !self.telemetry.ports.is_empty() {
                        self.port_selected = self.port_selected.min(self.telemetry.ports.len() - 1);
                    }
                    self.telemetry.ports.get(self.port_selected).and_then(|p| p.pid)
                };
                if let Some(pid) = target_pid {
                    self.request_kill_pid(pid);
                }
            }
            _ => {}
        }
    }

    pub fn ensure_term_tab(&mut self) {
        if self.term_tabs.is_empty() && !self.term_spawn_failed {
            self.new_terminal_tab();
        }
    }

    fn notes_write_blocked(&mut self) -> bool {
        if let Some(reason) = self.notes_save_protected.clone() {
            self.push_toast(
                "Notes Read-Only",
                reason,
                Some(self.active_ws),
                Some(AppId::BuiltIn(BuiltInApp::Notes)),
            );
            return true;
        }
        false
    }

    fn append_notes_text(&mut self, text: &str) {
        if self.notes_write_blocked() {
            return;
        }
        const MAX_NOTE_LINES: usize = 5_000;
        const MAX_NOTE_BYTES: usize = 512 * 1024;
        let mut total_bytes: usize = self.notes_lines.iter().map(|l| l.len() + 1).sum();
        for (i, raw_part) in text.replace('\r', "").split('\n').enumerate() {
            let part = crate::notifications::sanitize_terminal_line(raw_part);
            if total_bytes.saturating_add(part.len()) > MAX_NOTE_BYTES {
                break;
            }
            if i == 0 {
                if let Some(last) = self.notes_lines.last_mut() {
                    last.push_str(&part);
                } else {
                    self.notes_lines.push(part.clone());
                }
            } else {
                if self.notes_lines.len() >= MAX_NOTE_LINES {
                    break;
                }
                self.notes_lines.push(part.clone());
            }
            total_bytes = total_bytes.saturating_add(part.len() + 1);
        }
        if save_notes(&self.notes_path, &self.notes_lines).is_ok() {
            self.notes_dirty = false;
            self.notes_saved_flash = 8;
        } else {
            self.notes_dirty = true;
            self.push_toast(
                "Notes Save Error",
                "Could not write note to disk",
                Some(self.active_ws),
                Some(AppId::BuiltIn(BuiltInApp::Notes)),
            );
        }
    }

    fn filtered_process_pids(&self) -> Vec<u32> {
        let q = self.monitor_query.trim().to_ascii_lowercase();
        self.telemetry
            .processes
            .iter()
            .filter(|p| {
                q.is_empty()
                    || p.name.to_ascii_lowercase().contains(&q)
                    || p.pid.to_string().contains(&q)
            })
            .map(|p| p.pid)
            .collect()
    }

    fn request_kill_pid(&mut self, pid: u32) {
        let armed = self.pending_kill_pid.and_then(|(p, st, at)| {
            if p == pid && at.elapsed() < std::time::Duration::from_secs(10) {
                Some(st)
            } else {
                None
            }
        });
        if let Some(expected_st) = armed {
            self.pending_kill_pid = None;
            let msg = match SysTelemetry::kill_pid(pid, expected_st) {
                Ok(ok) => ok,
                Err(e) => e,
            };
            self.push_toast(
                "Mission Control",
                msg,
                Some(self.active_ws),
                Some(AppId::BuiltIn(BuiltInApp::Monitor)),
            );
        } else if let Some(st) = SysTelemetry::process_starttime(pid) {
            self.pending_kill_pid = Some((pid, st, std::time::Instant::now()));
            self.push_toast(
                format!("Confirm Kill PID {pid}"),
                "Press x or click Kill again to send SIGTERM",
                Some(self.active_ws),
                Some(AppId::BuiltIn(BuiltInApp::Monitor)),
            );
        } else {
            self.push_toast(
                "Mission Control",
                format!("Process {pid} no longer exists or is unreadable"),
                Some(self.active_ws),
                Some(AppId::BuiltIn(BuiltInApp::Monitor)),
            );
        }
    }

    pub fn new_terminal_tab(&mut self) {
        const MAX_TERM_TABS: usize = 16;
        if self.term_tabs.len() >= MAX_TERM_TABS {
            self.push_toast(
                "Terminal",
                format!("Maximum {MAX_TERM_TABS} terminal tabs reached"),
                Some(self.active_ws),
                Some(AppId::BuiltIn(BuiltInApp::Terminal)),
            );
            return;
        }
        let num = self.next_term_tab_id;
        match PtyTerminal::spawn_with_scrollback(&self.shell_path, &[], &[], 90, 26, None, 1_000) {
            Ok(pty) => {
                self.term_spawn_failed = false;
                self.next_term_tab_id += 1;
                self.term_tabs.push(TerminalTab {
                    title: format!("Tab {num}"),
                    primary: pty,
                    split: None,
                    focus_split: false,
                });
                self.active_term_tab = self.term_tabs.len() - 1;
            }
            Err(e) => {
                self.term_spawn_failed = true;
                self.push_toast(
                    "Terminal Spawn Failed",
                    e.to_string(),
                    Some(self.active_ws),
                    Some(AppId::BuiltIn(BuiltInApp::Terminal)),
                );
            }
        }
    }

    pub fn close_terminal_tab(&mut self, idx: usize) {
        if self.term_tabs.len() <= 1 || idx >= self.term_tabs.len() {
            return;
        }
        self.term_tabs.remove(idx);
        if idx < self.active_term_tab {
            self.active_term_tab = self.active_term_tab.saturating_sub(1);
        } else if self.active_term_tab >= self.term_tabs.len() {
            self.active_term_tab = self.term_tabs.len() - 1;
        }
    }

    pub fn toggle_terminal_split(&mut self) {
        self.ensure_term_tab();
        let shell = self.shell_path.clone();
        let can_split = self.term_body_width >= 30;
        if let Some(tab) = self.term_tabs.get_mut(self.active_term_tab) {
            if tab.split.is_some() {
                tab.split = None;
                tab.focus_split = false;
            } else if can_split {
                if let Ok(pty) = PtyTerminal::spawn_with_scrollback(&shell, &[], &[], 60, 26, None, 1_000) {
                    tab.split = Some(pty);
                    tab.focus_split = true;
                }
            }
        }
    }

    pub fn active_term_pty_mut(&mut self) -> Option<&mut PtyTerminal> {
        self.ensure_term_tab();
        let tab = self.term_tabs.get_mut(self.active_term_tab)?;
        if tab.focus_split && self.term_body_width >= 30 {
            if let Some(ref mut sp) = tab.split {
                return Some(sp);
            }
        }
        Some(&mut tab.primary)
    }

    fn update_terminal_search_matches(&mut self) {
        let query = self.term_search_query.clone();
        let matches = self
            .active_term_pty_mut()
            .map(|p| p.find_in_scrollback(&query))
            .unwrap_or_default();
        self.term_search_matches = matches;
        self.term_search_idx = 0;
        if let Some(&offset) = self.term_search_matches.first()
            && let Some(pty) = self.active_term_pty_mut()
        {
            pty.set_scrollback(offset);
        }
    }

    fn copy_text_to_clipboard(&mut self, text: String) {
        let trimmed = text.trim_end();
        if trimmed.is_empty() {
            return;
        }
        let clean = trimmed.to_string();
        self.clipboard_history.retain(|x| x != &clean);
        self.clipboard_history.insert(0, clean.clone());
        self.clipboard_history.truncate(20);
        copy_to_system_clipboard(&clean);
        let preview: String = clean.lines().next().unwrap_or("").chars().take(48).collect();
        self.push_toast(
            "Copied to Clipboard",
            preview,
            Some(self.active_ws),
            Some(AppId::BuiltIn(BuiltInApp::Terminal)),
        );
    }

    fn handle_terminal_key(&mut self, key: KeyEvent) {
        if self.term_search_open {
            match key.code {
                KeyCode::Esc => {
                    self.term_search_open = false;
                    self.term_search_query.clear();
                    self.term_search_matches.clear();
                    self.term_search_idx = 0;
                }
                KeyCode::Enter | KeyCode::Down => {
                    if !self.term_search_matches.is_empty() {
                        if key.modifiers.contains(KeyModifiers::SHIFT) {
                            self.term_search_idx = if self.term_search_idx == 0 {
                                self.term_search_matches.len() - 1
                            } else {
                                self.term_search_idx - 1
                            };
                        } else {
                            self.term_search_idx =
                                (self.term_search_idx + 1) % self.term_search_matches.len();
                        }
                        let offset = self.term_search_matches[self.term_search_idx];
                        if let Some(pty) = self.active_term_pty_mut() {
                            pty.set_scrollback(offset);
                        }
                    }
                }
                KeyCode::Up => {
                    if !self.term_search_matches.is_empty() {
                        self.term_search_idx = if self.term_search_idx == 0 {
                            self.term_search_matches.len() - 1
                        } else {
                            self.term_search_idx - 1
                        };
                        let offset = self.term_search_matches[self.term_search_idx];
                        if let Some(pty) = self.active_term_pty_mut() {
                            pty.set_scrollback(offset);
                        }
                    }
                }
                KeyCode::Backspace => {
                    self.term_search_query.pop();
                    self.update_terminal_search_matches();
                }
                KeyCode::Char(c)
                    if !key.modifiers.contains(KeyModifiers::CONTROL)
                        && !key.modifiers.contains(KeyModifiers::ALT)
                        && !c.is_control()
                        && self.term_search_query.chars().count() < 128 =>
                {
                    self.term_search_query.push(c);
                    self.update_terminal_search_matches();
                }
                _ => {}
            }
            return;
        }

        if key.modifiers.contains(KeyModifiers::SHIFT)
            && !key.modifiers.contains(KeyModifiers::CONTROL)
            && !key.modifiers.contains(KeyModifiers::ALT)
        {
            match key.code {
                KeyCode::PageUp => {
                    if let Some(pty) = self.active_term_pty_mut() {
                        pty.scroll_up(10);
                    }
                    return;
                }
                KeyCode::PageDown => {
                    if let Some(pty) = self.active_term_pty_mut() {
                        pty.scroll_down(10);
                    }
                    return;
                }
                KeyCode::End => {
                    if let Some(pty) = self.active_term_pty_mut() {
                        pty.reset_scrollback();
                    }
                    return;
                }
                _ => {}
            }
        }

        if key.modifiers.contains(KeyModifiers::CONTROL)
            && key.modifiers.contains(KeyModifiers::SHIFT)
        {
            match key.code {
                KeyCode::Char('T' | 't') => {
                    self.new_terminal_tab();
                    return;
                }
                KeyCode::Char('B' | 'b') => {
                    self.toggle_terminal_split();
                    return;
                }
                KeyCode::Char('F' | 'f') => {
                    self.term_search_open = true;
                    self.term_search_query.clear();
                    self.term_search_matches.clear();
                    self.term_search_idx = 0;
                    return;
                }
                KeyCode::Char('C' | 'c') => {
                    let sel = self.term_selection.take();
                    self.term_selecting = false;
                    let copied = self.active_term_pty_mut().map(|p| {
                        if let Some((a, b)) = sel {
                            p.extract_text_range(a, b)
                        } else {
                            p.visible_text()
                        }
                    });
                    if let Some(text) = copied {
                        self.copy_text_to_clipboard(text);
                    }
                    return;
                }
                KeyCode::Left if self.term_tabs.len() > 1 => {
                    self.active_term_tab = if self.active_term_tab == 0 {
                        self.term_tabs.len() - 1
                    } else {
                        self.active_term_tab - 1
                    };
                    self.term_selection = None;
                    return;
                }
                KeyCode::Right if self.term_tabs.len() > 1 => {
                    self.active_term_tab = (self.active_term_tab + 1) % self.term_tabs.len();
                    self.term_selection = None;
                    return;
                }
                _ => {}
            }
        }
        self.term_selection = None;
        if let Some(pty) = self.active_term_pty_mut() {
            pty.reset_scrollback();
            forward_key_to_pty(pty, key);
        }
    }

    fn handle_settings_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('1') => self.apply_theme_preset(ThemePreset::Graphite),
            KeyCode::Char('2') => self.apply_theme_preset(ThemePreset::Nord),
            KeyCode::Char('3') => self.apply_theme_preset(ThemePreset::Gruvbox),
            KeyCode::Char('4') => self.apply_theme_preset(ThemePreset::Ink),
            _ => {}
        }
    }

    pub fn apply_theme_preset(&mut self, preset: ThemePreset) {
        theme::set_preset(preset);
        self.config.theme.name = preset.slug().to_string();
        let saved = if self.config_save_protected {
            false
        } else if let Ok(p) = config_path() {
            save_config(&p, &self.config).is_ok()
        } else {
            false
        };
        self.push_toast(
            format!("Theme: {}", preset.name()),
            if saved {
                "Applied live & saved to config.toml"
            } else {
                "Applied live (config.toml not overwritten)"
            },
            Some(self.active_ws),
            Some(AppId::BuiltIn(BuiltInApp::Settings)),
        );
    }

    pub fn select_note(&mut self, idx: usize) {
        if let Some(note) = self.notes_files.get(idx).cloned() {
            if self.notes_dirty
                && self.notes_save_protected.is_none()
                && save_notes(&self.notes_path, &self.notes_lines).is_err()
            {
                self.push_toast(
                    "Notes Save Error",
                    "Could not save current note before switching",
                    Some(self.active_ws),
                    Some(AppId::BuiltIn(BuiltInApp::Notes)),
                );
                return;
            }
            self.active_note = idx;
            self.notes_path = note.path;
            match load_notes(&self.notes_path) {
                NoteLoadResult::Loaded(lines) => {
                    self.notes_lines = lines;
                    self.notes_save_protected = None;
                }
                NoteLoadResult::Protected { lines, reason } => {
                    self.notes_lines = lines;
                    self.notes_save_protected = Some(reason);
                }
            }
            self.notes_dirty = false;
            self.notes_saved_flash = 0;
            self.notes_scroll = None;
        }
    }

    pub fn create_new_note(&mut self) {
        const MAX_NOTES: usize = 256;
        if self.notes_files.len() >= MAX_NOTES {
            self.push_toast(
                "Notes",
                format!("Maximum {MAX_NOTES} notes reached"),
                Some(self.active_ws),
                Some(AppId::BuiltIn(BuiltInApp::Notes)),
            );
            return;
        }
        let root = data_dir();
        let dir = root.join("notes");
        if let Err(e) = crate::config::ensure_private_dir(&root, &dir) {
            self.push_toast(
                "Notes Error",
                format!("Cannot access notes directory: {e}"),
                Some(self.active_ws),
                Some(AppId::BuiltIn(BuiltInApp::Notes)),
            );
            return;
        }
        use std::io::Write;
        #[cfg(unix)]
        use std::os::unix::fs::OpenOptionsExt;
        let start = self.notes_files.len() + 1;
        let mut created = None;
        for num in start..=(start + 10_000) {
            let name = format!("note-{num}.md");
            let path = dir.join(&name);
            let mut opts = fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            opts.mode(0o600);
            match opts.open(&path) {
                Ok(mut f) => {
                    let starter = format!("# Note {num}\n\n- [ ] Capture your first idea\n");
                    if f.write_all(starter.as_bytes()).and_then(|_| f.sync_all()).is_err() {
                        let _ = fs::remove_file(&path);
                        self.push_toast(
                            "Notes Error",
                            format!("Failed to write {name}"),
                            Some(self.active_ws),
                            Some(AppId::BuiltIn(BuiltInApp::Notes)),
                        );
                        return;
                    }
                    created = Some((name, path));
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    self.push_toast(
                        "Notes Error",
                        format!("Failed to create {name}: {e}"),
                        Some(self.active_ws),
                        Some(AppId::BuiltIn(BuiltInApp::Notes)),
                    );
                    return;
                }
            }
        }
        let Some((name, path)) = created else {
            self.push_toast(
                "Notes Error",
                "Could not allocate a unique note filename",
                Some(self.active_ws),
                Some(AppId::BuiltIn(BuiltInApp::Notes)),
            );
            return;
        };
        let new_idx = if let Some(pos) = self.notes_files.iter().position(|n| n.path == path) {
            pos
        } else {
            self.notes_files.push(NoteFile { name: name.clone(), path });
            self.notes_files.len() - 1
        };
        self.select_note(new_idx);
        self.push_toast(
            "Notes",
            format!("Created {name}"),
            Some(self.active_ws),
            Some(AppId::BuiltIn(BuiltInApp::Notes)),
        );
    }

    pub fn toggle_note_checkbox(&mut self, line_idx: usize) {
        if self.notes_write_blocked() {
            return;
        }
        if let Some(line) = self.notes_lines.get_mut(line_idx) {
            let indent_len = line.len() - line.trim_start().len();
            let indent = &line[..indent_len];
            let trimmed = &line[indent_len..];
            if let Some(rest) = trimmed.strip_prefix("- [ ] ") {
                *line = format!("{indent}- [x] {rest}");
            } else if trimmed == "- [ ]" {
                *line = format!("{indent}- [x]");
            } else if let Some(rest) = trimmed
                .strip_prefix("- [x] ")
                .or_else(|| trimmed.strip_prefix("- [X] "))
            {
                *line = format!("{indent}- [ ] {rest}");
            } else if trimmed == "- [x]" || trimmed == "- [X]" {
                *line = format!("{indent}- [ ]");
            }
            if save_notes(&self.notes_path, &self.notes_lines).is_ok() {
                self.notes_dirty = false;
                self.notes_saved_flash = 8;
            } else {
                self.notes_dirty = true;
                self.push_toast(
                    "Notes Save Error",
                    "Could not write note to disk",
                    Some(self.active_ws),
                    Some(AppId::BuiltIn(BuiltInApp::Notes)),
                );
            }
        }
    }

    fn handle_store_key(&mut self, key: KeyEvent) {
        if self.store_console_focused {
            if key.code == KeyCode::Esc {
                self.store_console_focused = false;
                return;
            }
            if let Some(pty) = &mut self.store_console_pty {
                forward_key_to_pty(pty, key);
            }
            return;
        }
        if self.store_search_active {
            match key.code {
                KeyCode::Esc | KeyCode::Enter => self.store_search_active = false,
                KeyCode::Backspace => {
                    self.store_query.pop();
                    self.store_selected = 0;
                    self.pending_store_install = None;
                }
                KeyCode::Char(c)
                    if !key.modifiers.contains(KeyModifiers::CONTROL)
                        && !key.modifiers.contains(KeyModifiers::ALT)
                        && !c.is_control()
                        && self.store_query.chars().count() < 128 =>
                {
                    self.store_query.push(c);
                    self.store_selected = 0;
                    self.pending_store_install = None;
                }
                _ => {}
            }
            return;
        }

        let cat = STORE_CATEGORIES
            .get(self.store_category)
            .copied()
            .unwrap_or("All");
        let indices = filtered_store_indices(cat, &self.store_query);
        match key.code {
            KeyCode::Tab => {
                if self
                    .store_console_pty
                    .as_mut()
                    .is_some_and(|p| !p.has_exited())
                {
                    self.store_console_focused = true;
                }
            }
            KeyCode::Char('/') => {
                self.store_search_active = true;
                self.pending_store_install = None;
            }
            KeyCode::Esc => {
                self.pending_store_install = None;
                if self.store_console_pty.is_some() {
                    self.store_console_pty = None;
                    self.store_console_focused = false;
                    self.store_installing = None;
                }
            }
            KeyCode::Left => {
                self.store_category = self.store_category.saturating_sub(1);
                self.store_selected = 0;
                self.pending_store_install = None;
            }
            KeyCode::Right => {
                self.store_category =
                    (self.store_category + 1).min(STORE_CATEGORIES.len().saturating_sub(1));
                self.store_selected = 0;
                self.pending_store_install = None;
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.store_selected = self.store_selected.saturating_sub(1);
                self.pending_store_install = None;
            }
            KeyCode::Down | KeyCode::Char('j') if !indices.is_empty() => {
                self.store_selected = (self.store_selected + 1).min(indices.len() - 1);
                self.pending_store_install = None;
            }
            KeyCode::Char('p' | 'P') => {
                if let Some(&catalog_idx) = indices.get(self.store_selected) {
                    let entry = &STORE_CATALOG[catalog_idx];
                    if entry.is_installed() && matches!(entry.kind, EntryKind::TuiApp) {
                        self.trigger_store_action(catalog_idx);
                    }
                }
            }
            KeyCode::Char('r' | 'R') => {
                if let Some(&catalog_idx) = indices.get(self.store_selected) {
                    self.trigger_store_update(catalog_idx);
                }
            }
            KeyCode::Char('u' | 'U' | 'x') => {
                if let Some(&catalog_idx) = indices.get(self.store_selected) {
                    self.trigger_store_uninstall(catalog_idx);
                }
            }
            KeyCode::Enter => {
                if let Some(&catalog_idx) = indices.get(self.store_selected) {
                    if STORE_CATALOG[catalog_idx].is_installed() {
                        self.open_store_app(catalog_idx);
                    } else {
                        self.trigger_store_action(catalog_idx);
                    }
                }
            }
            _ => {}
        }
    }

    fn handle_notes_key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Char('n') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.create_new_note();
            return;
        }
        match key.code {
            KeyCode::Up => {
                let vis = self.hits.notes_editor_area.map(|r| r.height as usize).unwrap_or(10);
                let max_s = self.notes_lines.len().saturating_sub(vis);
                let cur = self.notes_scroll.unwrap_or(max_s);
                self.notes_scroll = Some(cur.saturating_sub(1));
                return;
            }
            KeyCode::Down => {
                let vis = self.hits.notes_editor_area.map(|r| r.height as usize).unwrap_or(10);
                let max_s = self.notes_lines.len().saturating_sub(vis);
                let cur = self.notes_scroll.unwrap_or(max_s).saturating_add(1);
                self.notes_scroll = if cur >= max_s { None } else { Some(cur) };
                return;
            }
            KeyCode::PageUp => {
                let vis = self.hits.notes_editor_area.map(|r| r.height as usize).unwrap_or(10).max(1);
                let max_s = self.notes_lines.len().saturating_sub(vis);
                let cur = self.notes_scroll.unwrap_or(max_s);
                self.notes_scroll = Some(cur.saturating_sub(vis));
                return;
            }
            KeyCode::PageDown => {
                let vis = self.hits.notes_editor_area.map(|r| r.height as usize).unwrap_or(10).max(1);
                let max_s = self.notes_lines.len().saturating_sub(vis);
                let cur = self.notes_scroll.unwrap_or(max_s).saturating_add(vis);
                self.notes_scroll = if cur >= max_s { None } else { Some(cur) };
                return;
            }
            _ => {}
        }
        if self.notes_write_blocked() {
            return;
        }
        const MAX_NOTE_BYTES: usize = 512 * 1024;
        let total_bytes: usize = self.notes_lines.iter().map(|l| l.len() + 1).sum();
        let mut changed = false;
        match key.code {
            KeyCode::Char('t') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                if self.notes_lines.len() < 5_000 && total_bytes.saturating_add(7) <= MAX_NOTE_BYTES
                {
                    self.notes_lines.push("- [ ] ".to_string());
                    changed = true;
                }
            }
            KeyCode::Enter => {
                if self.notes_lines.len() < 5_000 && total_bytes.saturating_add(1) <= MAX_NOTE_BYTES
                {
                    self.notes_lines.push(String::new());
                    changed = true;
                }
            }
            KeyCode::Backspace => {
                if let Some(last) = self.notes_lines.last_mut() {
                    if last.pop().is_some() {
                        changed = true;
                    } else if self.notes_lines.len() > 1 {
                        self.notes_lines.pop();
                        changed = true;
                    }
                }
            }
            KeyCode::Char(c)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT)
                    && !c.is_control()
                    && total_bytes.saturating_add(c.len_utf8()) <= MAX_NOTE_BYTES =>
            {
                let clean = crate::notifications::sanitize_terminal_line(&c.to_string());
                if !clean.is_empty() {
                    if let Some(last) = self.notes_lines.last_mut() {
                        last.push_str(&clean);
                    } else {
                        self.notes_lines.push(clean);
                    }
                    changed = true;
                }
            }
            _ => {}
        }
        if changed {
            self.notes_scroll = None;
            if save_notes(&self.notes_path, &self.notes_lines).is_ok() {
                self.notes_dirty = false;
                self.notes_saved_flash = 6;
            } else {
                self.notes_dirty = true;
                self.push_toast(
                    "Notes Save Error",
                    "Could not write note to disk",
                    Some(self.active_ws),
                    Some(AppId::BuiltIn(BuiltInApp::Notes)),
                );
            }
        }
    }

    pub fn handle_mouse(&mut self, mouse: MouseEvent) {
        let col = mouse.column;
        let row = mouse.row;

        match mouse.kind {
            MouseEventKind::Drag(MouseButton::Left) => {
                if let Some(mode) = self.drag {
                    let desk = self.hits.desktop_area;
                    self.apply_drag(mode, col, row, desk);
                    return;
                }
            }
            MouseEventKind::Up(MouseButton::Left) if self.drag.is_some() => {
                let finished = self.drag.take();
                if let Some(DragMode::Move { id, .. }) = finished {
                    let desk = self.hits.desktop_area;
                    if let Some(zone) = detect_edge_snap_zone(col, row, desk) {
                        self.snap_window_to_zone(id, zone);
                    }
                }
                return;
            }
            MouseEventKind::Down(MouseButton::Left) => {
                self.drag = None;
            }
            _ => {}
        }

        let modal = self.active_modal();
        if modal == Some(InputModal::QuickTray) {
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                if let Some(delta) = hit_find(&self.hits.quick_tray_vol_btns, col, row) {
                    crate::sysinfo::adjust_audio_volume(delta);
                    self.audio_volume = crate::sysinfo::read_audio_volume();
                    return;
                }
                if let Some(preset) = hit_find(&self.hits.quick_tray_theme_btns, col, row) {
                    self.apply_theme_preset(preset);
                    return;
                }
                if let Some(slug) = hit_find(&self.hits.quick_tray_wp_btns, col, row) {
                    self.wallpaper = WallpaperKind::from_spec(slug, &self.custom_wallpapers);
                    self.config.general.wallpaper = slug.to_string();
                    if !self.config_save_protected
                        && let Ok(p) = config_path()
                    {
                        let _ = save_config(&p, &self.config);
                    }
                    return;
                }
                if let Some(fps) = hit_find(&self.hits.quick_tray_fps_btns, col, row) {
                    self.set_wallpaper_fps(fps);
                    return;
                }
                if let Some(act) = hit_find(&self.hits.quick_tray_action_btns, col, row) {
                    self.quick_tray_open = false;
                    match act {
                        "palette" => {
                            self.palette_open = true;
                            self.palette_query.clear();
                            self.palette_selected = 0;
                        }
                        "settings" => self.open_app(AppId::BuiltIn(BuiltInApp::Settings)),
                        _ => {}
                    }
                    return;
                }
                if self.hits.quick_tray_modal.is_some_and(|m| !rect_contains(m, col, row)) {
                    self.quick_tray_open = false;
                }
            }
            return;
        }
        if modal == Some(InputModal::Palette) {
            match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    for (r, cmd_idx) in self.hits.palette_rows.clone() {
                        if rect_contains(r, col, row) {
                            self.execute_palette_command(cmd_idx);
                            return;
                        }
                    }
                    if self.hits.palette_modal.is_some_and(|m| !rect_contains(m, col, row)) {
                        self.palette_open = false;
                        self.palette_query.clear();
                    }
                }
                MouseEventKind::ScrollDown => {
                    let len = self.filtered_palette_commands().len();
                    if len > 0 {
                        self.palette_selected = (self.palette_selected + 1).min(len - 1);
                    }
                }
                MouseEventKind::ScrollUp => {
                    self.palette_selected = self.palette_selected.saturating_sub(1);
                }
                _ => {}
            }
            return;
        }
        if modal == Some(InputModal::Help) {
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                self.help_open = false;
            }
            return;
        }
        if modal == Some(InputModal::AddApp) {
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left))
                && self.hits.add_app_modal.is_some_and(|m| !rect_contains(m, col, row))
            {
                self.add_app_open = false;
            }
            return;
        }
        if modal == Some(InputModal::Project) {
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                for (r, orig_idx) in self.hits.project_rows.clone() {
                    if rect_contains(r, col, row) {
                        if let Some(p) = self.project_candidates.get(orig_idx).cloned() {
                            self.switch_project_dir(p);
                        }
                        return;
                    }
                }
                if self.hits.project_modal.is_some_and(|m| !rect_contains(m, col, row)) {
                    self.project_open = false;
                }
            }
            return;
        }
        if modal == Some(InputModal::Clipboard) {
            match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    let rows = self.hits.clipboard_rows.clone();
                    for (rect, idx) in rows {
                        if rect_contains(rect, col, row) {
                            self.paste_clipboard_item(idx);
                            return;
                        }
                    }
                    if !self
                        .hits
                        .clipboard_modal
                        .is_some_and(|m| rect_contains(m, col, row))
                    {
                        self.clipboard_open = false;
                    }
                }
                MouseEventKind::ScrollDown if !self.clipboard_history.is_empty() => {
                    self.clipboard_selected =
                        (self.clipboard_selected + 1).min(self.clipboard_history.len() - 1);
                }
                MouseEventKind::ScrollUp => {
                    self.clipboard_selected = self.clipboard_selected.saturating_sub(1);
                }
                _ => {}
            }
            return;
        }

        if modal == Some(InputModal::Launcher) {
            match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    let pins = self.hits.launcher_pin_btns.clone();
                    for (rect, entry) in pins {
                        if rect_contains(rect, col, row) {
                            self.toggle_launcher_entry_pin(entry);
                            return;
                        }
                    }
                    let cards = self.hits.launcher_rows.clone();
                    for (rect, entry) in cards {
                        if rect_contains(rect, col, row) {
                            self.launch_launcher_entry(entry);
                            return;
                        }
                    }
                    if !self
                        .hits
                        .launcher_modal
                        .is_some_and(|m| rect_contains(m, col, row))
                    {
                        self.launcher_open = false;
                        self.launcher_query.clear();
                    }
                }
                MouseEventKind::ScrollDown => {
                    let len = self.filtered_launcher_entries().len();
                    let cols = self.launcher_cols.max(1);
                    if len > 0 {
                        self.launcher_selected = (self.launcher_selected + cols).min(len - 1);
                    }
                }
                MouseEventKind::ScrollUp => {
                    let cols = self.launcher_cols.max(1);
                    self.launcher_selected = self.launcher_selected.saturating_sub(cols);
                }
                _ => {}
            }
            return;
        }

        if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
            // 0. Clickable notification toasts
            let toast_hits = self.hits.toasts.clone();
            for (rect, toast_id) in toast_hits {
                if rect_contains(rect, col, row) {
                    if let Some(pos) = self.toasts.iter().position(|t| t.id == toast_id) {
                        let t = self.toasts.remove(pos);
                        if let Some(tag) = t.update_tag {
                            self.push_toast("Updating...", tag.clone(), None, None);
                            crate::notifications::spawn_self_update(tag);
                            return;
                        }
                        if let Some(ws) = t.target_ws {
                            self.active_ws = ws.min(WORKSPACE_COUNT - 1);
                            self.drag = None;
                            self.pending_kill_pid = None;
                        }
                        if let Some(app_id) = t.target_app {
                            self.open_app(app_id);
                        }
                        return;
                    }
                }
            }
            // 1. Top-left workspaces 1..4
            for &(rect, ws_idx) in &self.hits.ws_tabs {
                if rect_contains(rect, col, row) {
                    self.active_ws = ws_idx;
                    self.drag = None;
                    self.pending_kill_pid = None;
                    return;
                }
            }
            // 2. Top-right wallpaper switcher pill
            if let Some(rect) = self.hits.wallpaper_btn {
                if rect_contains(rect, col, row) {
                    self.wallpaper = self.wallpaper.next(&self.custom_wallpapers);
                    return;
                }
            }
            if let Some(rect) = self.hits.quick_tray_btn {
                if rect_contains(rect, col, row) {
                    self.toggle_quick_tray();
                    return;
                }
            }
            if let Some(rect) = self.hits.quit_btn {
                if rect_contains(rect, col, row) {
                    save_session(self);
                    self.should_quit = true;
                    return;
                }
            }
            // 3. Bottom-middle dock apps
            for &(rect, id) in &self.hits.dock_apps {
                if rect_contains(rect, col, row) {
                    let already_focused = self.current_ws().focused == Some(id)
                        && self
                            .current_ws()
                            .windows
                            .iter()
                            .any(|w| w.id == id && !w.minimized);
                    if already_focused {
                        self.current_ws_mut().toggle_minimize(id);
                    } else {
                        self.open_app(id);
                    }
                    return;
                }
            }
            // 4. Dock Apps launcher button
            if let Some(rect) = self.hits.dock_launcher {
                if rect_contains(rect, col, row) {
                    self.launcher_open = true;
                    self.launcher_query.clear();
                    self.launcher_selected = 0;
                    return;
                }
            }
        }

        let hits = self.hits.windows.clone();
        for wh in hits.into_iter().rev() {
            let Some(id) = wh.id else { continue };
            if !rect_contains(wh.rect, col, row) {
                continue;
            }

            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                if rect_contains(wh.close_btn, col, row) {
                    self.close_window(id);
                    return;
                }
                if rect_contains(wh.min_btn, col, row) {
                    self.current_ws_mut().toggle_minimize(id);
                    return;
                }
                if rect_contains(wh.max_btn, col, row) {
                    self.current_ws_mut().toggle_maximize(id);
                    return;
                }
                if id == AppId::BuiltIn(BuiltInApp::Code) {
                    if let Some(sw_r) = self.hits.code_switch_btn {
                        if rect_contains(sw_r, col, row) {
                            self.current_ws_mut().bring_to_front(id);
                            self.code_picker_open = !self.code_picker_open;
                            return;
                        }
                    }
                }

                self.current_ws_mut().bring_to_front(id);

                if rect_contains(wh.resize_handle, col, row) {
                    let (orig_w, orig_h) = self
                        .current_ws()
                        .windows
                        .iter()
                        .find(|w| w.id == id)
                        .and_then(|w| w.rect)
                        .map(|r| (r.width, r.height))
                        .unwrap_or((wh.rect.width, wh.rect.height));
                    self.drag = Some(DragMode::Resize {
                        id,
                        start_col: col,
                        start_row: row,
                        orig_w,
                        orig_h,
                    });
                    return;
                }

                if rect_contains(wh.titlebar_drag, col, row) {
                    self.drag = Some(DragMode::Move {
                        id,
                        offset_x: col.saturating_sub(wh.rect.x),
                        offset_y: row.saturating_sub(wh.rect.y),
                    });
                    return;
                }
            }

            if rect_contains(wh.inner, col, row) {
                let lx = col - wh.inner.x;
                let ly = row - wh.inner.y;
                match id {
                    AppId::BuiltIn(BuiltInApp::Monitor) => match mouse.kind {
                        MouseEventKind::Down(MouseButton::Left) => {
                            for (r, tab_idx) in self.hits.monitor_tabs.clone() {
                                if rect_contains(r, col, row) {
                                    self.monitor_tab = tab_idx;
                                    self.pending_kill_pid = None;
                                    return;
                                }
                            }
                            for (r, pid) in self.hits.monitor_kill_btns.clone() {
                                if rect_contains(r, col, row) {
                                    self.request_kill_pid(pid);
                                    return;
                                }
                            }
                            for &(r, idx) in &self.hits.monitor_rows {
                                if rect_contains(r, col, row) {
                                    self.pending_kill_pid = None;
                                    if self.monitor_tab == 0 {
                                        self.proc_selected = idx;
                                    } else {
                                        self.port_selected = idx;
                                    }
                                    break;
                                }
                            }
                        }
                        MouseEventKind::ScrollDown => {
                            self.pending_kill_pid = None;
                            if self.monitor_tab == 0 {
                                let len = self.filtered_process_pids().len();
                                if len > 0 {
                                    self.proc_selected = (self.proc_selected + 1).min(len - 1);
                                }
                            } else if self.monitor_tab == 1 && !self.telemetry.ports.is_empty() {
                                self.port_selected = (self.port_selected + 1)
                                    .min(self.telemetry.ports.len() - 1);
                            }
                        }
                        MouseEventKind::ScrollUp => {
                            self.pending_kill_pid = None;
                            if self.monitor_tab == 0 {
                                let len = self.filtered_process_pids().len();
                                if len > 0 {
                                    self.proc_selected =
                                        self.proc_selected.min(len - 1).saturating_sub(1);
                                } else {
                                    self.proc_selected = 0;
                                }
                            } else if !self.telemetry.ports.is_empty() {
                                self.port_selected = self
                                    .port_selected
                                    .min(self.telemetry.ports.len() - 1)
                                    .saturating_sub(1);
                            } else {
                                self.port_selected = 0;
                            }
                        }
                        _ => {}
                    },
                    AppId::BuiltIn(BuiltInApp::Store) => match mouse.kind {
                        MouseEventKind::Down(MouseButton::Left) => {
                            if let Some(close_r) = self.hits.store_console_close {
                                if rect_contains(close_r, col, row) {
                                    self.store_console_pty = None;
                                    self.store_console_focused = false;
                                    self.store_installing = None;
                                    return;
                                }
                            }
                            if let Some(c_r) = self.hits.store_console_area {
                                if rect_contains(c_r, col, row) {
                                    self.store_console_focused = self
                                        .store_console_pty
                                        .as_mut()
                                        .is_some_and(|p| !p.has_exited());
                                    self.store_search_active = false;
                                    return;
                                }
                            }
                            self.store_console_focused = false;
                            if let Some(sb) = self.hits.store_search_box {
                                if rect_contains(sb, col, row) {
                                    self.store_search_active = true;
                                    return;
                                }
                            }
                            self.store_search_active = false;
                            let cats = self.hits.store_category_tabs.clone();
                            for (r, c_idx) in cats {
                                if rect_contains(r, col, row) {
                                    self.store_category = c_idx;
                                    self.store_selected = 0;
                                    self.pending_store_install = None;
                                    return;
                                }
                            }
                            let opens = self.hits.store_open_btns.clone();
                            for (r, catalog_idx) in opens {
                                if rect_contains(r, col, row) {
                                    self.open_store_app(catalog_idx);
                                    return;
                                }
                            }
                            let uninsts = self.hits.store_uninstall_btns.clone();
                            for (r, catalog_idx) in uninsts {
                                if rect_contains(r, col, row) {
                                    self.trigger_store_uninstall(catalog_idx);
                                    return;
                                }
                            }
                            let btns = self.hits.store_action_btns.clone();
                            for (r, catalog_idx) in btns {
                                if rect_contains(r, col, row) {
                                    self.trigger_store_action(catalog_idx);
                                    return;
                                }
                            }
                            for &(r, vis_idx) in &self.hits.store_rows {
                                if rect_contains(r, col, row) {
                                    self.store_selected = vis_idx;
                                    self.pending_store_install = None;
                                    break;
                                }
                            }
                        }
                        MouseEventKind::ScrollDown => {
                            if self
                                .hits
                                .store_console_area
                                .is_some_and(|r| rect_contains(r, col, row))
                            {
                                return;
                            }
                            self.pending_store_install = None;
                            let cat = STORE_CATEGORIES
                                .get(self.store_category)
                                .copied()
                                .unwrap_or("All");
                            let len = filtered_store_indices(cat, &self.store_query).len();
                            if len > 0 {
                                self.store_selected = (self.store_selected + 1).min(len - 1);
                            }
                        }
                        MouseEventKind::ScrollUp => {
                            if self
                                .hits
                                .store_console_area
                                .is_some_and(|r| rect_contains(r, col, row))
                            {
                                return;
                            }
                            self.pending_store_install = None;
                            self.store_selected = self.store_selected.saturating_sub(1);
                        }
                        _ => {}
                    },
                    AppId::BuiltIn(BuiltInApp::Git) => {
                        self.handle_git_mouse(mouse.kind, col, row);
                    }
                    AppId::BuiltIn(BuiltInApp::Notes) => match mouse.kind {
                        MouseEventKind::Down(MouseButton::Left) => {
                            if let Some(nr) = self.hits.notes_new_btn {
                                if rect_contains(nr, col, row) {
                                    self.create_new_note();
                                    return;
                                }
                            }
                            for (r, idx) in self.hits.notes_sidebar_rows.clone() {
                                if rect_contains(r, col, row) {
                                    self.select_note(idx);
                                    return;
                                }
                            }
                            for (r, line_idx) in self.hits.notes_checkboxes.clone() {
                                if rect_contains(r, col, row) {
                                    self.toggle_note_checkbox(line_idx);
                                    return;
                                }
                            }
                        }
                        MouseEventKind::ScrollDown => {
                            if self
                                .hits
                                .notes_editor_area
                                .is_some_and(|r| rect_contains(r, col, row))
                            {
                                let vis = self.hits.notes_editor_area.map(|r| r.height as usize).unwrap_or(10);
                                let max_s = self.notes_lines.len().saturating_sub(vis);
                                let cur = self.notes_scroll.unwrap_or(max_s).saturating_add(3);
                                self.notes_scroll = if cur >= max_s { None } else { Some(cur) };
                            } else if !self.notes_files.is_empty() {
                                let next = (self.active_note + 1).min(self.notes_files.len() - 1);
                                if next != self.active_note {
                                    self.select_note(next);
                                }
                            }
                        }
                        MouseEventKind::ScrollUp => {
                            if self
                                .hits
                                .notes_editor_area
                                .is_some_and(|r| rect_contains(r, col, row))
                            {
                                let vis = self.hits.notes_editor_area.map(|r| r.height as usize).unwrap_or(10);
                                let max_s = self.notes_lines.len().saturating_sub(vis);
                                let cur = self.notes_scroll.unwrap_or(max_s);
                                self.notes_scroll = Some(cur.saturating_sub(3));
                            } else if !self.notes_files.is_empty() {
                                let prev = self.active_note.saturating_sub(1);
                                if prev != self.active_note {
                                    self.select_note(prev);
                                }
                            }
                        }
                        _ => {}
                    },
                    AppId::BuiltIn(BuiltInApp::Settings) => {
                        if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                            for (r, preset) in self.hits.settings_theme_btns.clone() {
                                if rect_contains(r, col, row) {
                                    self.apply_theme_preset(preset);
                                    return;
                                }
                            }
                            for (r, slug) in self.hits.settings_wp_btns.clone() {
                                if rect_contains(r, col, row) {
                                    self.wallpaper = WallpaperKind::from_spec(&slug, &self.custom_wallpapers);
                                    self.config.general.wallpaper = slug;
                                    if !self.config_save_protected {
                                        if let Ok(p) = config_path() {
                                            let _ = save_config(&p, &self.config);
                                        }
                                    }
                                    return;
                                }
                            }
                            for (r, fps) in self.hits.settings_fps_btns.clone() {
                                if rect_contains(r, col, row) {
                                    self.set_wallpaper_fps(fps);
                                    return;
                                }
                            }
                            for (r, bin) in self.hits.settings_editor_btns.clone() {
                                if rect_contains(r, col, row) {
                                    self.select_code_editor(bin);
                                    return;
                                }
                            }
                            for (r, action) in self.hits.settings_action_btns.clone() {
                                if rect_contains(r, col, row) {
                                    match action {
                                        "tile" => {
                                            self.drag = None;
                                            let desk = self.hits.desktop_area;
                                            self.current_ws_mut().auto_tile(desk);
                                        }
                                        "project" => self.open_project_switcher(),
                                        "save_layout" => self.save_current_project_layout(),
                                        "add_app" => {
                                            self.add_app_open = true;
                                            self.add_app_name.clear();
                                            self.add_app_cmd.clear();
                                            self.add_app_field = 0;
                                        }
                                        "help" => self.help_open = true,
                                        "herdr" => self.open_app(AppId::BuiltIn(BuiltInApp::Ai)),
                                        "git" => self.open_app(AppId::BuiltIn(BuiltInApp::Git)),
                                        _ => {}
                                    }
                                    return;
                                }
                            }
                        }
                    }
                    AppId::BuiltIn(BuiltInApp::Files) if !self.ptys.contains_key(&AppId::BuiltIn(BuiltInApp::Files)) => {
                        if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                            if let Some(br) = self.hits.files_install_btn {
                                if rect_contains(br, col, row) {
                                    if let Some(idx) = STORE_CATALOG.iter().position(|e| e.binary == "yazi") {
                                        self.focus_store_item_and_trigger(idx);
                                    }
                                    return;
                                }
                            }
                        }
                    }
                    AppId::BuiltIn(BuiltInApp::Code) if self.code_picker_open || !self.ptys.contains_key(&AppId::BuiltIn(BuiltInApp::Code)) => {
                        if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                            for (r, bin) in self.hits.code_picker_btns.clone() {
                                if rect_contains(r, col, row) {
                                    self.select_code_editor(bin);
                                    return;
                                }
                            }
                        }
                    }
                    AppId::BuiltIn(BuiltInApp::Messages) if !self.ptys.contains_key(&AppId::BuiltIn(BuiltInApp::Messages)) => {
                        if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                            if let Some(br) = self.hits.messages_install_btn {
                                if rect_contains(br, col, row) {
                                    if let Some(idx) = STORE_CATALOG.iter().position(|e| e.binary == "tuimessenger") {
                                        self.focus_store_item_and_trigger(idx);
                                    }
                                    return;
                                }
                            }
                        }
                    }
                    AppId::BuiltIn(BuiltInApp::Ai) if !self.ptys.contains_key(&AppId::BuiltIn(BuiltInApp::Ai)) => {
                        if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                            if let Some(br) = self.hits.ai_install_btn {
                                if rect_contains(br, col, row) {
                                    if let Some(idx) = STORE_CATALOG.iter().position(|e| e.binary == "herdr") {
                                        self.focus_store_item_and_trigger(idx);
                                    }
                                    return;
                                }
                            }
                        }
                    }
                    AppId::BuiltIn(BuiltInApp::Terminal) => {
                        if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                            if let Some(nr) = self.hits.term_new_tab_btn {
                                if rect_contains(nr, col, row) {
                                    self.new_terminal_tab();
                                    return;
                                }
                            }
                            if let Some(sr) = self.hits.term_split_btn {
                                if rect_contains(sr, col, row) {
                                    self.toggle_terminal_split();
                                    return;
                                }
                            }
                            for (r, idx) in self.hits.term_close_btns.clone() {
                                if rect_contains(r, col, row) {
                                    self.close_terminal_tab(idx);
                                    return;
                                }
                            }
                            for (r, idx) in self.hits.term_tabs.clone() {
                                if rect_contains(r, col, row) {
                                    if idx < self.term_tabs.len() {
                                        self.active_term_tab = idx;
                                    }
                                    return;
                                }
                            }
                        }
                        let pane_hit = self
                            .hits
                            .term_primary_pane
                            .filter(|r| rect_contains(*r, col, row))
                            .map(|r| (r, false))
                            .or_else(|| {
                                self.hits
                                    .term_split_pane
                                    .filter(|r| rect_contains(*r, col, row))
                                    .map(|r| (r, true))
                            });
                        if let Some((pane_rect, is_split_pane)) = pane_hit {
                            let local_c = col.saturating_sub(pane_rect.x);
                            let local_r = row.saturating_sub(pane_rect.y);
                            let mut copied_text: Option<String> = None;
                            if let Some(tab) = self.term_tabs.get_mut(self.active_term_tab) {
                                if matches!(mouse.kind, MouseEventKind::Down(_)) {
                                    tab.focus_split = is_split_pane;
                                }
                                let pty_opt = if is_split_pane {
                                    tab.split.as_mut()
                                } else {
                                    Some(&mut tab.primary)
                                };
                                if let Some(pty) = pty_opt {
                                    if pty.mouse_protocol_active() {
                                        self.term_selecting = false;
                                        self.term_selection = None;
                                        pty.send_mouse(mouse.kind, local_c, local_r);
                                    } else {
                                        match mouse.kind {
                                            MouseEventKind::ScrollUp => pty.scroll_up(3),
                                            MouseEventKind::ScrollDown => pty.scroll_down(3),
                                            MouseEventKind::Down(MouseButton::Left) => {
                                                self.term_selecting = true;
                                                self.term_selection =
                                                    Some(((local_c, local_r), (local_c, local_r)));
                                            }
                                            MouseEventKind::Drag(MouseButton::Left)
                                                if self.term_selecting =>
                                            {
                                                if let Some((start, _)) = self.term_selection {
                                                    self.term_selection =
                                                        Some((start, (local_c, local_r)));
                                                }
                                            }
                                            MouseEventKind::Up(MouseButton::Left)
                                                if self.term_selecting =>
                                            {
                                                self.term_selecting = false;
                                                if let Some((start, _)) = self.term_selection {
                                                    let end = (local_c, local_r);
                                                    if start != end {
                                                        self.term_selection = Some((start, end));
                                                        copied_text =
                                                            Some(pty.extract_text_range(start, end));
                                                    } else {
                                                        self.term_selection = None;
                                                    }
                                                }
                                            }
                                            _ => {}
                                        }
                                    }
                                }
                            }
                            if let Some(text) = copied_text {
                                self.copy_text_to_clipboard(text);
                            }
                            return;
                        }
                    }
                    pty_id => {
                        if let Some(pty) = self.ptys.get_mut(&pty_id) {
                            pty.send_mouse(mouse.kind, lx, ly);
                        }
                    }
                }
            }
            return;
        }
    }

    fn apply_drag(&mut self, mode: DragMode, col: u16, row: u16, desk: Rect) {
        match mode {
            DragMode::Move {
                id,
                offset_x,
                offset_y,
            } => {
                if let Some(win) = self.current_ws_mut().windows.iter_mut().find(|w| w.id == id) {
                    if win.maximized {
                        return;
                    }
                    if let Some(r) = win.rect {
                        let nx = col
                            .saturating_sub(offset_x)
                            .clamp(desk.x, desk.x + desk.width.saturating_sub(r.width));
                        let ny = row
                            .saturating_sub(offset_y)
                            .clamp(desk.y, desk.y + desk.height.saturating_sub(r.height));
                        win.rect = Some(Rect::new(nx, ny, r.width, r.height));
                    }
                }
            }
            DragMode::Resize {
                id,
                start_col,
                start_row,
                orig_w,
                orig_h,
            } => {
                if let Some(win) = self.current_ws_mut().windows.iter_mut().find(|w| w.id == id) {
                    if win.maximized {
                        return;
                    }
                    if let Some(r) = win.rect {
                        let dw = col as i32 - start_col as i32;
                        let dh = row as i32 - start_row as i32;
                        let max_w = (desk.x + desk.width).saturating_sub(r.x);
                        let max_h = (desk.y + desk.height).saturating_sub(r.y);
                        let min_w = 24u16.min(max_w);
                        let min_h = 8u16.min(max_h);
                        let nw = (orig_w as i32 + dw).clamp(min_w as i32, max_w as i32) as u16;
                        let nh = (orig_h as i32 + dh).clamp(min_h as i32, max_h as i32) as u16;
                        win.rect = Some(Rect::new(r.x, r.y, nw, nh));
                    }
                }
            }
        }
    }
}

fn find_bin(names: &[&str]) -> Option<String> {
    let mut dirs_to_check = Vec::new();
    if let Some(home) = dirs::home_dir() {
        dirs_to_check.push(home.join(".local/bin"));
        dirs_to_check.push(home.join(".cargo/bin"));
        dirs_to_check.push(home.join(".bun/bin"));
        dirs_to_check.push(home.join("go/bin"));
        dirs_to_check.push(home.join(".opencode/bin"));
        dirs_to_check.push(home.join(".npm-global/bin"));
    }
    if let Ok(path_var) = env::var("PATH") {
        for dir in path_var.split(':') {
            if dir.is_empty() {
                continue;
            }
            let pb = PathBuf::from(dir);
            if pb.is_absolute()
                && !pb
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
            {
                dirs_to_check.push(pb);
            }
        }
    }
    for name in names {
        if name.is_empty()
            || name.chars().any(|c| c.is_control())
            || std::path::Path::new(name)
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            continue;
        }
        if name.contains('/') {
            let p = PathBuf::from(name);
            if p.is_absolute()
                && fs::metadata(&p)
                    .map(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
                    .unwrap_or(false)
            {
                return Some(p.to_string_lossy().to_string());
            }
            continue;
        }
        for dir in &dirs_to_check {
            let candidate = dir.join(name);
            if fs::metadata(&candidate)
                .map(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
                .unwrap_or(false)
            {
                return Some(candidate.to_string_lossy().to_string());
            }
        }
    }
    None
}

fn remove_private_regular_file(path: &std::path::Path) {
    if let Some(parent) = path.parent() {
        if crate::config::verify_private_dir(parent).is_err() {
            return;
        }
    }
    if let Ok(meta) = fs::symlink_metadata(path) {
        if !meta.file_type().is_symlink() && meta.file_type().is_file() {
            let _ = fs::remove_file(path);
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        remove_private_regular_file(&self.open_req_path);
    }
}

fn ensure_helix_config() -> PathBuf {
    let dir = crate::config::config_base_dir();
    let path = dir.join("helix.toml");
    let content = r#"theme = "github_dark_dimmed"

[editor]
mouse = true
line-number = "absolute"
cursorline = true
true-color = true

[editor.statusline]
left = ["mode", "spinner", "file-name"]
right = ["diagnostics", "selections", "position", "file-type"]
"#;
    let _ = crate::config::atomic_write_private(&path, content.as_bytes(), 0o600, true);
    path
}

fn ensure_yazi_bridge(req_path: &std::path::Path) -> PathBuf {
    let ddir = data_dir();
    let opener = ddir.join("termos-open");
    let default_req_sh = req_path.to_string_lossy().replace('\'', "'\\''");
    let script = format!(
        "#!/bin/sh\numask 077\nset -C\nif [ -z \"${{TERMOS_OPEN_REQ:-}}\" ]; then req='{default_req_sh}'; else req=\"$TERMOS_OPEN_REQ\"; fi\ntmp=\"${{req}}.tmp.$$\"\nif printf '%s\\n' \"$1\" > \"$tmp\"; then mv -f -- \"$tmp\" \"$req\" || rm -f -- \"$tmp\"; fi\n"
    );
    let _ = crate::config::atomic_write_private(&opener, script.as_bytes(), 0o700, true);

    let cfg_root = crate::config::config_base_dir();
    let yazi_dir = cfg_root.join("yazi");
    let _ = crate::config::ensure_private_dir(&cfg_root, &yazi_dir);
    let opener_sh = opener.to_string_lossy().replace('\'', "'\\''");
    let run_cmd = format!("'{opener_sh}' \"$@\"");
    let run_toml = toml::Value::String(run_cmd).to_string();
    let yazi_toml = format!(
        "[opener]\nedit = [\n    {{ run = {run_toml}, orphan = true, desc = \"Open in termos Code (Helix)\" }},\n]\n\n[open]\nrules = [\n    {{ mime = \"text/*\", use = \"edit\" }},\n    {{ url = \"*.rs\", use = \"edit\" }},\n    {{ url = \"*.toml\", use = \"edit\" }},\n    {{ url = \"*.md\", use = \"edit\" }},\n    {{ url = \"*.json\", use = \"edit\" }},\n    {{ url = \"*.py\", use = \"edit\" }},\n    {{ url = \"*\", use = \"edit\" }},\n]\n"
    );
    let _ = crate::config::atomic_write_private(
        &yazi_dir.join("yazi.toml"),
        yazi_toml.as_bytes(),
        0o600,
        true,
    );
    let term_cmd = format!("'{opener_sh}' \"dir:$0\"");
    let term_toml = toml::Value::String(format!("shell {term_cmd} --orphan")).to_string();
    let keymap_toml = format!(
        "[mgr]\nprepend_keymap = [\n    {{ on = [ \"t\" ], run = {term_toml}, desc = \"Open folder in TermOS Terminal\" }},\n]\n"
    );
    let _ = crate::config::atomic_write_private(
        &yazi_dir.join("keymap.toml"),
        keymap_toml.as_bytes(),
        0o600,
        true,
    );
    yazi_dir
}

fn is_project_dir(p: &std::path::Path) -> bool {
    [".git", "Cargo.toml", "package.json", "pyproject.toml", "go.mod"]
        .iter()
        .any(|m| p.join(m).exists())
}

fn discover_notes_files() -> Vec<NoteFile> {
    let root = data_dir();
    let dir = root.join("notes");
    if crate::config::ensure_private_dir(&root, &dir).is_err() {
        return Vec::new();
    }
    let starters = [
        (
            "todo.md",
            "# Release Checklist

- [x] Custom native termos Git workbench
- [x] Mission Control monitor with sparklines & ports
- [x] Multi-tab & split Terminal
- [x] Herdr AI workspace in dock
- [ ] Push termos v0.1.0 to GitHub
",
        ),
        (
            "inbox.md",
            "# Scratchpad

Quick notes synced across your SSH sessions.

- [ ] Test Nord & Gruvbox themes in Settings
- [ ] Try Herdr multi-agent splits
",
        ),
        (
            "ideas.md",
            "# Roadmap Ideas

- Remote workspace sync over Tailscale/SSH
- Plugin marketplace for custom dock apps
",
        ),
    ];
    for (name, body) in starters {
        let p = dir.join(name);
        if fs::symlink_metadata(&p).is_err() {
            let _ = crate::config::atomic_write_private(&p, body.as_bytes(), 0o600, true);
        }
    }
    let mut files = Vec::new();
    if let Ok(entries) = fs::read_dir(&dir) {
        for e in entries.flatten().take(256) {
            let path = e.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() || !meta.file_type().is_file() {
                continue;
            }
            if path.extension().and_then(|s| s.to_str()) == Some("md") {
                if let Some(name) = path
                    .file_name()
                    .map(|n| crate::notifications::sanitize_ipc_text(&n.to_string_lossy()))
                    .filter(|s| !s.is_empty())
                {
                    files.push(NoteFile { name, path });
                }
            }
        }
    }
    files.sort_by(|a, b| a.name.cmp(&b.name));
    if let Some(pos) = files.iter().position(|f| f.name == "todo.md") {
        let item = files.remove(pos);
        files.insert(0, item);
    }
    files
}

enum NoteLoadResult {
    Loaded(Vec<String>),
    Protected { lines: Vec<String>, reason: String },
}

fn resolve_shell_path(configured: &str) -> String {
    let trimmed = configured.trim();
    if !trimmed.is_empty() && !trimmed.chars().any(|c| c.is_control()) {
        let p = std::path::Path::new(trimmed);
        if p.is_absolute()
            && !p.components().any(|c| matches!(c, std::path::Component::ParentDir))
        {
            if let Ok(meta) = fs::metadata(p) {
                if meta.is_file() && (meta.permissions().mode() & 0o111 != 0) {
                    return trimmed.to_string();
                }
            }
        } else if !trimmed.contains('/') {
            if let Some(found) = find_bin(&[trimmed]) {
                return found;
            }
        }
    }
    for cand in ["/bin/bash", "/usr/bin/bash", "/bin/zsh", "/bin/sh"] {
        if let Ok(meta) = fs::metadata(cand) {
            if meta.is_file() && (meta.permissions().mode() & 0o111 != 0) {
                return cand.to_string();
            }
        }
    }
    "/bin/sh".to_string()
}

fn load_notes(path: &std::path::Path) -> NoteLoadResult {
    match crate::config::read_owned_regular_file_capped(path, 512 * 1024) {
        Ok(raw) => {
            let mut lines: Vec<String> = raw
                .lines()
                .map(crate::notifications::sanitize_terminal_line)
                .collect();
            if lines.len() > 5_000 {
                lines.truncate(5_000);
                return NoteLoadResult::Protected {
                    lines,
                    reason: "Note exceeds 5,000-line limit (opened read-only to prevent truncation)"
                        .to_string(),
                };
            }
            if lines.is_empty() {
                lines.push(String::new());
            }
            NoteLoadResult::Loaded(lines)
        }
        Err(_)
            if matches!(
                fs::symlink_metadata(path),
                Err(ref e) if e.kind() == std::io::ErrorKind::NotFound
            ) =>
        {
            NoteLoadResult::Loaded(vec![
                "# termos notes".to_string(),
                "".to_string(),
                "- Auto-saved to ~/.local/share/termos/notes.md".to_string(),
                "- Drag any window titlebar to move, drag ⌟ corner to resize".to_string(),
                "- Press Alt+G to tile, Alt+B for wallpaper, Alt+V for clipboard".to_string(),
            ])
        }
        Err(_) => NoteLoadResult::Protected {
            lines: vec![
                "# Note opened read-only".to_string(),
                "".to_string(),
                "File could not be read safely (oversized, non-UTF-8, symlink, or permissions)."
                    .to_string(),
            ],
            reason: "Original file protected (unreadable, oversized, or non-UTF-8)".to_string(),
        },
    }
}

fn save_notes(path: &std::path::Path, lines: &[String]) -> Result<()> {
    let body = lines.join("\n");
    crate::config::atomic_write_private(path, body.as_bytes(), 0o600, true)
}

fn hit_find<T: Clone>(hits: &[(Rect, T)], col: u16, row: u16) -> Option<T> {
    hits.iter().find(|(r, _)| rect_contains(*r, col, row)).map(|(_, v)| v.clone())
}

fn rect_contains(r: Rect, x: u16, y: u16) -> bool {
    x >= r.x && x < r.x + r.width && y >= r.y && y < r.y + r.height
}

fn forward_key_to_pty(term: &mut PtyTerminal, key: KeyEvent) {
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    match key.code {
        KeyCode::Enter => {
            if alt {
                term.write_bytes(b"\x1b\r");
            } else {
                term.write_bytes(b"\r");
            }
        }
        KeyCode::Backspace => {
            if alt {
                term.write_bytes(&[0x1b, 0x7f]);
            } else {
                term.write_bytes(&[0x7f]);
            }
        }
        KeyCode::Tab => {
            if alt {
                term.write_bytes(b"\x1b\t");
            } else {
                term.write_bytes(b"\t");
            }
        }
        KeyCode::BackTab => term.write_bytes(b"\x1b[Z"),
        KeyCode::Esc => term.write_bytes(&[0x1b]),
        KeyCode::Up | KeyCode::Down | KeyCode::Right | KeyCode::Left | KeyCode::Home | KeyCode::End => {
            let m = 1u8
                + u8::from(key.modifiers.contains(KeyModifiers::SHIFT))
                + 2 * u8::from(key.modifiers.contains(KeyModifiers::ALT))
                + 4 * u8::from(key.modifiers.contains(KeyModifiers::CONTROL));
            let final_ch = match key.code {
                KeyCode::Up => 'A',
                KeyCode::Down => 'B',
                KeyCode::Right => 'C',
                KeyCode::Left => 'D',
                KeyCode::Home => 'H',
                _ => 'F',
            };
            if m > 1 {
                let seq = format!("\x1b[1;{m}{final_ch}");
                term.write_bytes(seq.as_bytes());
            } else if matches!(
                key.code,
                KeyCode::Up | KeyCode::Down | KeyCode::Right | KeyCode::Left
            ) && term.application_cursor()
            {
                let seq = format!("\x1bO{final_ch}");
                term.write_bytes(seq.as_bytes());
            } else {
                let seq = format!("\x1b[{final_ch}");
                term.write_bytes(seq.as_bytes());
            }
        }
        KeyCode::Insert | KeyCode::Delete | KeyCode::PageUp | KeyCode::PageDown => {
            let m = 1u8
                + u8::from(key.modifiers.contains(KeyModifiers::SHIFT))
                + 2 * u8::from(key.modifiers.contains(KeyModifiers::ALT))
                + 4 * u8::from(key.modifiers.contains(KeyModifiers::CONTROL));
            let num = match key.code {
                KeyCode::Insert => 2,
                KeyCode::Delete => 3,
                KeyCode::PageUp => 5,
                _ => 6,
            };
            let seq = if m > 1 {
                format!("\x1b[{num};{m}~")
            } else {
                format!("\x1b[{num}~")
            };
            term.write_bytes(seq.as_bytes());
        }
        KeyCode::F(n) => {
            let m = 1u8
                + u8::from(key.modifiers.contains(KeyModifiers::SHIFT))
                + 2 * u8::from(key.modifiers.contains(KeyModifiers::ALT))
                + 4 * u8::from(key.modifiers.contains(KeyModifiers::CONTROL));
            let seq: Option<String> = match n {
                1..=4 => {
                    let ch = ['P', 'Q', 'R', 'S'][(n - 1) as usize];
                    Some(if m > 1 {
                        format!("\x1b[1;{m}{ch}")
                    } else {
                        format!("\x1bO{ch}")
                    })
                }
                5..=12 => {
                    let code = [15, 17, 18, 19, 20, 21, 23, 24][(n - 5) as usize];
                    Some(if m > 1 {
                        format!("\x1b[{code};{m}~")
                    } else {
                        format!("\x1b[{code}~")
                    })
                }
                _ => None,
            };
            if let Some(s) = seq {
                term.write_bytes(s.as_bytes());
            }
        }
        KeyCode::Char(c) => {
            if key.modifiers.contains(KeyModifiers::CONTROL) {
                let ctrl = match c {
                    'a'..='z' | 'A'..='Z' => Some((c.to_ascii_lowercase() as u8) - b'a' + 1),
                    ' ' | '@' => Some(0x00),
                    '[' => Some(0x1b),
                    '\\' => Some(0x1c),
                    ']' => Some(0x1d),
                    '^' => Some(0x1e),
                    '_' | '/' => Some(0x1f),
                    '?' => Some(0x7f),
                    _ => None,
                };
                if let Some(byte) = ctrl {
                    if alt {
                        term.write_bytes(&[0x1b, byte]);
                    } else {
                        term.write_bytes(&[byte]);
                    }
                }
            } else {
                let mut buf = [0u8; 4];
                let s = c.encode_utf8(&mut buf);
                if alt {
                    let mut out = Vec::with_capacity(1 + s.len());
                    out.push(0x1b);
                    out.extend_from_slice(s.as_bytes());
                    term.write_bytes(&out);
                } else {
                    term.write_bytes(s.as_bytes());
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_z_order_and_floating_geometry() {
        let mut ws = Workspace::default();
        let desk = Rect::new(0, 1, 140, 33);
        let files = AppId::BuiltIn(BuiltInApp::Files);
        let code = AppId::BuiltIn(BuiltInApp::Code);

        ws.open_or_focus(files, desk);
        ws.open_or_focus(code, desk);
        assert_eq!(ws.windows.len(), 2);
        assert_eq!(ws.windows.last().map(|w| w.id), Some(code));

        ws.bring_to_front(files);
        assert_eq!(ws.windows.last().map(|w| w.id), Some(files));
        assert_eq!(ws.focused, Some(files));

        ws.auto_tile(desk);
        let r0 = ws.windows[0].rect.expect("rect 0");
        let r1 = ws.windows[1].rect.expect("rect 1");
        assert!(r0.x != r1.x);
    }
}

#[cfg(test)]
mod wallpaper_motion_tests {
    use super::*;

    fn test_app() -> App {
        let mut cfg = TermosConfig::default();
        cfg.general.wallpaper = "alpine".to_string();
        cfg.general.wallpaper_fps = 20;
        cfg.general.wallpaper_power_save = true;
        let mut app = App::new(&cfg, Some(1), true).expect("create test app");
        app.is_ssh = false;
        app.telemetry.battery_pct = None;
        app.telemetry.battery_charging = false;
        app.hits.desktop_area = Rect::new(0, 1, 100, 30);
        app
    }

    #[test]
    fn wallpaper_fps_pauses_when_fullscreen_or_covered() {
        let mut app = test_app();
        assert_eq!(app.effective_wallpaper_fps(), 20);
        assert_eq!(
            app.wallpaper_frame_interval(),
            Some(std::time::Duration::from_millis(50))
        );

        let id = AppId::BuiltIn(BuiltInApp::Terminal);
        app.current_ws_mut().windows.push(WindowState {
            id,
            rect: Some(Rect::new(0, 1, 100, 30)),
            minimized: false,
            maximized: false,
        });
        app.current_ws_mut().focused = Some(id);
        assert!(!app.is_desktop_covered());
        assert_eq!(app.wallpaper_pause_reason(), None);
        assert_eq!(app.effective_wallpaper_fps(), 20);

        app.current_ws_mut().windows[0].maximized = true;
        assert!(app.has_fullscreen_window());
        assert_eq!(app.wallpaper_pause_reason(), Some("Fullscreen"));
        assert_eq!(app.effective_wallpaper_fps(), 0);
    }

    #[test]
    fn wallpaper_fps_respects_battery_and_ssh_power_save() {
        let mut app = test_app();

        app.telemetry.battery_pct = Some(30);
        app.telemetry.battery_charging = false;
        assert_eq!(app.effective_wallpaper_fps(), 10);

        app.telemetry.battery_pct = Some(15);
        assert_eq!(app.wallpaper_pause_reason(), Some("Battery"));
        assert_eq!(app.effective_wallpaper_fps(), 0);

        app.telemetry.battery_charging = true;
        assert_eq!(app.effective_wallpaper_fps(), 20);

        app.is_ssh = true;
        assert_eq!(app.wallpaper_pause_reason(), None);
        assert_eq!(app.effective_wallpaper_fps(), 10);

        app.config.general.wallpaper_power_save = false;
        assert_eq!(app.effective_wallpaper_fps(), 20);
    }
}

fn copy_to_system_clipboard(text: &str) {
    use std::io::Write;
    use std::process::{Command, Stdio};

    #[cfg(target_os = "macos")]
    let candidates: &[(&str, &[&str])] = &[("pbcopy", &[])];
    #[cfg(not(target_os = "macos"))]
    let candidates: &[(&str, &[&str])] = &[
        ("wl-copy", &[]),
        ("xclip", &["-selection", "clipboard"]),
        ("xsel", &["--clipboard", "--input"]),
    ];

    for (cmd, args) in candidates {
        if let Ok(mut child) = Command::new(cmd)
            .args(*args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            if child.wait().is_ok_and(|st| st.success()) {
                return;
            }
        }
    }
}

#[cfg(test)]
mod track4_wm_tests {
    use super::*;

    #[test]
    fn snap_rect_and_edge_detection_handle_halves_and_quarters() {
        let desk = Rect::new(0, 1, 100, 40);
        assert_eq!(snap_rect(SnapZone::Left, desk), Rect::new(0, 1, 50, 40));
        assert_eq!(snap_rect(SnapZone::Right, desk), Rect::new(50, 1, 50, 40));
        assert_eq!(snap_rect(SnapZone::TopLeft, desk), Rect::new(0, 1, 50, 20));
        assert_eq!(snap_rect(SnapZone::TopRight, desk), Rect::new(50, 1, 50, 20));
        assert_eq!(snap_rect(SnapZone::BottomLeft, desk), Rect::new(0, 21, 50, 20));
        assert_eq!(snap_rect(SnapZone::BottomRight, desk), Rect::new(50, 21, 50, 20));

        assert_eq!(detect_edge_snap_zone(0, 1, desk), Some(SnapZone::TopLeft));
        assert_eq!(detect_edge_snap_zone(99, 1, desk), Some(SnapZone::TopRight));
        assert_eq!(detect_edge_snap_zone(0, 40, desk), Some(SnapZone::BottomLeft));
        assert_eq!(detect_edge_snap_zone(99, 40, desk), Some(SnapZone::BottomRight));
        assert_eq!(detect_edge_snap_zone(1, 20, desk), Some(SnapZone::Left));
        assert_eq!(detect_edge_snap_zone(98, 20, desk), Some(SnapZone::Right));
        assert_eq!(detect_edge_snap_zone(50, 1, desk), Some(SnapZone::Fullscreen));
        assert_eq!(detect_edge_snap_zone(50, 20, desk), None);
    }
}
