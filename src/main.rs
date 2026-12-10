#![allow(clippy::collapsible_if)]
mod app;
mod cli;
mod config;
mod git;
mod notifications;
mod project;
mod pty_term;
mod session;
mod store;
mod sysinfo;
mod theme;
mod ui;

use anyhow::Result;
use app::App;
use clap::Parser;
use cli::{Cli, Commands};
use crossterm::event::{self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, Event, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, BeginSynchronizedUpdate, EndSynchronizedUpdate,
    EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use std::env;
use std::io::{self, IsTerminal, Write};

fn write_stdout_line(line: &str) -> Result<()> {
    let mut out = io::stdout().lock();
    match writeln!(out, "{line}") {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        Err(e) => Err(e.into()),
    }
}

fn write_stderr_line(line: &str) {
    let mut err = io::stderr().lock();
    let _ = writeln!(err, "{line}");
}
use std::time::{Duration, Instant};

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn tune_allocator() {
    // Prevent glibc from reserving a 64 MB virtual arena per spawned PTY/helper thread,
    // which otherwise inflates VIRT/VmSize to 140–200+ MB even when RSS is ~6 MB.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
    }
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
fn tune_allocator() {}

fn main() -> Result<()> {
    tune_allocator();
    let cli = match Cli::try_parse() {
        Ok(c) => c,
        Err(e) => {
            use clap::error::ErrorKind;
            if matches!(e.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion) {
                e.exit();
            }
            let rendered = e.render().to_string();
            for line in rendered.lines() {
                write_stderr_line(&notifications::sanitize_terminal_line(line));
            }
            std::process::exit(e.exit_code());
        }
    };
    match cli.command {
        None => run_os(None, false),
        Some(Commands::Start { workspace, fresh }) => run_os(workspace, fresh),
        Some(Commands::Init { force }) => run_init(force),
        Some(Commands::InitProject { force }) => {
            let cwd = env::current_dir()?;
            let path = project::write_starter_recipe(&cwd, force)?;
            let clean = notifications::sanitize_ipc_text(&path.to_string_lossy());
            write_stdout_line(&format!("Created project workspace recipe at {clean}"))
        }
        Some(Commands::Notify { title, body }) => {
            notifications::enqueue_notification(&title, &body)?;
            Ok(())
        }
        Some(Commands::Clip { text }) => {
            notifications::enqueue_clipboard(&text)?;
            Ok(())
        }
        Some(Commands::Update { skip_verify }) => run_update(skip_verify),
        Some(Commands::Doctor) => run_doctor(),
    }
}

fn run_update(skip_verify: bool) -> Result<()> {
    let mut cmd = notifications::self_update_command();
    if let Some(dir) = notifications::resolve_update_install_dir() {
        cmd.env("TERMOS_INSTALL_DIR", dir);
    }
    if skip_verify {
        cmd.env("TERMOS_SKIP_VERIFY", "1");
    }
    let status = cmd.status()?;
    if !status.success() {
        anyhow::bail!("TermOS update failed (exit status {:?})", status.code());
    }
    Ok(())
}

fn run_init(force: bool) -> Result<()> {
    let path = config::config_path()?;
    let clean_path = notifications::sanitize_ipc_text(&path.to_string_lossy());
    match std::fs::symlink_metadata(&path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.file_type().is_file() {
                anyhow::bail!("Refusing to write config through symlink or non-regular file {clean_path}");
            }
            if !force {
                anyhow::bail!("Config already exists at {clean_path} (use --force to overwrite)");
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let mut cfg = config::TermosConfig::default();
    cfg.sanitize();
    if !force {
        if let Some(parent) = path.parent() {
            config::ensure_private_dir(parent, parent)?;
        }
        let body = toml::to_string_pretty(&cfg)?;
        #[cfg(unix)]
        use std::os::unix::fs::OpenOptionsExt;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        opts.mode(0o600);
        match opts.open(&path) {
            Ok(mut f) => {
                if let Err(e) = f.write_all(body.as_bytes()).and_then(|_| f.sync_all()) {
                    let _ = std::fs::remove_file(&path);
                    return Err(e.into());
                }
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                anyhow::bail!("Config already exists at {clean_path} (use --force to overwrite)");
            }
            Err(e) => return Err(e.into()),
        }
    } else {
        config::save_config(&path, &cfg)?;
    }
    write_stdout_line(&format!("Initialized termos config at {clean_path}"))
}

fn run_doctor() -> Result<()> {
    let cfg_path = config::config_path()?;
    let env_display = |key: &str, fallback: &str| -> String {
        let raw = env::var_os(key)
            .map(|v| v.to_string_lossy().into_owned())
            .unwrap_or_default();
        let clean = notifications::sanitize_ipc_text(&raw);
        if clean.is_empty() {
            fallback.to_string()
        } else {
            clean.chars().take(256).collect()
        }
    };
    let colorterm = env_display("COLORTERM", "unset");
    let term = env_display("TERM", "unknown");
    let shell = env_display("SHELL", "/bin/bash");
    let ssh = env::var_os("SSH_CONNECTION").is_some_and(|v| !v.is_empty());

    write_stdout_line(&format!("termos doctor  (v{})", env!("CARGO_PKG_VERSION")))?;
    write_stdout_line("────────────────────────────────────────────────────────────────")?;
    write_stdout_line(&format!("  {:14}  {:10}  DETAIL", "COMPONENT", "STATUS"))?;
    write_stdout_line(&format!(
        "  {:14}  {:10}  {}",
        "SSH Desktop",
        if ssh { "Active" } else { "Ready" },
        if ssh {
            "Running over SSH (zero-port TUI desktop)"
        } else {
            "Local terminal (also works natively over SSH)"
        }
    ))?;
    write_stdout_line(&format!(
        "  {:14}  {:10}  {}",
        "Truecolor",
        if colorterm.contains("truecolor") || colorterm.contains("24bit") {
            "Ready"
        } else {
            "Check"
        },
        colorterm
    ))?;
    write_stdout_line(&format!("  {:14}  {:10}  {}", "Terminal", "Ready", term))?;
    write_stdout_line(&format!("  {:14}  {:10}  {}", "Shell", "Ready", shell))?;
    let (cfg_status, mouse_enabled) = match std::fs::symlink_metadata(&cfg_path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            ("Default", config::TermosConfig::default().general.mouse_enabled)
        }
        Err(_) => ("Invalid", config::TermosConfig::default().general.mouse_enabled),
        Ok(meta) if meta.file_type().is_symlink() || !meta.file_type().is_file() => {
            ("Invalid", config::TermosConfig::default().general.mouse_enabled)
        }
        Ok(_) => match config::load_config_readonly(&cfg_path) {
            Ok(c) => ("Valid", c.general.mouse_enabled),
            Err(_) => ("Invalid", config::TermosConfig::default().general.mouse_enabled),
        },
    };
    write_stdout_line(&format!(
        "  {:14}  {:10}  SGR mouse capture + PTY passthrough",
        "Mouse Input",
        if mouse_enabled { "Enabled" } else { "Disabled" }
    ))?;
    write_stdout_line(&format!(
        "  {:14}  {:10}  portable-pty + vt100",
        "Embedded PTY", "Ready"
    ))?;
    write_stdout_line(&format!(
        "  {:14}  {:10}  {}",
        "Config",
        cfg_status,
        notifications::sanitize_ipc_text(&cfg_path.to_string_lossy())
            .chars()
            .take(256)
            .collect::<String>()
    ))?;
    write_stdout_line("────────────────────────────────────────────────────────────────")
}

fn restore_terminal(mouse_enabled: bool) {
    ui::wallpaper::clear_kitty_graphics_wallpaper();
    let _ = disable_raw_mode();
    let mut out = io::stdout();
    if mouse_enabled {
        let _ = execute!(
            out,
            LeaveAlternateScreen,
            DisableMouseCapture,
            DisableBracketedPaste,
            crossterm::cursor::Show
        );
    } else {
        let _ = execute!(
            out,
            LeaveAlternateScreen,
            DisableBracketedPaste,
            crossterm::cursor::Show
        );
    }
}

struct TerminalGuard {
    mouse_enabled: bool,
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal(self.mouse_enabled);
    }
}

fn run_os(initial_workspace: Option<usize>, fresh: bool) -> Result<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        anyhow::bail!("termos start requires an interactive terminal (TTY)");
    }
    let (cfg, config_err) = match config::load_or_init_config() {
        Ok(c) => (c, None),
        Err(e) => {
            let mut def = config::TermosConfig::default();
            def.sanitize();
            (def, Some(e.to_string()))
        }
    };
    let mut app = App::new(&cfg, initial_workspace, fresh)?;
    if let Some(err) = config_err {
        app.config_save_protected = true;
        app.push_toast("Config Error (Defaults Loaded)", err, None, None);
    }

    SHUTDOWN_REQUESTED.store(false, std::sync::atomic::Ordering::SeqCst);
    #[cfg(unix)]
    install_shutdown_signal_handlers();

    let mouse_enabled = cfg.general.mouse_enabled;
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal(mouse_enabled);
        prev_hook(info);
    }));

    enable_raw_mode()?;
    // Never set O_NONBLOCK on fd 0: the flag lives on the open file description
    // shared with the parent shell, so a crash/SIGKILL would leave that shell broken.
    // We already poll() for readiness before every read.
    let _term_guard = TerminalGuard { mouse_enabled };
    let mut stdout = io::stdout();
    if mouse_enabled {
        execute!(stdout, EnterAlternateScreen, EnableMouseCapture, EnableBracketedPaste)?;
    } else {
        execute!(stdout, EnterAlternateScreen, EnableBracketedPaste)?;
    }
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;

    let tick_rate = Duration::from_millis(cfg.general.tick_ms.clamp(50, 5_000));
    let mut last_tick = Instant::now();
    let mut last_wp_frame = Instant::now();
    let mut needs_redraw = true;
    let mut restart_bin: Option<std::path::PathBuf> = None;

    let run_result = (|| -> Result<()> {
        loop {
            if SHUTDOWN_REQUESTED.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            if let Some(bin) = notifications::take_restart_target() {
                restart_bin = Some(bin);
                break;
            }
            if needs_redraw {
                let _ = execute!(terminal.backend_mut(), BeginSynchronizedUpdate);
                let _ = terminal.hide_cursor();
                let draw_res = terminal.draw(|frame| ui::draw(frame, &mut app)).map(|_| ());
                let _ = execute!(terminal.backend_mut(), EndSynchronizedUpdate);
                if let Err(e) = draw_res {
                    if e.kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    if e.kind() == io::ErrorKind::BrokenPipe || e.raw_os_error() == Some(5) {
                        break;
                    }
                    return Err(e.into());
                }
                needs_redraw = false;
            }

            let tick_timeout = tick_rate
                .checked_sub(last_tick.elapsed())
                .unwrap_or_else(|| Duration::from_secs(0));
            let wp_interval = app.wallpaper_frame_interval();
            let timeout = if let Some(interval) = wp_interval {
                let wp_timeout = interval
                    .checked_sub(last_wp_frame.elapsed())
                    .unwrap_or_else(|| Duration::from_secs(0));
                tick_timeout.min(wp_timeout)
            } else {
                tick_timeout
            };

            #[cfg(unix)]
            {
                let mut drained_any = false;
                let mut drain_budget = 0usize;
                while drain_budget < 256 && matches!(event::poll(Duration::ZERO), Ok(true)) {
                    drain_budget += 1;
                    drained_any = true;
                    match event::read() {
                        Ok(Event::Key(key)) if key.kind == KeyEventKind::Press => {
                            app.handle_key(key);
                            needs_redraw = true;
                        }
                        Ok(Event::Mouse(mouse)) => {
                            app.handle_mouse(mouse);
                            needs_redraw = true;
                        }
                        Ok(Event::Paste(text)) => {
                            app.handle_paste(text);
                            needs_redraw = true;
                        }
                        Ok(Event::Resize(_, _)) => needs_redraw = true,
                        Ok(_) => {}
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => break,
                        Err(_) => return Ok(()),
                    }
                    if app.should_quit
                        || SHUTDOWN_REQUESTED.load(std::sync::atomic::Ordering::SeqCst)
                    {
                        break;
                    }
                }
                if !drained_any
                    && !app.should_quit
                    && !SHUTDOWN_REQUESTED.load(std::sync::atomic::Ordering::SeqCst)
                {
                    let max_wait = if app.has_active_pty() { 33 } else { 500 };
                    let wait_ms = timeout.as_micros().div_ceil(1_000).min(max_wait) as i32;
                    match poll_stdin(wait_ms) {
                        StdinPoll::HungUp => break,
                        StdinPoll::Timeout => {}
                        StdinPoll::Ready => {
                            let mut ready_budget = 0usize;
                            while ready_budget < 256 && matches!(event::poll(Duration::ZERO), Ok(true)) {
                                ready_budget += 1;
                                match event::read() {
                                    Ok(Event::Key(key)) if key.kind == KeyEventKind::Press => {
                                        app.handle_key(key);
                                        needs_redraw = true;
                                    }
                                    Ok(Event::Mouse(mouse)) => {
                                        app.handle_mouse(mouse);
                                        needs_redraw = true;
                                    }
                                    Ok(Event::Paste(text)) => {
                                        app.handle_paste(text);
                                        needs_redraw = true;
                                    }
                                    Ok(Event::Resize(_, _)) => needs_redraw = true,
                                    Ok(_) => {}
                                    Err(e) if e.kind() == io::ErrorKind::Interrupted => break,
                                    Err(_) => return Ok(()),
                                }
                                if app.should_quit
                                    || SHUTDOWN_REQUESTED
                                        .load(std::sync::atomic::Ordering::SeqCst)
                                {
                                    break;
                                }
                            }
                        }
                    }
                }
            }
            #[cfg(not(unix))]
            match event::poll(timeout.min(Duration::from_millis(50))) {
                Ok(true) => match event::read() {
                    Ok(Event::Key(key)) if key.kind == KeyEventKind::Press => {
                        app.handle_key(key);
                        needs_redraw = true;
                    }
                    Ok(Event::Mouse(mouse)) => {
                        app.handle_mouse(mouse);
                        needs_redraw = true;
                    }
                    Ok(Event::Paste(text)) => {
                        app.handle_paste(text);
                        needs_redraw = true;
                    }
                    Ok(Event::Resize(_, _)) => needs_redraw = true,
                    Ok(_) => {}
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                },
                Ok(false) => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }

            if app.any_pty_dirty() {
                needs_redraw = true;
            }
            if let Some(interval) = app.wallpaper_frame_interval()
                && last_wp_frame.elapsed() >= interval
            {
                ui::wallpaper::advance_animation_frame();
                last_wp_frame = Instant::now();
                needs_redraw = true;
            }
            if last_tick.elapsed() >= tick_rate {
                app.on_tick();
                last_tick = Instant::now();
                needs_redraw = true;
            }

            if app.should_quit || SHUTDOWN_REQUESTED.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
        }
        Ok(())
    })();

    if !app.should_quit || restart_bin.is_some() {
        session::save_session(&app);
    }
    let forget_terminal = matches!(
        terminal.show_cursor(),
        Err(ref e) if e.kind() == io::ErrorKind::BrokenPipe || e.raw_os_error() == Some(5)
    );
    if forget_terminal {
        std::mem::forget(terminal);
    } else {
        drop(terminal);
    }
    drop(_term_guard);

    #[cfg(unix)]
    if let Some(bin) = restart_bin {
        use std::os::unix::process::CommandExt;
        let err = std::process::Command::new(&bin)
            .args(std::env::args_os().skip(1))
            .exec();
        return Err(anyhow::anyhow!(
            "Updated TermOS, but failed to restart {}: {err}",
            notifications::sanitize_ipc_text(&bin.to_string_lossy())
        ));
    }

    run_result
}

static SHUTDOWN_REQUESTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn handle_shutdown_signal(_sig: i32) {
    SHUTDOWN_REQUESTED.store(true, std::sync::atomic::Ordering::SeqCst);
}

#[cfg(unix)]
fn install_shutdown_signal_handlers() {
    // No SA_RESTART in sa_flags, so blocking read/write return EINTR immediately.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = handle_shutdown_signal as extern "C" fn(i32) as libc::sighandler_t;
        libc::sigemptyset(&mut action.sa_mask);
        action.sa_flags = 0;
        for sig in [libc::SIGHUP, libc::SIGINT, libc::SIGTERM] {
            libc::sigaction(sig, &action, std::ptr::null_mut());
        }
    }
}

#[cfg(unix)]
enum StdinPoll {
    Ready,
    Timeout,
    HungUp,
}

#[cfg(unix)]
fn poll_stdin(timeout_ms: i32) -> StdinPoll {
    use libc::{POLLERR, POLLHUP, POLLIN, POLLNVAL};
    let mut pfd = libc::pollfd {
        fd: 0,
        events: POLLIN,
        revents: 0,
    };
    let rc = unsafe { libc::poll(&mut pfd as *mut libc::pollfd, 1, timeout_ms) };
    if rc < 0 {
        if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
            return StdinPoll::Timeout;
        }
        return StdinPoll::HungUp;
    }
    if rc == 0 {
        return StdinPoll::Timeout;
    }
    if (pfd.revents & (POLLERR | POLLNVAL)) != 0 {
        return StdinPoll::HungUp;
    }
    if (pfd.revents & POLLIN) != 0 {
        return StdinPoll::Ready;
    }
    if (pfd.revents & POLLHUP) != 0 {
        return StdinPoll::HungUp;
    }
    StdinPoll::Timeout
}
