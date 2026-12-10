use crate::app::AppId;
use crate::config::data_dir;
use anyhow::bail;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const MAX_NOTIFY_BYTES: usize = 4 * 1024;
const MAX_CLIP_BYTES: usize = 64 * 1024;
const MAX_QUEUE_BYTES: u64 = 1024 * 1024;

#[cfg(test)]
mod update_tests;

#[derive(Debug, Clone)]
pub struct Toast {
    pub id: u64,
    pub title: String,
    pub body: String,
    pub target_ws: Option<usize>,
    pub target_app: Option<AppId>,
    pub update_tag: Option<String>,
    pub created_at: Instant,
    pub ttl: Duration,
}

impl Toast {
    pub fn new(
        title: impl Into<String>,
        body: impl Into<String>,
        target_ws: Option<usize>,
        target_app: Option<AppId>,
    ) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_TOAST_ID: AtomicU64 = AtomicU64::new(1);
        Self {
            id: NEXT_TOAST_ID.fetch_add(1, Ordering::Relaxed),
            title: sanitize_ipc_text(&title.into()),
            body: sanitize_ipc_text(&body.into()),
            target_ws,
            target_app,
            update_tag: None,
            created_at: Instant::now(),
            ttl: Duration::from_secs(6),
        }
    }

    pub fn is_expired(&self) -> bool {
        self.created_at.elapsed() >= self.ttl
    }
}

fn is_bidi_or_zero_width(c: char) -> bool {
    matches!(
        c,
        '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
            | '\u{061C}'
            | '\u{2060}'..='\u{2064}'
            | '\u{FEFF}'
    )
}

fn sanitize_ecma48(raw: &str, preserve_indent: bool) -> String {
    let mut out = String::with_capacity(raw.len().min(MAX_CLIP_BYTES));
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    while let Some(&ch) = chars.peek() {
                        if ch == '\x1b' {
                            break;
                        }
                        chars.next();
                        if ('@'..='~').contains(&ch) {
                            break;
                        }
                    }
                }
                Some(']' | 'P' | '_' | '^' | 'X') => {
                    chars.next();
                    while let Some(ch) = chars.next() {
                        if ch == '\x07' || ch == '\u{009c}' {
                            break;
                        }
                        if ch == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some(ch) if (' '..='/').contains(&ch) => {
                    chars.next();
                    while let Some(&next) = chars.peek() {
                        if next == '\x1b' {
                            break;
                        }
                        chars.next();
                        if ('0'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                Some('\x1b') => {}
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
            continue;
        }
        if c == '\u{009b}' {
            while let Some(&ch) = chars.peek() {
                if ch == '\x1b' {
                    break;
                }
                chars.next();
                if ('@'..='~').contains(&ch) {
                    break;
                }
            }
            continue;
        }
        if matches!(c, '\u{0090}' | '\u{0098}' | '\u{009d}' | '\u{009e}' | '\u{009f}') {
            while let Some(ch) = chars.next() {
                if ch == '\x07' || ch == '\u{009c}' {
                    break;
                }
                if ch == '\x1b' && chars.peek() == Some(&'\\') {
                    chars.next();
                    break;
                }
            }
            continue;
        }
        if c.is_control() {
            if preserve_indent {
                if c == '\t' {
                    out.push_str("    ");
                }
            } else if matches!(c, '\t' | '\n' | '\r') {
                out.push(' ');
            }
            continue;
        }
        if is_bidi_or_zero_width(c) {
            continue;
        }
        out.push(c);
    }
    if preserve_indent {
        out
    } else {
        out.trim().to_string()
    }
}

/// Strip ECMA-48 escape sequences (CSI, OSC, DCS, APC, PM, SOS, nF/2-byte ESC), C0/C1 controls, and BiDi/ZWSP chars.
pub fn sanitize_ipc_text(raw: &str) -> String {
    sanitize_ecma48(raw, false)
}

/// Strips ECMA-48 escape sequences, C0/C1 control chars, and BiDi/zero-width
/// formatters while preserving leading/trailing indentation for code/notes lines.
pub fn sanitize_terminal_line(input: &str) -> String {
    sanitize_ecma48(input, true)
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

pub fn notify_queue_path() -> PathBuf {
    data_dir().join("notify.queue")
}

pub fn clip_queue_path() -> PathBuf {
    data_dir().join("clip.queue")
}

#[cfg(unix)]
unsafe extern "C" {
    fn flock(fd: i32, operation: i32) -> i32;
}

#[cfg(unix)]
struct QueueLock(fs::File);

#[cfg(unix)]
impl Drop for QueueLock {
    fn drop(&mut self) {
        use std::os::unix::io::AsRawFd;
        const LOCK_UN: i32 = 8;
        unsafe {
            flock(self.0.as_raw_fd(), LOCK_UN);
        }
    }
}

#[cfg(unix)]
fn acquire_queue_lock(queue_path: &Path, nonblocking: bool) -> anyhow::Result<Option<QueueLock>> {
    use std::os::unix::io::AsRawFd;
    const LOCK_EX: i32 = 2;
    const LOCK_NB: i32 = 4;
    let lock_path = queue_path.with_extension("queue.lock");
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(crate::config::OPEN_NOFOLLOW_NONBLOCK)
        .open(&lock_path)?;
    let meta = file.metadata()?;
    if !meta.file_type().is_file()
        || std::os::unix::fs::MetadataExt::uid(&meta) != crate::config::current_uid()
    {
        bail!("Refusing to use untrusted queue lockfile");
    }
    if meta.permissions().mode() & 0o077 != 0 {
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    let op = if nonblocking { LOCK_EX | LOCK_NB } else { LOCK_EX };
    for _ in 0..32 {
        if unsafe { flock(file.as_raw_fd(), op) } == 0 {
            return Ok(Some(QueueLock(file)));
        }
        let err = std::io::Error::last_os_error();
        if nonblocking && err.kind() == std::io::ErrorKind::WouldBlock {
            return Ok(None);
        }
        if err.kind() == std::io::ErrorKind::Interrupted {
            continue;
        }
        bail!("Failed to lock queue");
    }
    bail!("Interrupted while locking queue")
}

fn append_atomic_line(path: &Path, line: &str) -> anyhow::Result<()> {
    let clean_path = sanitize_ipc_text(&path.to_string_lossy());
    if let Some(parent) = path.parent() {
        if let Some(gp) = parent.parent().filter(|p| !p.as_os_str().is_empty())
            && let Ok(m) = fs::symlink_metadata(gp)
                && m.file_type().is_symlink() {
                    bail!("Refusing to traverse symlinked parent directory");
                }
        crate::config::ensure_private_dir(parent, parent)?;
    }
    #[cfg(unix)]
    let _lock = acquire_queue_lock(path, false)?;
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() || !meta.file_type().is_file() {
            bail!("Refusing to write to non-regular or symlinked queue {clean_path}");
        }
        if meta.len().saturating_add(line.len() as u64) > MAX_QUEUE_BYTES {
            bail!("Queue file {clean_path} would exceed maximum size limit");
        }
    }
    let mut opts = OpenOptions::new();
    opts.create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(crate::config::OPEN_NOFOLLOW_NONBLOCK);
    let mut file = opts.open(path)?;
    let meta = file.metadata()?;
    if !meta.file_type().is_file() {
        bail!("Queue target is not a regular file");
    }
    #[cfg(unix)]
    if std::os::unix::fs::MetadataExt::uid(&meta) != crate::config::current_uid() {
        bail!("Refusing to write to queue owned by another user");
    }
    if meta.permissions().mode() & 0o077 != 0 {
        let _ = file.set_permissions(fs::Permissions::from_mode(0o600));
    }
    if meta.len().saturating_add(line.len() as u64) > MAX_QUEUE_BYTES {
        bail!("Queue file {clean_path} would exceed maximum size limit");
    }
    file.write_all(line.as_bytes())?;
    Ok(())
}

fn drain_queue_lossy(path: &Path) -> String {
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() || !meta.file_type().is_file() || meta.len() == 0 {
            return String::new();
        }
    } else {
        return String::new();
    }
    if let Some(parent) = path.parent() {
        if let Some(gp) = parent.parent().filter(|p| !p.as_os_str().is_empty())
            && let Ok(m) = fs::symlink_metadata(gp)
                && m.file_type().is_symlink() {
                    return String::new();
                }
        if crate::config::verify_private_dir(parent).is_err() {
            return String::new();
        }
    }
    #[cfg(unix)]
    let Ok(Some(_lock)) = acquire_queue_lock(path, true) else {
        return String::new();
    };
    let mut buf = Vec::new();
    let mut opts = OpenOptions::new();
    opts.read(true)
        .write(true)
        .custom_flags(crate::config::OPEN_NOFOLLOW_NONBLOCK);
    if let Ok(mut file) = opts.open(path)
        && let Ok(meta) = file.metadata()
            && meta.file_type().is_file()
                && std::os::unix::fs::MetadataExt::uid(&meta) == crate::config::current_uid()
            {
                use std::io::{Seek, SeekFrom};
                let oversized = meta.len() > MAX_QUEUE_BYTES;
                if oversized {
                    let _ = file.seek(SeekFrom::Start(meta.len() - MAX_QUEUE_BYTES));
                }
                let _ = (&file).take(MAX_QUEUE_BYTES + 1).read_to_end(&mut buf);
                let _ = file.set_len(0);
                if oversized {
                    if let Some(first_nl) = buf.iter().position(|&b| b == b'\n') {
                        buf.drain(..=first_nl);
                    } else {
                        buf.clear();
                    }
                } else if buf.len() as u64 > MAX_QUEUE_BYTES {
                    buf.truncate(MAX_QUEUE_BYTES as usize);
                    if let Some(last_nl) = buf.iter().rposition(|&b| b == b'\n') {
                        buf.truncate(last_nl + 1);
                    } else {
                        buf.clear();
                    }
                }
            }
    String::from_utf8_lossy(&buf).into_owned()
}

pub fn enqueue_notification(title: &str, body: &str) -> anyhow::Result<()> {
    if title.len().saturating_add(body.len()) > MAX_NOTIFY_BYTES * 2 {
        bail!("Notification exceeds maximum size of {MAX_NOTIFY_BYTES} bytes");
    }
    let clean_title = sanitize_ipc_text(title);
    let clean_body = sanitize_ipc_text(body);
    if clean_title.is_empty() {
        bail!("Notification title cannot be empty");
    }
    if clean_title.len() + clean_body.len() > MAX_NOTIFY_BYTES {
        bail!("Notification exceeds maximum size of {MAX_NOTIFY_BYTES} bytes");
    }
    let line = format!("{clean_title}\t{clean_body}\n");
    append_atomic_line(&notify_queue_path(), &line)
}

pub fn drain_external_notifications() -> Vec<(String, String)> {
    const MAX_DRAIN_ITEMS: usize = 64;
    let raw = drain_queue_lossy(&notify_queue_path());
    let mut out: Vec<(String, String)> = raw
        .lines()
        .filter_map(|line| {
            let mut parts = line.splitn(2, '\t');
            let title = truncate_utf8_bytes(&sanitize_ipc_text(parts.next()?), 256);
            let body = truncate_utf8_bytes(&sanitize_ipc_text(parts.next().unwrap_or("")), MAX_NOTIFY_BYTES);
            if title.is_empty() {
                None
            } else {
                Some((title, body))
            }
        })
        .collect();
    if out.len() > MAX_DRAIN_ITEMS {
        let drop_n = out.len() - MAX_DRAIN_ITEMS;
        out.drain(..drop_n);
    }
    out
}

pub fn enqueue_clipboard(text: &str) -> anyhow::Result<()> {
    if text.len() > MAX_CLIP_BYTES * 2 {
        bail!("Clipboard entry exceeds maximum size of {MAX_CLIP_BYTES} bytes");
    }
    let clean = sanitize_ipc_text(text);
    if clean.is_empty() {
        bail!("Clipboard text cannot be empty");
    }
    if clean.len() > MAX_CLIP_BYTES {
        bail!("Clipboard entry exceeds maximum size of {MAX_CLIP_BYTES} bytes");
    }
    let line = format!("{clean}\n");
    append_atomic_line(&clip_queue_path(), &line)
}

pub fn drain_external_clipboard() -> Vec<String> {
    const MAX_DRAIN_ITEMS: usize = 64;
    let raw = drain_queue_lossy(&clip_queue_path());
    let mut out: Vec<String> = raw
        .lines()
        .map(|l| truncate_utf8_bytes(&sanitize_ipc_text(l), MAX_CLIP_BYTES))
        .filter(|s| !s.is_empty())
        .collect();
    if out.len() > MAX_DRAIN_ITEMS {
        let drop_n = out.len() - MAX_DRAIN_ITEMS;
        out.drain(..drop_n);
    }
    out
}

pub fn current_release_tag() -> &'static str {
    match option_env!("TERMOS_BUILD_TAG") {
        Some(t) => t,
        None => concat!("v", env!("CARGO_PKG_VERSION")),
    }
}

pub fn extract_latest_tag_from_json(json: &str) -> Option<String> {
    let after = json.split(r#""tag_name""#).nth(1)?;
    let colon = after.find(':')?;
    let rest = after[colon + 1..].trim_start();
    let inner = rest.strip_prefix('"')?;
    let end = inner.find('"')?;
    let tag = sanitize_ipc_text(&inner[..end]);
    (!tag.is_empty()).then_some(tag)
}

static BG_TOAST_BUS: std::sync::OnceLock<std::sync::Mutex<Vec<Toast>>> = std::sync::OnceLock::new();
static RESTART_TARGET: std::sync::OnceLock<std::sync::Mutex<Option<PathBuf>>> =
    std::sync::OnceLock::new();

fn push_bg_toast(toast: Toast) {
    let bus = BG_TOAST_BUS.get_or_init(|| std::sync::Mutex::new(Vec::new()));
    if let Ok(mut g) = bus.lock() {
        g.push(toast);
    }
}

pub fn drain_bg_toasts() -> Vec<Toast> {
    let Some(bus) = BG_TOAST_BUS.get() else {
        return Vec::new();
    };
    bus.lock().map(|mut g| std::mem::take(&mut *g)).unwrap_or_default()
}

pub fn take_restart_target() -> Option<PathBuf> {
    let target = RESTART_TARGET.get()?;
    target.lock().ok()?.take()
}

/// Returns the user-owned directory of the currently running `termos` binary so self-updates
/// replace the active executable in-place instead of leaving a stale copy earlier in PATH.
pub fn resolve_update_install_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    let parent = exe.parent()?;
    let meta = fs::metadata(parent).ok()?;
    if !meta.is_dir() || meta.permissions().readonly() {
        return None;
    }
    #[cfg(unix)]
    if std::os::unix::fs::MetadataExt::uid(&meta) != crate::config::current_uid() {
        return None;
    }
    Some(parent.to_path_buf())
}

fn update_repository() -> &'static str {
    env!("CARGO_PKG_REPOSITORY")
        .strip_prefix("https://github.com/")
        .expect("TermOS package repository must be a GitHub HTTPS URL")
}

/// Share the install source and download-failure handling between CLI and UI updates.
pub fn self_update_command() -> std::process::Command {
    let url = format!(
        "https://raw.githubusercontent.com/{}/main/install.sh",
        update_repository()
    );
    let mut cmd = std::process::Command::new("sh");
    // Download completely before executing: `curl | sh` can report success
    // when curl fails, or run a partially downloaded installer.
    cmd.args([
        "-c",
        r#"installer=$(curl --proto '=https' --tlsv1.2 -fsSL "$1") && printf '%s\n' "$installer" | sh"#,
        "termos-update",
        &url,
    ]);
    cmd
}

pub fn spawn_update_check() {
    std::thread::spawn(|| {
        let url = format!(
            "https://api.github.com/repos/{}/releases/latest",
            update_repository()
        );
        let Ok(out) = std::process::Command::new("curl")
            .args([
                "-fsSL",
                "--max-time",
                "4",
                &url,
            ])
            .output()
        else {
            return;
        };
        if !out.status.success() {
            return;
        }
        let body = String::from_utf8_lossy(&out.stdout);
        if let Some(tag) = extract_latest_tag_from_json(&body)
            && tag != current_release_tag()
        {
            let mut t = Toast::new(format!("New {tag}"), "Update", None, None);
            t.update_tag = Some(tag);
            t.ttl = Duration::from_secs(12);
            push_bg_toast(t);
        }
    });
}

pub fn spawn_self_update(tag: String) {
    std::thread::spawn(move || {
        let install_dir = resolve_update_install_dir()
            .or_else(|| dirs::home_dir().map(|h| h.join(".local/bin")));
        let mut cmd = self_update_command();
        cmd.env("TERMOS_NO_MODIFY_PATH", "1");
        if let Some(ref dir) = install_dir {
            cmd.env("TERMOS_INSTALL_DIR", dir);
        }
        let ok = cmd.output().is_ok_and(|o| o.status.success());
        if ok {
            let new_bin = install_dir
                .map(|d| d.join("termos"))
                .filter(|p| p.is_file())
                .or_else(|| std::env::current_exe().ok());
            if let Some(bin) = new_bin {
                push_bg_toast(Toast::new(
                    format!("Updated {tag}"),
                    "Restarting...",
                    None,
                    None,
                ));
                let slot = RESTART_TARGET.get_or_init(|| std::sync::Mutex::new(None));
                if let Ok(mut g) = slot.lock() {
                    *g = Some(bin);
                }
            } else {
                push_bg_toast(Toast::new(
                    format!("Updated {tag}"),
                    "Restart TermOS",
                    None,
                    None,
                ));
            }
        } else {
            push_bg_toast(Toast::new(
                "Update failed",
                "Run 'termos update'",
                None,
                None,
            ));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_strips_control_and_ansi() {
        let dirty = "hello\r\n\x1b[31mworld\x1b[0m\x07";
        assert_eq!(sanitize_ipc_text(dirty), "hello  world");
    }

    #[test]
    fn sanitize_terminal_line_strips_sos_nf_and_nested_csi() {
        let dirty = "  \u{0098}secret\u{009c}\x1b(0\x1b[\x1b]0;title\x07ok";
        assert_eq!(sanitize_terminal_line(dirty), "  ok");
        assert_eq!(sanitize_ipc_text("\x1b\x1b[31mtitle"), "title");
        assert_eq!(sanitize_ipc_text("\x1b\x1b]0;x\x07body"), "body");
    }

    #[test]
    fn sanitize_blocks_osc_backslash_c1_and_bidi() {
        assert_eq!(sanitize_ipc_text("\x1b]0;hidden\\LEAK\x07ok"), "ok");
        assert_eq!(sanitize_ipc_text("\x1bP1$rDCS\x1b\\ok"), "ok");
        assert_eq!(sanitize_ipc_text("\u{009b}31mok"), "ok");
        assert_eq!(sanitize_ipc_text("safe\u{202e}name\u{200b}"), "safename");
    }

    #[test]
    fn extracts_release_tag_from_github_json() {
        let json = r#"{"url":"x","tag_name": "v0.3.5-exp.12", "name":"TermOS"}"#;
        assert_eq!(extract_latest_tag_from_json(json).as_deref(), Some("v0.3.5-exp.12"));
        assert_eq!(extract_latest_tag_from_json("{}"), None);
    }
}
