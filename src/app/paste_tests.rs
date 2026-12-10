use super::*;
use crate::git::DiffView;
use crate::pty_term::RecordedPtyWrites;

const TERMINAL: AppId = AppId::BuiltIn(BuiltInApp::Terminal);
const CODE: AppId = AppId::BuiltIn(BuiltInApp::Code);
const CUSTOM: AppId = AppId::Custom(0);
const STORE: AppId = AppId::BuiltIn(BuiltInApp::Store);

// The mask follows drawing order, from the bottom overlay to the top overlay.
const LAUNCHER: u8 = 1;
const CLIPBOARD: u8 = 2;
const HELP: u8 = 4;
const PROJECT: u8 = 8;
const ADD_APP: u8 = 16;
const PALETTE: u8 = 32;
const QUICK_TRAY: u8 = 64;

struct Fixture {
    app: App,
    // Primary terminal, split terminal, Code, custom app, Store console.
    writes: [RecordedPtyWrites; 5],
}

impl Fixture {
    fn new(bracketed: bool) -> Self {
        let (primary, primary_writes) = PtyTerminal::recording_for_test(bracketed);
        let (split, split_writes) = PtyTerminal::recording_for_test(bracketed);
        let (code, code_writes) = PtyTerminal::recording_for_test(bracketed);
        let (custom, custom_writes) = PtyTerminal::recording_for_test(bracketed);
        let (store, store_writes) = PtyTerminal::recording_for_test(bracketed);
        let mut config = TermosConfig::default();
        // Even an unintended attempt to create a shell cannot execute a program.
        config.general.shell = "\0".to_string();
        let custom_apps = vec![CustomAppConfig {
            name: "Recording app".to_string(),
            command: "\0".to_string(),
            args: Vec::new(),
            description: String::new(),
            pinned: false,
        }];
        config.apps = custom_apps.clone();
        let mut workspaces = std::array::from_fn(|_| Workspace::default());
        workspaces[0] = Workspace {
            windows: [TERMINAL, CODE, CUSTOM, STORE]
                .into_iter()
                .map(|id| WindowState {
                    id,
                    rect: Some(Rect::new(0, 0, 80, 24)),
                    minimized: false,
                    maximized: false,
                })
                .collect(),
            focused: Some(TERMINAL),
        };

        // Avoid App::new: even fresh startup creates files and invokes Git.
        // SysTelemetry::new only samples local OS state; there are no update
        // threads, shell children, user-config writes, or environment mutations.
        let app = App {
            should_quit: false,
            active_ws: 0,
            workspaces,
            telemetry: SysTelemetry::new(),
            wallpaper: WallpaperKind::Minimal,
            custom_wallpapers: Vec::new(),
            tick_count: 0,
            config,
            config_save_protected: true,
            launcher_open: false,
            launcher_query: String::new(),
            launcher_selected: 0,
            launcher_cols: 3,
            clipboard_open: false,
            clipboard_history: Vec::new(),
            clipboard_selected: 0,
            toasts: Vec::new(),
            shell_path: "\0".to_string(),
            custom_apps,
            hx_config_path: PathBuf::new(),
            yazi_config_dir: PathBuf::new(),
            open_req_path: PathBuf::new(),
            notes_path: PathBuf::new(),
            notes_saved_flash: 0,
            ptys: HashMap::from([(CODE, code), (CUSTOM, custom)]),
            pty_spawn_failed: Default::default(),
            proc_selected: 0,
            port_selected: 0,
            monitor_tab: 0,
            monitor_query: String::new(),
            monitor_search_active: false,
            notes_files: Vec::new(),
            active_note: 0,
            notes_scroll: None,
            notes_dirty: false,
            notes_save_protected: Some("Tests do not write notes".to_string()),
            next_term_tab_id: 2,
            term_tabs: vec![TerminalTab {
                title: "Recording terminal".to_string(),
                primary,
                split: Some(split),
                focus_split: false,
            }],
            active_term_tab: 0,
            term_spawn_failed: true,
            term_body_width: 80,
            term_search_open: false,
            term_search_query: String::new(),
            term_search_matches: Vec::new(),
            term_search_idx: 0,
            term_selection: None,
            term_selecting: false,
            store_selected: 0,
            store_category: 0,
            pkg_manager: PkgManager::Cargo,
            git: GitState {
                repo_root: None,
                repo_name: "test".to_string(),
                branch: "no repo".to_string(),
                head_unborn: false,
                ahead: 0,
                behind: 0,
                tab: GitTab::Changes,
                files: Vec::new(),
                selected_file: 0,
                commits: Vec::new(),
                selected_commit: 0,
                branches: Vec::new(),
                selected_branch: 0,
                stashes: Vec::new(),
                selected_stash: 0,
                diff: DiffView::default(),
                diff_scroll: 0,
                diff_viewport_height: 10,
                commit_editing: false,
                commit_msg: String::new(),
                pending_discard: None,
                status_notice: None,
            },
            store_query: String::new(),
            store_search_active: false,
            store_console_pty: Some(store),
            store_console_title: String::new(),
            store_console_focused: true,
            store_installing: None,
            store_install_failed: Default::default(),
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
            is_ssh: false,
            audio_volume: None,
            notes_lines: Vec::new(),
            drag: None,
            hits: HitRegions {
                desktop_area: Rect::new(0, 0, 80, 24),
                ..HitRegions::default()
            },
        };
        Self {
            app,
            writes: [
                primary_writes,
                split_writes,
                code_writes,
                custom_writes,
                store_writes,
            ],
        }
    }

    fn focus(&mut self, id: AppId) {
        self.app.current_ws_mut().focused = Some(id);
    }

    fn overlays(&mut self, mask: u8) {
        self.app.launcher_open = mask & LAUNCHER != 0;
        self.app.clipboard_open = mask & CLIPBOARD != 0;
        self.app.help_open = mask & HELP != 0;
        self.app.project_open = mask & PROJECT != 0;
        self.app.add_app_open = mask & ADD_APP != 0;
        self.app.palette_open = mask & PALETTE != 0;
        self.app.quick_tray_open = mask & QUICK_TRAY != 0;
        self.app.launcher_query.clear();
        self.app.project_query.clear();
        self.app.add_app_name.clear();
        self.app.add_app_cmd.clear();
        self.app.palette_query.clear();
    }

    fn clear_writes(&self) {
        for writes in &self.writes {
            writes.lock().expect("recording lock").clear();
        }
    }

    fn assert_no_writes(&self, context: &str) {
        for (index, writes) in self.writes.iter().enumerate() {
            assert!(
                writes.lock().expect("recording lock").is_empty(),
                "{context}: PTY {index} received input"
            );
        }
    }

    fn assert_only_writer(&self, target: usize, expected: &[u8]) {
        for (index, writes) in self.writes.iter().enumerate() {
            let actual = writes.lock().expect("recording lock");
            assert_eq!(
                actual.as_slice(),
                if index == target { expected } else { &[] },
                "unexpected input to PTY {index}"
            );
        }
    }
}

#[test]
fn shortcuts_and_custom_app_form_keep_paste_out_of_background_shell() {
    let mut f = Fixture::new(false);
    f.app
        .handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL));
    assert!(f.app.palette_open);
    assert_eq!(f.app.current_ws().focused, Some(TERMINAL));
    f.app.handle_paste("printf harmless\n".to_string());
    assert_eq!(f.app.palette_query.trim(), "printf harmless");
    assert!(!f.app.palette_query.chars().any(char::is_control));
    f.assert_no_writes("Ctrl+K palette");

    f.app.execute_palette_command(23);
    assert!(f.app.add_app_open);
    assert_eq!(f.app.current_ws().focused, Some(TERMINAL));
    f.app
        .handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    assert_eq!(f.app.add_app_field, 1);
    f.app.handle_paste("printf harmless\n".to_string());
    assert_eq!(f.app.add_app_cmd.trim(), "printf harmless");
    assert!(
        f.app.add_app_open,
        "pasting a newline must not submit the form"
    );
    assert_eq!(f.app.custom_apps.len(), 1);
    f.assert_no_writes("Add Custom App command field");
}

#[test]
fn every_global_overlay_combination_blocks_all_background_pty_routes() {
    for bracketed in [false, true] {
        let mut f = Fixture::new(bracketed);
        for focus in [TERMINAL, CODE, CUSTOM, STORE] {
            f.focus(focus);
            for mask in 1..128 {
                f.overlays(mask);
                f.clear_writes();
                f.app.handle_paste("printf harmless\n".to_string());
                f.assert_no_writes(&format!(
                    "focus={focus:?}, overlays={mask:07b}, bracketed={bracketed}"
                ));
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Field {
    Launcher,
    Project,
    AppName,
    AppCommand,
    Palette,
}

impl Field {
    fn activate(self, fixture: &mut Fixture) {
        let mask = match self {
            Self::Launcher => LAUNCHER,
            Self::Project => PROJECT,
            Self::AppName | Self::AppCommand => ADD_APP,
            Self::Palette => PALETTE,
        };
        fixture.overlays(mask);
        fixture.app.add_app_field = usize::from(matches!(self, Self::AppCommand));
        fixture.app.launcher_selected = 7;
        fixture.app.project_selected = 7;
        fixture.app.palette_selected = 7;
    }

    fn text(self, app: &App) -> &str {
        match self {
            Self::Launcher => &app.launcher_query,
            Self::Project => &app.project_query,
            Self::AppName => &app.add_app_name,
            Self::AppCommand => &app.add_app_cmd,
            Self::Palette => &app.palette_query,
        }
    }

    fn text_mut(self, app: &mut App) -> &mut String {
        match self {
            Self::Launcher => &mut app.launcher_query,
            Self::Project => &mut app.project_query,
            Self::AppName => &mut app.add_app_name,
            Self::AppCommand => &mut app.add_app_cmd,
            Self::Palette => &mut app.palette_query,
        }
    }
}

#[test]
fn modal_fields_accept_sanitized_bounded_unicode_without_background_focus() {
    let mut f = Fixture::new(false);
    f.app.current_ws_mut().focused = None;
    for (field, limit) in [
        (Field::Launcher, 128),
        (Field::Project, 128),
        (Field::AppName, 32),
        (Field::AppCommand, 96),
        (Field::Palette, 96),
    ] {
        field.activate(&mut f);
        f.app
            .handle_paste("résumé \x1b[31m世界\x1b[0m\nnext".to_string());
        assert_eq!(field.text(&f.app), "résumé 世界 next", "field={field:?}");
        match field {
            Field::Launcher => assert_eq!(f.app.launcher_selected, 0),
            Field::Project => assert_eq!(f.app.project_selected, 0),
            Field::Palette => assert_eq!(f.app.palette_selected, 0),
            Field::AppName | Field::AppCommand => {}
        }
        let prefix = "é".repeat(limit - 1);
        *field.text_mut(&mut f.app) = prefix.clone();
        f.app.handle_paste("界🙂overflow".to_string());
        assert_eq!(field.text(&f.app), format!("{prefix}界"), "field={field:?}");
        f.app.handle_paste("extra".to_string());
        assert_eq!(field.text(&f.app).chars().count(), limit, "field={field:?}");
        f.assert_no_writes("modal field without background focus");
    }
}

#[test]
fn input_follows_the_topmost_visible_overlay() {
    let mut f = Fixture::new(false);
    for (mask, target) in [
        (127, None),
        (63, Some(Field::Palette)),
        (31, Some(Field::AppCommand)),
        (15, Some(Field::Project)),
        (7, None),
        (3, None),
        (1, Some(Field::Launcher)),
    ] {
        f.overlays(mask);
        f.app.add_app_field = 1;
        if matches!(target, Some(Field::AppCommand | Field::Project)) {
            // Clicking inside a visible form must not close Help underneath it.
            let modal_rect = Rect::new(1, 1, 20, 10);
            f.app.hits.add_app_modal = Some(modal_rect);
            f.app.hits.project_modal = Some(modal_rect);
            f.app.handle_mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: 5,
                row: 5,
                modifiers: KeyModifiers::NONE,
            });
            assert!(f.app.help_open, "click reached a covered Help dialog");
        }
        f.app
            .handle_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
        f.app.handle_paste("paste".to_string());
        for field in [
            Field::Launcher,
            Field::Project,
            Field::AppName,
            Field::AppCommand,
            Field::Palette,
        ] {
            let expected = match (field, target) {
                (Field::Launcher, Some(Field::Launcher))
                | (Field::Project, Some(Field::Project))
                | (Field::AppCommand, Some(Field::AppCommand))
                | (Field::Palette, Some(Field::Palette)) => "xpaste",
                _ => "",
            };
            assert_eq!(
                field.text(&f.app),
                expected,
                "mask={mask:07b}, field={field:?}"
            );
        }
        f.assert_no_writes("overlapping overlays");
    }
}

#[test]
fn local_search_and_editor_picker_only_intercept_their_own_app() {
    let mut f = Fixture::new(false);
    f.app.term_search_open = true;
    f.app.handle_paste("needle".to_string());
    assert_eq!(f.app.term_search_query, "needle");
    f.assert_no_writes("terminal scrollback search");
    f.app.term_search_query = "é".repeat(127);
    f.app.handle_paste("界🙂".to_string());
    assert_eq!(f.app.term_search_query, format!("{}界", "é".repeat(127)));
    f.assert_no_writes("bounded terminal search");

    f.focus(CODE);
    f.app.code_picker_open = true;
    f.app.handle_paste("1\n".to_string());
    assert!(
        f.app.code_picker_open,
        "paste must not select or launch an editor"
    );
    f.assert_no_writes("Code editor picker");

    f.focus(TERMINAL);
    f.app.term_search_open = false;
    f.app.handle_paste("terminal text".to_string());
    f.assert_only_writer(0, b"terminal text");

    f.clear_writes();
    f.focus(CODE);
    f.app.code_picker_open = false;
    f.app.term_search_open = true;
    f.app.handle_paste("editor text".to_string());
    f.assert_only_writer(2, b"editor text");
}

#[test]
fn clipboard_history_uses_the_same_modal_and_app_paste_routing() {
    let mut f = Fixture::new(false);
    f.app.clipboard_history = vec!["history text".to_string()];
    f.overlays(PALETTE | CLIPBOARD);
    f.app.paste_clipboard_item(0);
    assert!(!f.app.clipboard_open);
    assert_eq!(f.app.palette_query, "history text");
    f.assert_no_writes("history selection while palette is open");

    f.overlays(CLIPBOARD);
    f.app.term_search_open = true;
    f.app.paste_clipboard_item(0);
    assert_eq!(f.app.term_search_query, "history text");
    f.assert_no_writes("history selection into terminal search");

    f.focus(CODE);
    f.overlays(CLIPBOARD);
    f.app.code_picker_open = true;
    f.app.paste_clipboard_item(0);
    f.assert_no_writes("history selection with editor picker visible");

    f.focus(TERMINAL);
    f.overlays(CLIPBOARD);
    f.app.term_search_open = false;
    f.app.paste_clipboard_item(0);
    assert!(!f.app.clipboard_open);
    f.assert_only_writer(0, b"history text");
}

#[test]
fn foreground_pty_paste_preserves_bracketed_and_unbracketed_protocols() {
    for bracketed in [false, true] {
        let mut f = Fixture::new(bracketed);
        for (focus, writer) in [(TERMINAL, 0), (CODE, 2), (CUSTOM, 3), (STORE, 4)] {
            f.focus(focus);
            f.clear_writes();
            // A focused console takes precedence over a stale Store search flag,
            // just as ordinary Store key dispatch does.
            f.app.store_search_active = true;
            f.app.handle_paste("echo hello\n".to_string());
            let expected: &[u8] = if bracketed {
                b"\x1b[200~echo hello\n\x1b[201~"
            } else {
                b"echo hello\n"
            };
            f.assert_only_writer(writer, expected);
        }
    }
}

#[test]
fn normal_paste_reaches_only_the_active_visible_terminal_split() {
    let mut f = Fixture::new(true);
    f.app.term_tabs[0].focus_split = true;
    f.app.handle_paste("split text".to_string());
    f.assert_only_writer(1, b"\x1b[200~split text\x1b[201~");

    f.clear_writes();
    f.app.term_body_width = 20;
    f.app.handle_paste("primary text".to_string());
    f.assert_only_writer(0, b"\x1b[200~primary text\x1b[201~");
}
