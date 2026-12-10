use anyhow::Result;
use crossterm::event::{MouseButton, MouseEventKind};
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::Frame;
use std::io::{Read, Write};
use std::sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex};
use std::thread;

pub struct PtyTerminal {
    master: Box<dyn MasterPty + Send>,
    child: Option<Box<dyn Child + Send + Sync>>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    parser: Arc<Mutex<vt100::Parser>>,
    cols: u16,
    rows: u16,
    scrollback_len: usize,
    reaped: bool,
    last_exit_success: Option<bool>,
    dirty: Arc<AtomicBool>,
}

#[cfg(test)]
pub(crate) type RecordedPtyWrites = Arc<Mutex<Vec<u8>>>;

#[cfg(unix)]
unsafe extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
    fn getpgid(pid: i32) -> i32;
    fn getpgrp() -> i32;
}

impl Drop for PtyTerminal {
    fn drop(&mut self) {
        if !self.reaped {
            if let Some(mut child) = self.child.take() {
                #[cfg(unix)]
                if let Some(pid) = child.process_id()
                    && pid > 1 && pid <= i32::MAX as u32 {
                        let ipid = pid as i32;
                        unsafe {
                            let pgid = getpgid(ipid);
                            if pgid == ipid && pgid != getpgrp() {
                                kill(-pgid, 1);
                                kill(-pgid, 9);
                            }
                        }
                    }
                let _ = child.kill();
                let mut exited = false;
                for _ in 0..8 {
                    if matches!(child.try_wait(), Ok(Some(_)) | Err(_)) {
                        exited = true;
                        break;
                    }
                    thread::sleep(std::time::Duration::from_millis(5));
                }
                if !exited {
                    thread::spawn(move || {
                        let _ = child.wait();
                    });
                }
            }
            self.reaped = true;
        }
    }
}

impl PtyTerminal {
    /// Exercise the real paste/write path without starting a shell or reader thread.
    #[cfg(test)]
    pub(crate) fn recording_for_test(bracketed_paste: bool) -> (Self, RecordedPtyWrites) {
        struct RecordingWriter(RecordedPtyWrites);

        impl Write for RecordingWriter {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0
                    .lock()
                    .expect("recording writer lock")
                    .extend_from_slice(bytes);
                Ok(bytes.len())
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 24,
                cols: 80,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("allocate test PTY without a child process");
        let writes = Arc::new(Mutex::new(Vec::new()));
        let mut parser = vt100::Parser::new(24, 80, 0);
        if bracketed_paste {
            parser.process(b"\x1b[?2004h");
        }
        let terminal = Self {
            master: pair.master,
            child: None,
            writer: Arc::new(Mutex::new(Box::new(RecordingWriter(Arc::clone(&writes))))),
            parser: Arc::new(Mutex::new(parser)),
            cols: 80,
            rows: 24,
            scrollback_len: 0,
            reaped: true,
            last_exit_success: None,
            dirty: Arc::new(AtomicBool::new(false)),
        };
        (terminal, writes)
    }

    pub fn spawn(
        program: &str,
        args: &[&str],
        extra_env: &[(&str, &str)],
        cols: u16,
        rows: u16,
        initial_cmd: Option<&str>,
    ) -> Result<Self> {
        Self::spawn_with_scrollback(program, args, extra_env, cols, rows, initial_cmd, 0)
    }

    pub fn spawn_with_scrollback(
        program: &str,
        args: &[&str],
        extra_env: &[(&str, &str)],
        cols: u16,
        rows: u16,
        initial_cmd: Option<&str>,
        scrollback_len: usize,
    ) -> Result<Self> {
        let cols = cols.clamp(10, 500);
        let rows = rows.clamp(4, 200);
        let pty_system = native_pty_system();
        let pair = pty_system.openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })?;

        let mut cmd = CommandBuilder::new(program);
        if let Ok(cwd) = std::env::current_dir() {
            cmd.cwd(cwd);
        }
        for arg in args {
            cmd.arg(arg);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        if let Ok(home) = std::env::var("HOME")
            && std::path::Path::new(&home).is_absolute()
                && !home.contains(':')
                && !home.contains('\0')
            {
                let hx_rt = format!("{home}/.local/share/helix/runtime");
                if std::path::Path::new(&hx_rt).is_dir() {
                    cmd.env("HELIX_RUNTIME", hx_rt);
                }
                let path = std::env::var("PATH").unwrap_or_default();
                let extra = format!(
                    "{home}/.local/bin:{home}/.cargo/bin:{home}/.bun/bin:{home}/go/bin:{home}/.opencode/bin:{home}/.npm-global/bin"
                );
                let new_path = if path.is_empty() {
                    format!("{extra}:/usr/bin:/bin")
                } else {
                    format!("{extra}:{path}")
                };
                cmd.env("PATH", new_path);
            }
        let mut child = pair.slave.spawn_command(cmd)?;

        let mut reader = match pair.master.try_clone_reader() {
            Ok(r) => r,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
        };
        let writer = match pair.master.take_writer() {
            Ok(w) => Arc::new(Mutex::new(w)),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
        };
        let parser = Arc::new(Mutex::new(vt100::Parser::new(rows, cols, scrollback_len)));
        let dirty = Arc::new(AtomicBool::new(true));
        let dirty_bg = Arc::clone(&dirty);

        let parser_bg = Arc::clone(&parser);
        let writer_bg = Arc::downgrade(&writer);

        thread::spawn(move || {
            let mut buf = [0u8; 8192];
            let mut last_reply = std::time::Instant::now()
                .checked_sub(std::time::Duration::from_secs(1))
                .unwrap_or_else(std::time::Instant::now);
            loop {
                match reader.read(&mut buf) {
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let chunk = &buf[..n];
                        let want_da1 = chunk.windows(3).any(|w| w == b"\x1b[c")
                            || chunk.windows(4).any(|w| w == b"\x1b[0c");
                        let dsr_reply = if let Ok(mut p) = parser_bg.lock() {
                            p.process(chunk);
                            dirty_bg.store(true, Ordering::Release);
                            if chunk.windows(4).any(|w| w == b"\x1b[6n") {
                                let (r, c) = p.screen().cursor_position();
                                Some(format!("\x1b[{};{}R", r.saturating_add(1), c.saturating_add(1)))
                            } else {
                                None
                            }
                        } else {
                            None
                        };
                        if (want_da1 || dsr_reply.is_some())
                            && last_reply.elapsed() >= std::time::Duration::from_millis(250)
                            && let Some(w_arc) = writer_bg.upgrade()
                                && let Ok(mut w) = w_arc.try_lock() {
                                    last_reply = std::time::Instant::now();
                                    if want_da1 {
                                        let _ = w.write_all(b"\x1b[?62;c");
                                    }
                                    if let Some(reply) = dsr_reply {
                                        let _ = w.write_all(reply.as_bytes());
                                    }
                                    let _ = w.flush();
                                }
                    }
                }
            }
        });

        if let Some(init) = initial_cmd
            && let Ok(mut w) = writer.lock() {
                let _ = w.write_all(init.as_bytes());
                let _ = w.write_all(b"\r");
                let _ = w.flush();
            }

        Ok(Self {
            master: pair.master,
            child: Some(child),
            writer,
            parser,
            cols,
            rows,
            scrollback_len,
            reaped: false,
            last_exit_success: None,
            dirty,
        })
    }

    pub fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::AcqRel)
    }

    pub fn scrollback_offset(&self) -> usize {
        self.parser
            .lock()
            .map(|p| p.screen().scrollback())
            .unwrap_or(0)
    }

    pub fn set_scrollback(&mut self, rows: usize) {
        if let Ok(mut p) = self.parser.lock() {
            p.set_scrollback(rows.min(self.scrollback_len));
            self.dirty.store(true, Ordering::Release);
        }
    }

    pub fn scroll_up(&mut self, lines: usize) {
        let cur = self.scrollback_offset();
        self.set_scrollback(cur.saturating_add(lines));
    }

    pub fn scroll_down(&mut self, lines: usize) {
        let cur = self.scrollback_offset();
        self.set_scrollback(cur.saturating_sub(lines));
    }

    pub fn reset_scrollback(&mut self) {
        if self.scrollback_offset() > 0 {
            self.set_scrollback(0);
        }
    }

    pub fn mouse_protocol_active(&self) -> bool {
        self.parser
            .lock()
            .map(|p| p.screen().mouse_protocol_mode() != vt100::MouseProtocolMode::None)
            .unwrap_or(false)
    }

    /// Scan scrollback history for case-insensitive occurrences of `query`.
    /// Returns unique scrollback offsets (newest-first) where `query` appears.
    pub fn find_in_scrollback(&self, query: &str) -> Vec<usize> {
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return Vec::new();
        }
        let Ok(mut p) = self.parser.lock() else {
            return Vec::new();
        };
        let saved = p.screen().scrollback();
        let (rows, _) = p.screen().size();
        let step = rows.max(1) as usize;
        let mut matches = Vec::new();
        let mut offset = 0usize;
        let mut prev_actual = usize::MAX;

        loop {
            p.set_scrollback(offset);
            let actual = p.screen().scrollback();
            if actual == prev_actual {
                break;
            }
            prev_actual = actual;
            let page_text = p.screen().contents().to_lowercase();
            if page_text.contains(&needle) {
                matches.push(actual);
                if matches.len() >= 128 {
                    break;
                }
            }
            if offset >= self.scrollback_len {
                break;
            }
            offset = offset.saturating_add(step).min(self.scrollback_len);
        }

        p.set_scrollback(saved);
        matches
    }

    /// Extract visible screen text between two (col, row) coordinates (inclusive).
    pub fn extract_text_range(&self, start: (u16, u16), end: (u16, u16)) -> String {
        let Ok(p) = self.parser.lock() else {
            return String::new();
        };
        extract_screen_range(p.screen(), start, end)
    }

    /// Extract all non-empty visible lines from the current viewport.
    pub fn visible_text(&self) -> String {
        let Ok(p) = self.parser.lock() else {
            return String::new();
        };
        p.screen().contents()
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let c = cols.clamp(10, 500);
        let r = rows.clamp(4, 200);
        if c == self.cols && r == self.rows {
            return;
        }
        self.cols = c;
        self.rows = r;
        let _ = self.master.resize(PtySize {
            rows: r,
            cols: c,
            pixel_width: 0,
            pixel_height: 0,
        });
        if let Ok(mut p) = self.parser.lock() {
            p.set_size(r, c);
        }
    }

    pub fn application_cursor(&self) -> bool {
        self.parser
            .lock()
            .map(|p| p.screen().application_cursor())
            .unwrap_or(false)
    }

    pub fn has_exited(&mut self) -> bool {
        if self.reaped {
            return true;
        }
        if let Some(ref mut child) = self.child {
            if let Ok(Some(status)) = child.try_wait() {
                self.reaped = true;
                self.last_exit_success = Some(status.success());
                return true;
            }
            false
        } else {
            self.reaped = true;
            true
        }
    }

    pub fn exit_success(&mut self) -> Option<bool> {
        let _ = self.has_exited();
        self.last_exit_success
    }

    pub fn paste_text(&mut self, text: &str) {
        let safe = sanitize_paste_payload(text);
        let bracketed = self
            .parser
            .lock()
            .map(|p| p.screen().bracketed_paste())
            .unwrap_or(false);
        if bracketed {
            let wrapped = format!("\x1b[200~{safe}\x1b[201~");
            self.write_bytes(wrapped.as_bytes());
        } else {
            self.write_bytes(safe.as_bytes());
        }
    }

    pub fn write_bytes(&mut self, bytes: &[u8]) {
        if let Ok(mut w) = self.writer.lock() {
            let _ = w.write_all(bytes);
            let _ = w.flush();
        }
    }

    /// Forward translated mouse events respecting the embedded app's protocol mode and encoding.
    pub fn send_mouse(&mut self, kind: MouseEventKind, local_col: u16, local_row: u16) {
        let (mode, enc) = self
            .parser
            .lock()
            .map(|p| {
                let s = p.screen();
                (s.mouse_protocol_mode(), s.mouse_protocol_encoding())
            })
            .unwrap_or((
                vt100::MouseProtocolMode::None,
                vt100::MouseProtocolEncoding::Default,
            ));
        if mode == vt100::MouseProtocolMode::None {
            return;
        }
        if matches!(kind, MouseEventKind::Up(_)) && mode == vt100::MouseProtocolMode::Press {
            return;
        }
        if matches!(kind, MouseEventKind::Drag(_))
            && !matches!(
                mode,
                vt100::MouseProtocolMode::ButtonMotion | vt100::MouseProtocolMode::AnyMotion
            )
        {
            return;
        }
        let x = local_col.saturating_add(1).min(self.cols);
        let y = local_row.saturating_add(1).min(self.rows);
        let (cb, is_release): (u8, bool) = match kind {
            MouseEventKind::Down(MouseButton::Left) => (0, false),
            MouseEventKind::Up(MouseButton::Left) => (0, true),
            MouseEventKind::Down(MouseButton::Right) => (2, false),
            MouseEventKind::Up(MouseButton::Right) => (2, true),
            MouseEventKind::Drag(MouseButton::Left) => (32, false),
            MouseEventKind::ScrollUp => (64, false),
            MouseEventKind::ScrollDown => (65, false),
            _ => return,
        };
        match enc {
            vt100::MouseProtocolEncoding::Sgr => {
                let term_ch = if is_release { 'm' } else { 'M' };
                let seq = format!("\x1b[<{cb};{x};{y}{term_ch}");
                self.write_bytes(seq.as_bytes());
            }
            vt100::MouseProtocolEncoding::Default if x <= 223 && y <= 223 => {
                let b = if is_release { 3u8 } else { cb };
                let bytes = [
                    0x1b,
                    b'[',
                    b'M',
                    b.saturating_add(32),
                    (x as u8).saturating_add(32),
                    (y as u8).saturating_add(32),
                ];
                self.write_bytes(&bytes);
            }
            _ => {}
        }
    }

    /// Render the vt100 screen with refined truecolor/ANSI styles directly into a ratatui Frame.
    pub fn render(&mut self, frame: &mut Frame, area: Rect, default_fg: Color, default_bg: Color, focused: bool) {
        self.render_with_overlay(frame, area, default_fg, default_bg, focused, None, None);
    }

    /// Render the vt100 screen with optional copy-selection highlight and search-match highlight.
    #[allow(clippy::too_many_arguments)]
    pub fn render_with_overlay(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        default_fg: Color,
        default_bg: Color,
        focused: bool,
        selection: Option<((u16, u16), (u16, u16))>,
        search_query: Option<&str>,
    ) {
        self.resize(area.width, area.height);
        let Ok(p) = self.parser.lock() else {
            return;
        };
        let screen = p.screen();
        let buf = frame.buffer_mut();
        let norm_sel = selection.map(|(a, b)| normalize_selection(a, b));
        let needle = search_query
            .map(|q| q.trim().to_lowercase())
            .filter(|q| !q.is_empty());

        for row in 0..area.height {
            let mut match_cols: Vec<bool> = Vec::new();
            if let Some(ref q) = needle {
                let mut line_chars = Vec::with_capacity(area.width as usize);
                for c in 0..area.width {
                    let ch = screen
                        .cell(row, c)
                        .and_then(|cell| cell.contents().chars().next())
                        .unwrap_or(' ');
                    line_chars.push(ch.to_lowercase().next().unwrap_or(ch));
                }
                let q_chars: Vec<char> = q.chars().collect();
                match_cols.resize(area.width as usize, false);
                if !q_chars.is_empty() && line_chars.len() >= q_chars.len() {
                    for start_c in 0..=line_chars.len() - q_chars.len() {
                        if line_chars[start_c..start_c + q_chars.len()] == q_chars[..] {
                            for m in &mut match_cols[start_c..start_c + q_chars.len()] {
                                *m = true;
                            }
                        }
                    }
                }
            }

            for col in 0..area.width {
                let Some(cell) = screen.cell(row, col) else {
                    continue;
                };
                if cell.is_wide_continuation() {
                    if let Some(dst) = buf.cell_mut((area.x + col, area.y + row)) {
                        dst.set_skip(true);
                    }
                    continue;
                }
                let mut fg = map_vt_color(cell.fgcolor(), default_fg);
                let mut bg = map_vt_color(cell.bgcolor(), default_bg);
                if cell.inverse() {
                    std::mem::swap(&mut fg, &mut bg);
                }

                let is_selected = norm_sel.is_some_and(|(s, e)| cell_in_selection(col, row, s, e));
                let is_match = match_cols.get(col as usize).copied().unwrap_or(false);
                if is_selected {
                    fg = Color::Rgb(16, 18, 22);
                    bg = Color::Rgb(148, 198, 208);
                } else if is_match {
                    fg = Color::Rgb(16, 18, 22);
                    bg = Color::Rgb(232, 198, 134);
                }

                let mut style = Style::default().fg(fg).bg(bg);
                if cell.bold() {
                    style = style.add_modifier(Modifier::BOLD);
                }
                if cell.italic() {
                    style = style.add_modifier(Modifier::ITALIC);
                }
                if cell.underline() {
                    style = style.add_modifier(Modifier::UNDERLINED);
                }

                let contents = cell.contents();
                let symbol = if contents.is_empty() || (cell.is_wide() && col + 1 >= area.width) {
                    " "
                } else {
                    &contents
                };
                if let Some(dst) = buf.cell_mut((area.x + col, area.y + row)) {
                    dst.set_symbol(symbol).set_style(style);
                }
            }
        }
        if focused && screen.scrollback() == 0 && !screen.hide_cursor() && area.width > 0 && area.height > 0 {
            let (cr, cc) = screen.cursor_position();
            let cx = area.x + cc.min(area.width - 1);
            let cy = area.y + cr.min(area.height - 1);
            frame.set_cursor_position((cx, cy));
        }
    }
}

fn map_vt_color(c: vt100::Color, fallback: Color) -> Color {
    match c {
        vt100::Color::Default => fallback,
        vt100::Color::Idx(0) => Color::Rgb(20, 22, 27),
        vt100::Color::Idx(1) => Color::Rgb(214, 112, 118),
        vt100::Color::Idx(2) => Color::Rgb(112, 186, 144),
        vt100::Color::Idx(3) => Color::Rgb(216, 180, 112),
        vt100::Color::Idx(4) => Color::Rgb(124, 152, 198),
        vt100::Color::Idx(5) => Color::Rgb(168, 148, 198),
        vt100::Color::Idx(6) => Color::Rgb(126, 178, 188),
        vt100::Color::Idx(7) => Color::Rgb(216, 220, 228),
        vt100::Color::Idx(8) => Color::Rgb(96, 102, 114),
        vt100::Color::Idx(9) => Color::Rgb(228, 132, 138),
        vt100::Color::Idx(10) => Color::Rgb(136, 206, 164),
        vt100::Color::Idx(11) => Color::Rgb(232, 198, 134),
        vt100::Color::Idx(12) => Color::Rgb(148, 176, 220),
        vt100::Color::Idx(13) => Color::Rgb(188, 168, 218),
        vt100::Color::Idx(14) => Color::Rgb(148, 198, 208),
        vt100::Color::Idx(15) => Color::Rgb(242, 245, 250),
        vt100::Color::Idx(i) => Color::Indexed(i),
        vt100::Color::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

fn normalize_selection(a: (u16, u16), b: (u16, u16)) -> ((u16, u16), (u16, u16)) {
    if (a.1, a.0) <= (b.1, b.0) {
        (a, b)
    } else {
        (b, a)
    }
}

fn cell_in_selection(col: u16, row: u16, start: (u16, u16), end: (u16, u16)) -> bool {
    let pos = (row, col);
    let s = (start.1, start.0);
    let e = (end.1, end.0);
    pos >= s && pos <= e
}

fn extract_screen_range(screen: &vt100::Screen, start: (u16, u16), end: (u16, u16)) -> String {
    let ((sc, sr), (ec, er)) = normalize_selection(start, end);
    let (rows, cols) = screen.size();
    if rows == 0 || cols == 0 {
        return String::new();
    }
    let sr = sr.min(rows.saturating_sub(1));
    let er = er.min(rows.saturating_sub(1));
    let mut out_lines = Vec::new();
    for r in sr..=er {
        let c0 = if r == sr { sc } else { 0 };
        let c1 = if r == er {
            ec.min(cols.saturating_sub(1))
        } else {
            cols.saturating_sub(1)
        };
        let mut line = String::new();
        for c in c0..=c1 {
            if let Some(cell) = screen.cell(r, c) {
                if cell.is_wide_continuation() {
                    continue;
                }
                let txt = cell.contents();
                if txt.is_empty() {
                    line.push(' ');
                } else {
                    line.push_str(&txt);
                }
            }
        }
        out_lines.push(line.trim_end().to_string());
    }
    out_lines.join("\n").trim_end().to_string()
}

pub fn sanitize_paste_payload(text: &str) -> String {
    text.chars()
        .filter(|&c| {
            if c == '\x1b' || c == '\u{009b}' {
                return false;
            }
            if c.is_control() && !matches!(c, '\t' | '\n' | '\r') {
                return false;
            }
            true
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_paste_blocks_nested_bracketed_paste_and_c1() {
        let nested = "hello\x1b[20\x1b[201~1~world\u{009b}201~!\n\t";
        let clean = sanitize_paste_payload(nested);
        assert!(!clean.contains('\x1b'));
        assert!(!clean.contains('\u{009b}'));
        assert!(clean.contains("hello"));
        assert!(clean.ends_with("\n\t"));
    }

    #[test]
    fn extract_screen_range_handles_reversed_and_multiline_selection() {
        let mut parser = vt100::Parser::new(4, 20, 100);
        parser.process(b"hello world\r\nsecond line here");
        let single = extract_screen_range(parser.screen(), (10, 0), (6, 0));
        assert_eq!(single, "world");
        let multi = extract_screen_range(parser.screen(), (6, 0), (5, 1));
        assert_eq!(multi, "world\nsecond");
    }
}
