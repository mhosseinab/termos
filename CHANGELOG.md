# Changelog

All notable changes to **TermOS** are documented in this file.

## [Unreleased]

### Changed
- Installation, release checks, and self-updates use `mhosseinab/termos`. Install a newly built fork binary once to switch an existing upstream installation to this update source.

### Fixed
- CLI and in-app updates share installer download handling and report a failed download without executing partial script output.

## [0.4.1] - 2026-12-08

### Fixed
- **Visibly live wallpapers**: Upgraded `Alpine` (drifting high-altitude night clouds, richer twinkling stars, periodic shooting stars, and wider moonlit lake ripples), `Contour` (faster dual-axis wave drift and space fallback for empty Braille cells), `Starfield` (two-layer parallax star drift), and `Nebula` (smoother drift).
- **Live wallpapers stay running**: Stopped pausing animated wallpapers when floating windows are open or over SSH (now auto-pauses only on fullscreen or critical battery ≤15%), and treated Linux `"Not charging"` AC charge-limit status as plugged in.
- **Lower memory footprint**: Capped Linux glibc malloc arenas (`M_ARENA_MAX = 2`) to prevent 140–200+ MB virtual memory inflation across PTY threads, defaulted fullscreen TUI apps (`Files`, `Code`, `Messages`, `AI`, custom apps) to zero scrollback (`1,000` lines for interactive terminals, `256` for the Store console), and freed unused wallpaper pixel caches on preset switch.

### Changed
- **UI polish**: Replaced the top-right `× Quit` text button with a quiet `⌽` power icon, softened active window borders, and removed decorative icon noise and placeholder clutter across Monitor, Git, Notes, Terminal, Store, Launcher, and Settings.

## [0.4.0] - 2026-12-08

### Added
- **Terminal scrollback, search & copy**: Scrollable terminal history (`Shift+PgUp/PgDn`), in-pane scrollback search (`Ctrl+Shift+F`), and click-drag text selection/copy (`Ctrl+Shift+C`).
- **Quarter-screen edge snapping & project layouts**: Drag windows to corners for quarter-screen snapping and persist workspace/window layouts in `.termos.toml`.
- **Top-right Quit button & configurable wallpaper FPS**: Clickable quit control in the top bar and `Off` / `10` / `20` / `30` FPS controls in Settings and Quick Tray.

## [0.3.5] - 2026-12-07

### Fixed
- **Stdin no longer set non-blocking**: TermOS used to set `O_NONBLOCK` on fd 0, a flag shared with the parent shell, so a crash or `SIGKILL` could leave that shell with broken input. Every read was already gated by `poll()`, so the flag is gone.

### Changed
- Signal handling and polling now use the `libc` crate (`sigaction`, `poll`) instead of hand-declared FFI with hard-coded constants.
- Release profile uses LTO, a single codegen unit and `strip`: the Linux binary shrinks from 5.4 MB to 3.4 MB.
- The Linux release is built on `ubuntu-22.04` to lower the glibc version required to run it.
- README now documents which areas are Linux-only (System Monitor and top-bar telemetry read `/proc`, `/sys` and `ss`).

### Security
- `install.sh` verifies the release `.sha256` before installing and fails closed on a mismatch or missing checksum (`TERMOS_SKIP_VERIFY=1` bypasses it).
- CI and release workflows remove the checkout token from `.git/config` right after cloning so dependency build scripts cannot read it.

## [0.3.0] - 2026-12-06

### Added
- **Command Palette (`Ctrl+K`)**: Instant searchable modal with 34 actions across themes, wallpapers, Code editor switching, window tiling/snapping/fullscreen/workspace moves, built-in apps, and modals.
- **Move Focused Window Across Workspaces (`Alt+Shift+1`–`4`)**: Send the currently focused window directly to Workspaces 1–4 with live workspace switch and toast feedback.
- **Clickable Quick Settings Tray**: Click the top-right status bar to open a compact popover with live audio volume/mute controls (`wpctl`/`pactl`), 1-click theme switching, 1-click wallpaper presets, and shortcuts to the Command Palette & Settings.
- **True-Pixel Kitty Graphics Protocol Wallpapers**: Auto-detects Kitty, Ghostty, and WezTerm (`KITTY_WINDOW_ID`, `TERM_PROGRAM`, `TERM`) to render custom `.png`/`.jpg`/`.webp` wallpapers at native pixel resolution behind TUI windows (`z=-1`), clearing cleanly on switch or exit while keeping 2×2 Quadrant & 2×4 Braille rendering everywhere else.
- **One-Line Installer (`install.sh`)**: POSIX `/bin/sh` installer (`curl -fsSL https://raw.githubusercontent.com/wolferd-wolf/termos/main/install.sh | sh`) that downloads the matching prebuilt Linux/macOS binary into `~/.local/bin/termos` without `sudo`.

### Fixed
- **True Edge-to-Edge Fullscreen (`Alt+Z` / `Alt+Up`)**: Maximizing a window now hides the top status bar and bottom dock so the focused window fills 100% of the terminal viewport, restoring both bars cleanly when unmaximized.
- **Rust 2024 Edition**: Migrated the codebase to Rust 2024 edition with zero Clippy warnings under `-D warnings`.

## [0.2.0] - 2026-12-06

### Added
- **Built-in Messages (`Alt+D`)**: Integrated [TuiMessenger](https://github.com/whyyor/tuimessenger) (`tuimessenger tui`) for WhatsApp, Telegram, Slack, Signal, Instagram, and Messenger, with an install card and 1-click Store installer.
- **3-Column App Grid Drawer (`⊞ Apps` / `Ctrl+P`)**: Replaced the horizontal text launcher with a Windows/macOS-style rounded card grid showing all built-in and installed Store apps with icons, status dots, shortcuts, 2D arrow-key navigation, and live search.
- **Customizable Bottom Dock**: Click **`★ Dock`** / **`☆ Pin`** (or press `Tab`) on any app card in the App Grid to choose exactly which apps appear on the bottom dock (persisted to `config.toml`), keeping the dock compact by default.

## [0.1.0] - 2026-12-05

Initial public release of **TermOS**.

### Highlights
- **Window Manager & 4 Workspaces**: Floating & tiled windows with drag/resize, minimize/maximize, auto-tile (`Alt+G`), half-screen snapping (`Alt+Left` / `Alt+Right`), and window cycling (`Alt+Tab`).
- **Hi-Res Wallpaper Engine**: 2×2 Quadrant sub-pixel renderer (`Alpine`, `Skyline`, `Grid`, `Minimal`, and custom `.png`/`.jpg`/`.webp` images) plus 2×4 Braille `Contour` and `Starfield` presets, selectable in Settings (`Alt+,`).
- **Yazi Files ↔ Code ↔ Terminal Flow**: Dedicated Yazi file manager (`Alt+F`) that opens files in your chosen Code editor (`Enter`) and folders in a fresh Terminal tab (`t`).
- **Switchable Code Editors (`Alt+C` / `Alt+Shift+C`)**: Pick and switch live between **Helix (`hx`)**, **Neovim (`nvim`)**, and **Micro (`micro`)** via the Code titlebar `⇄ Switch` button, Settings, or Store.
- **Dev & AI App Store (`Alt+S`)**: 42 curated TUI apps, AI agents, languages, DevOps tools, and Dev Packs (`Web Stack Pack`, `Systems Pack`, `Python AI Pack`, `AI Agents Pack`) with portable installers, `Installed` filter tab, one-click `Update` (`r`), and `Uninstall` (`u`/`x`) for installed and failed packages.
- **Built-in Apps & Laptop Top Bar**: Multi-tab split Terminal (`Alt+T`), native visual Git workbench (`Alt+I`), System Monitor (`Alt+M`), Markdown Notes (`Alt+N`), Herdr AI (`Alt+A`), Project Directory Switcher (`Alt+P`), Keyboard Shortcuts Cheat Sheet (`Alt+H`), Add Custom App modal, and live Wi-Fi/LAN + Battery status in the top bar.
