pub mod git_view;
pub mod monitor_view;
pub mod notes_view;
pub mod settings_view;
pub mod terminal_view;
pub mod launcher;
pub mod toasts;
pub mod wallpaper;
pub mod windows;

use crate::app::{default_floating_rect, App, AppId, WindowHit, WORKSPACE_COUNT};
use crate::theme;
use chrono::Local;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};
use ratatui::Frame;

pub fn draw(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    app.hits.ws_tabs.clear();
    app.hits.wallpaper_btn = None;
    app.hits.dock_apps.clear();
    app.hits.dock_launcher = None;
    app.hits.launcher_rows.clear();
    app.hits.launcher_pin_btns.clear();
    app.hits.monitor_rows.clear();
    app.hits.store_rows.clear();
    app.hits.store_action_btns.clear();
    app.hits.store_uninstall_btns.clear();
    app.hits.store_open_btns.clear();
    app.hits.store_category_tabs.clear();
    app.hits.store_search_box = None;
    app.hits.store_console_close = None;
    app.hits.store_console_area = None;
    app.hits.git_tabs.clear();
    app.hits.git_action_btns.clear();
    app.hits.git_list_rows.clear();
    app.hits.git_stage_btns.clear();
    app.hits.git_commit_box = None;
    app.hits.git_diff_area = None;
    app.hits.monitor_tabs.clear();
    app.hits.monitor_kill_btns.clear();
    app.hits.notes_sidebar_rows.clear();
    app.hits.notes_checkboxes.clear();
    app.hits.notes_new_btn = None;
    app.hits.settings_theme_btns.clear();
    app.hits.settings_wp_btns.clear();
    app.hits.settings_fps_btns.clear();
    app.hits.settings_action_btns.clear();
    app.hits.settings_editor_btns.clear();
    app.hits.ai_install_btn = None;
    app.hits.files_install_btn = None;
    app.hits.messages_install_btn = None;
    app.hits.code_picker_btns.clear();
    app.hits.code_switch_btn = None;
    app.hits.project_rows.clear();
    app.hits.project_modal = None;
    app.hits.help_modal = None;
    app.hits.add_app_modal = None;
    app.hits.palette_modal = None;
    app.hits.palette_rows.clear();
    app.hits.quick_tray_btn = None;
    app.hits.quit_btn = None;
    app.hits.quick_tray_modal = None;
    app.hits.quick_tray_vol_btns.clear();
    app.hits.quick_tray_theme_btns.clear();
    app.hits.quick_tray_wp_btns.clear();
    app.hits.quick_tray_fps_btns.clear();
    app.hits.quick_tray_action_btns.clear();
    app.hits.term_tabs.clear();
    app.hits.term_close_btns.clear();
    app.hits.term_new_tab_btn = None;
    app.hits.term_split_btn = None;
    app.hits.term_primary_pane = None;
    app.hits.term_split_pane = None;
    app.hits.toasts.clear();
    app.hits.clipboard_rows.clear();
    app.hits.windows.clear();

    if area.width < 26 || area.height < 12 {
        app.term_body_width = 0;
        frame.render_widget(
            Paragraph::new(Span::styled(
                " termos: resize terminal",
                Style::default().fg(theme::palette().fg_dim),
            )),
            area,
        );
        return;
    }

    let fullscreen_id = app.current_ws().focused.filter(|fid| {
        app.current_ws()
            .windows
            .iter()
            .any(|w| w.id == *fid && !w.minimized && w.maximized)
    });

    let has_modal = app.active_modal().is_some();

    if let Some(fid) = fullscreen_id {
        app.hits.desktop_area = area;
        draw_single_window(frame, app, fid, area, !has_modal, true);
    } else {
        let layout = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Min(8)])
            .split(area);

        draw_top_bar(frame, app, layout[0]);
        wallpaper::draw_pixel_wallpaper(
            frame,
            layout[1],
            &app.wallpaper,
            wallpaper::animation_frame(),
            app.telemetry.cpu_total_pct,
        );

        let desk_and_dock = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(8), Constraint::Length(4)])
            .split(layout[1]);

        app.hits.desktop_area = desk_and_dock[0];
        draw_desktop_windows(frame, app, desk_and_dock[0]);
        draw_bottom_dock(frame, app, desk_and_dock[1]);
    }

    toasts::draw_toasts(frame, app, area);

    if app.launcher_open {
        launcher::draw(frame, app, area);
    }
    if app.clipboard_open {
        toasts::draw_clipboard_modal(frame, app, area);
    }
    if app.help_open {
        launcher::draw_help_modal(frame, app, area);
    }
    if app.project_open {
        launcher::draw_project_switcher_modal(frame, app, area);
    }
    if app.add_app_open {
        launcher::draw_add_app_modal(frame, app, area);
    }
    if app.palette_open {
        launcher::draw_command_palette(frame, app, area);
    }
    if app.quick_tray_open {
        launcher::draw_quick_tray_popover(frame, app, area);
    }
}

fn draw_top_bar(frame: &mut Frame, app: &mut App, area: Rect) {
    frame.render_widget(
        Block::default().style(Style::default().bg(theme::palette().topbar_bg)),
        area,
    );

    let mut x = area.x + 1;
    for idx in 0..WORKSPACE_COUNT {
        let active = idx == app.active_ws;
        let has_windows = app.workspaces[idx].has_open_windows();
        let num = idx + 1;

        let label = if has_windows && !active {
            format!(" {num}·")
        } else {
            format!(" {num} ")
        };
        let w = label.chars().count() as u16;
        if x.saturating_add(w) > area.x.saturating_add(area.width) {
            break;
        }
        let rect = Rect::new(x, area.y, w, 1);
        app.hits.ws_tabs.push((rect, idx));

        let style = if active {
            Style::default()
                .bg(theme::palette().pill_bg)
                .fg(theme::palette().pill_fg)
                .add_modifier(Modifier::BOLD)
        } else if has_windows {
            Style::default()
                .bg(theme::palette().topbar_bg)
                .fg(theme::palette().fg)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().bg(theme::palette().topbar_bg).fg(theme::palette().fg_muted)
        };

        frame.render_widget(Paragraph::new(Span::styled(label, style)), rect);
        x += w + 1;
    }

    let wp_label = format!(" {} ", app.wallpaper.label());
    let wp_w = Span::raw(&wp_label).width() as u16;
    let now = Local::now().format("%a %H:%M").to_string();
    let cpu = app.telemetry.cpu_total_pct;
    let mem = app.telemetry.mem_pct();

    let pal = theme::palette();
    let sep = Span::styled(" · ", Style::default().fg(pal.border_dim).bg(pal.topbar_bg));
    let mut tray_spans = vec![
        Span::styled(wp_label, Style::default().bg(pal.topbar_bg).fg(pal.fg_dim)),
        sep.clone(),
        Span::styled("CPU ", Style::default().fg(pal.fg_muted).bg(pal.topbar_bg)),
        Span::styled(format!("{cpu:>2}%"), Style::default().fg(pal.fg_dim).bg(pal.topbar_bg)),
        Span::styled("  MEM ", Style::default().fg(pal.fg_muted).bg(pal.topbar_bg)),
        Span::styled(format!("{mem:>2}%"), Style::default().fg(pal.fg_dim).bg(pal.topbar_bg)),
    ];
    if area.width >= 92 {
        let (net_lbl, net_col) = match app.telemetry.net_kind {
            crate::sysinfo::NetKind::Wifi => ("Wi-Fi", theme::GREEN),
            crate::sysinfo::NetKind::Ethernet => ("LAN", theme::GREEN),
            crate::sysinfo::NetKind::Offline => ("Off", pal.fg_muted),
        };
        tray_spans.push(sep.clone());
        tray_spans.push(Span::styled("● ", Style::default().fg(net_col).bg(pal.topbar_bg)));
        tray_spans.push(Span::styled(net_lbl, Style::default().fg(pal.fg_dim).bg(pal.topbar_bg)));
    }
    if let Some(bat) = app.telemetry.battery_pct {
        let bat_col = if app.telemetry.battery_charging {
            theme::GREEN
        } else if bat <= 15 {
            theme::RED
        } else if bat <= 35 {
            theme::AMBER
        } else {
            pal.fg_dim
        };
        let bat_sym = if app.telemetry.battery_charging { "⚡" } else { "▪" };
        tray_spans.push(Span::styled("  ", Style::default().bg(pal.topbar_bg)));
        tray_spans.push(Span::styled(
            format!("{bat_sym}{bat}%"),
            Style::default().fg(bat_col).bg(pal.topbar_bg),
        ));
    }
    let quit_lbl = " ⌽ ";
    let quit_w = Span::raw(quit_lbl).width() as u16;
    tray_spans.push(sep);
    tray_spans.push(Span::styled(
        format!("{now} "),
        Style::default().fg(pal.fg_dim).bg(pal.topbar_bg),
    ));
    tray_spans.push(Span::styled(
        quit_lbl,
        Style::default().fg(pal.fg_dim).bg(pal.topbar_bg),
    ));
    let tray = Line::from(tray_spans);
    let tray_w = tray.width() as u16;
    let tray_rx = if area.width > tray_w.saturating_add(20) {
        let rx = area.x + area.width - tray_w;
        app.hits.wallpaper_btn = Some(Rect::new(rx, area.y, wp_w, 1));
        let quick_w = tray_w.saturating_sub(wp_w).saturating_sub(quit_w);
        app.hits.quick_tray_btn = Some(Rect::new(rx + wp_w, area.y, quick_w, 1));
        app.hits.quit_btn = Some(Rect::new(rx + tray_w - quit_w, area.y, quit_w, 1));
        frame.render_widget(Paragraph::new(tray), Rect::new(rx, area.y, tray_w, 1));
        rx
    } else {
        let rx = area.x + area.width.saturating_sub(quit_w);
        app.hits.quit_btn = Some(Rect::new(rx, area.y, quit_w, 1));
        frame.render_widget(
            Paragraph::new(Span::styled(
                quit_lbl,
                Style::default().fg(pal.fg_dim).bg(pal.topbar_bg),
            )),
            Rect::new(rx, area.y, quit_w, 1),
        );
        rx
    };

    if let Some(focused) = app.current_ws().focused {
        let title = app.app_title(focused);
        let title_shown: String = title.chars().take(40).collect();
        let tw = (Span::raw(&title_shown).width() as u16).saturating_add(4);
        let cx = area.x + area.width.saturating_sub(tw) / 2;
        if cx > x.saturating_add(1) && cx.saturating_add(tw) < tray_rx.saturating_sub(1) {
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled("● ", Style::default().fg(theme::GREEN).bg(theme::palette().topbar_bg)),
                    Span::styled(
                        title_shown,
                        Style::default()
                            .fg(theme::palette().fg)
                            .bg(theme::palette().topbar_bg)
                            .add_modifier(Modifier::BOLD),
                    ),
                ])),
                Rect::new(cx, area.y, tw, 1),
            );
        }
    }
}

fn draw_desktop_windows(frame: &mut Frame, app: &mut App, area: Rect) {
    let visible: Vec<(AppId, Option<Rect>, bool)> = app
        .current_ws()
        .visible_windows()
        .into_iter()
        .map(|w| (w.id, w.rect, w.maximized))
        .collect();

    if visible.is_empty() {
        return;
    }

    let focused_id = app.current_ws().focused;

    for (idx, (id, saved_rect, maximized)) in visible.into_iter().enumerate() {
        let rect = if maximized {
            Rect::new(area.x + 1, area.y, area.width.saturating_sub(2), area.height)
        } else {
            let r = saved_rect.unwrap_or_else(|| default_floating_rect(idx, area));
            let max_w = area.width.saturating_sub(2).max(1);
                    let w = r.width.max(24).min(max_w);
            let max_h = area.height.max(1);
                    let h = r.height.max(8).min(max_h);
            let x = r.x.clamp(area.x, area.x + area.width.saturating_sub(w));
            let y = r.y.clamp(area.y, area.y + area.height.saturating_sub(h));
            let clamped = Rect::new(x, y, w, h);
            if let Some(ws_win) = app.current_ws_mut().windows.iter_mut().find(|w| w.id == id) {
                ws_win.rect = Some(clamped);
            }
            clamped
        };

        let has_modal = app.active_modal().is_some();
        let is_focused = focused_id == Some(id) && !has_modal;
        draw_single_window(frame, app, id, rect, is_focused, maximized);
    }
}

fn draw_single_window(
    frame: &mut Frame,
    app: &mut App,
    id: AppId,
    rect: Rect,
    is_focused: bool,
    maximized: bool,
) {
    let title = app.app_window_title(id);
    let mut chrome = theme::draw_os_window(frame, rect, &title, is_focused, maximized);
    if id == AppId::BuiltIn(crate::app::BuiltInApp::Code) && chrome.titlebar_drag.width >= 20 {
        let sw_lbl = if app.code_picker_open { " ✕ Picker " } else { " ⇄ Switch " };
        let sw_w = sw_lbl.chars().count() as u16;
        let sw_x = chrome.titlebar_drag.x + chrome.titlebar_drag.width.saturating_sub(sw_w + 1);
        let sw_rect = Rect::new(sw_x, chrome.titlebar_drag.y, sw_w, 1);
        let pal = theme::palette();
        frame.render_widget(
            Paragraph::new(Span::styled(
                sw_lbl,
                if app.code_picker_open {
                    Style::default().bg(pal.pill_bg).fg(pal.pill_fg).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().bg(pal.keycap_bg).fg(pal.fg_dim)
                },
            )),
            sw_rect,
        );
        app.hits.code_switch_btn = Some(sw_rect);
        chrome.titlebar_drag.width = chrome.titlebar_drag.width.saturating_sub(sw_w + 2);
    }

    app.hits.windows.push(WindowHit {
        id: Some(id),
        rect: chrome.frame,
        inner: chrome.inner,
        titlebar_drag: chrome.titlebar_drag,
        min_btn: chrome.min_btn,
        max_btn: chrome.max_btn,
        close_btn: chrome.close_btn,
        resize_handle: chrome.resize_handle,
    });

    windows::draw_app_content(frame, app, id, chrome.inner, is_focused);
}

fn draw_bottom_dock(frame: &mut Frame, app: &mut App, area: Rect) {
    if area.height < 3 || area.width < 16 {
        return;
    }
    let dock_ids = app.dock_apps();
    let mut items_w: u16 = 2;
    let labels: Vec<(AppId, String)> = dock_ids
        .into_iter()
        .map(|id| {
            let short_title: String = app.app_title(id).chars().take(20).collect();
            let lbl = format!(" {short_title} ");
            let lw = (Span::raw(&lbl).width().min(36) as u16).saturating_add(2);
            items_w = items_w.saturating_add(lw);
            (id, lbl)
        })
        .collect();
    items_w = items_w.saturating_add(3 + 10 + 1);

    let dock_w = items_w.min(area.width.saturating_sub(2));
    let dock_x = area.x + (area.width.saturating_sub(dock_w)) / 2;
    let dock_rect = Rect::new(dock_x, area.y, dock_w, 3);

    let b_sh = Rect::new(dock_rect.x + 1, dock_rect.y + 3, dock_rect.width, 1);
    if b_sh.y < area.y + area.height {
        frame.render_widget(Clear, b_sh);
        frame.render_widget(Block::default().style(Style::default().bg(theme::WIN_SHADOW)), b_sh);
    }

    frame.render_widget(Clear, dock_rect);
    frame.render_widget(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(theme::palette().dock_border))
            .style(Style::default().bg(theme::palette().dock_bg)),
        dock_rect,
    );

    let mut cx = dock_rect.x + 2;
    let cy = dock_rect.y + 1;
    let open_ws = app.current_ws().clone();

    for (id, label) in labels {
        let w = Span::raw(&label).width().min(36) as u16;
        if cx.saturating_add(w).saturating_add(12) > dock_rect.x.saturating_add(dock_rect.width) {
            break;
        }
        let is_open = open_ws.windows.iter().any(|w| w.id == id);
        let is_focused = open_ws.focused == Some(id)
            && open_ws
                .windows
                .iter()
                .any(|w| w.id == id && !w.minimized);

        let rect = Rect::new(cx, cy, w, 1);
        app.hits.dock_apps.push((rect, id));

        let style = if is_focused {
            Style::default()
                .bg(theme::palette().pill_bg)
                .fg(theme::palette().pill_fg)
                .add_modifier(Modifier::BOLD)
        } else if is_open {
            Style::default()
                .bg(theme::palette().dock_bg)
                .fg(theme::palette().fg)
        } else {
            Style::default().bg(theme::palette().dock_bg).fg(theme::palette().fg_dim)
        };

        frame.render_widget(Paragraph::new(Span::styled(label, style)), rect);

        if is_open {
            let dot_x = cx + w / 2;
            frame.render_widget(
                Paragraph::new(Span::styled(
                    "•",
                    Style::default()
                        .fg(if is_focused { theme::palette().fg } else { theme::GREEN })
                        .bg(theme::palette().dock_bg),
                )),
                Rect::new(dot_x, dock_rect.y + 2, 1, 1),
            );
        }

        cx += w + 2;
    }

    frame.render_widget(
        Paragraph::new(Span::styled(
            "│",
            Style::default().fg(theme::palette().dock_border).bg(theme::palette().dock_bg),
        )),
        Rect::new(cx, cy, 1, 1),
    );
    cx += 2;

    if cx.saturating_add(8) < dock_rect.x.saturating_add(dock_rect.width) {
        let launcher_rect = Rect::new(cx, cy, 8, 1);
        app.hits.dock_launcher = Some(launcher_rect);
        let launcher_style = if app.launcher_open {
            Style::default()
                .bg(theme::palette().pill_bg)
                .fg(theme::palette().pill_fg)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .bg(theme::palette().keycap_bg)
                .fg(theme::palette().fg_dim)
        };
        frame.render_widget(
            Paragraph::new(Span::styled(" ⊞ Apps ", launcher_style)),
            launcher_rect,
        );
    }
}
