<p align="center">
  <img src="assets/banner.svg" alt="TermOS — Terminal Desktop Operating Environment" width="100%" />
</p>

<p align="center">
  <a href="https://github.com/mhosseinab/termos/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/mhosseinab/termos/ci.yml?branch=main&style=flat-square&label=CI&labelColor=151924" alt="CI" /></a>
  <a href="https://github.com/mhosseinab/termos/releases"><img src="https://img.shields.io/badge/version-0.4.1-a3be8c?style=flat-square&labelColor=151924" alt="Version 0.4.1" /></a>
  <img src="https://img.shields.io/badge/rust-2024-eceff4?style=flat-square&labelColor=151924" alt="Rust 2024" />
  <img src="https://img.shields.io/badge/platform-Linux%20%7C%20macOS-88c0d0?style=flat-square&labelColor=151924" alt="Linux and macOS" />
  <img src="https://img.shields.io/badge/license-Apache--2.0-81a1c1?style=flat-square&labelColor=151924" alt="Apache-2.0 License" />
</p>

**TermOS** is a fast, self-contained, mouse-driven Desktop Operating Environment built in Rust 2024 (`ratatui` + `crossterm` + `portable-pty` + `vt100`) that runs inside any modern terminal emulator or over SSH.

This fork is maintained at [mhosseinab/termos](https://github.com/mhosseinab/termos), based on [wolferd-wolf/termos](https://github.com/wolferd-wolf/termos). Its installer, release checks, and self-updates use releases from this fork.

It brings floating & tiled windows, true edge-to-edge fullscreen, 4 virtual workspaces, a `Ctrl+K` Command Palette, clickable Quick Settings tray, true-pixel Kitty Graphics & hi-res Unicode wallpapers, a built-in Dev & AI App Store, visual Git workbench, live system monitor, multi-tab split terminal, Yazi file management, and switchable code editors into a single lightweight binary.

---

## Screenshots

| Tiled Desktop & Hi-Res Wallpaper | 3-Column App Grid & Dock Pinning |
| :---: | :---: |
| ![Tiled Desktop](assets/screenshots/desktop-tiled.png) | ![App Grid](assets/screenshots/apps-grid.png) |
| **Dev & AI Store + Settings (Motion FPS & Themes)** | **True Edge-to-Edge Fullscreen (`Alt+Z`)** |
| ![Store and Code](assets/screenshots/store-and-code.png) | ![Fullscreen](assets/screenshots/fullscreen.png) |

---

## Features

- **Window Manager & 4 Workspaces** — Drag, resize, minimize, true edge-to-edge fullscreen (`Alt+Z` / `Alt+Up`, hiding top bar & dock), auto-tile (`Alt+G`), half-screen & quarter-screen snapping (`Alt+Left` / `Alt+Right`, drag-to-edge/corner snapping, and Command Palette), per-project `.termos.toml` layout save/restore, cycle windows (`Alt+Tab`), switch workspaces (`Alt+1`–`4`), and move the focused window between workspaces (`Alt+Shift+1`–`4`).
- **Command Palette (`Ctrl+K`)** — Searchable command modal with 34 instant actions across themes, wallpapers, Code editor switching, window tiling/snapping/fullscreen/workspace moves, built-in apps, and modals.
- **Clickable Quick Settings Tray** — Click the top-right status bar for a compact popover with live audio volume/mute controls (`wpctl`/`pactl` on Linux, `osascript` on macOS), 1-click theme switching, 1-click wallpaper presets & motion FPS controls (`Off` / `10` / `20` / `30`), and shortcuts to the Command Palette & Settings.
- **True-Pixel Kitty Graphics & Hi-Res Wallpaper Engine** — Auto-detects **Kitty, Ghostty, and WezTerm** to render custom `.png`/`.jpg`/`.webp` wallpapers at native pixel resolution behind TUI windows (`z=-1`), while using a 2×2 Quadrant sub-pixel renderer (`▖▗▘▙▚▛▜▝▞▟`) for `Alpine`, `Nebula`, `Minimal`, and custom images, a live digital-rain `Matrix` preset, plus razor-sharp 2×4 Braille (8 subpixels/cell) `Contour` and `Starfield` presets in any terminal.
- **Files (Yazi) ↔ Code ↔ Terminal Flow** — Uses [Yazi](https://yazi-rs.github.io/) for file management. Press `Enter` on a file in Yazi to open it in your chosen Code editor, or press `t` on a folder to open a fresh Terminal tab directly in that directory.
- **Switchable Code Editors** — Choose between **Helix (`hx`)**, **Neovim (`nvim`)**, and **Micro (`micro`)** on first launch, and switch live at any time via `Alt+Shift+C`, `Ctrl+K`, the **`⇄ Switch`** titlebar button, Settings (`Alt+,`), or the Store.
- **Built-in Dev & AI Store (`Alt+S`)** — Install, update (`r`), pin, and uninstall (`u`/`x`) 42 curated TUI apps, AI agents, languages, DevOps tools, and one-click Dev Packs (`Web Stack Pack`, `Systems Pack`, `Python AI Pack`, `AI Agents Pack`) with portable installers and an **Installed** filter tab.
- **Built-in Messages (`Alt+D`)** — Integrated [TuiMessenger](https://github.com/whyyor/tuimessenger) support for WhatsApp, Telegram, Slack, Signal, Instagram, and Messenger in one local terminal app.
- **Windows/macOS-Style App Grid (`⊞ Apps` / `Ctrl+P`)** — Clean 3-column card grid of all built-in and installed Store apps with live search and clickable **`★ Dock`** / **`☆ Pin`** toggles so you control exactly which apps appear on the bottom dock.
- **Native Built-in Apps** — Multi-tab & split **Terminal** (`Alt+T`) with 2,000-line scrollback (`Shift+PgUp`/`PgDn` or mouse wheel), scrollback search (`Ctrl+Shift+F`), and drag-to-copy / `Ctrl+Shift+C` selection, visual **Git Workbench** (`Alt+I`), **System Monitor** with CPU/RAM/ports/process management (`Alt+M`), persistent Markdown **Notes** (`Alt+N`), and **Herdr AI** workspace (`Alt+A`).
- **Laptop-Ready Top Bar** — Live CPU, RAM, Wi-Fi/LAN status, Battery % + charging indicator (with low-battery alerts), wallpaper switcher, Quick Settings popover, clock, and a clickable **`⌽`** power button on the far right (in addition to `Ctrl+Q`).
- **Auto-Update Notifications & Seamless Restart** — Checks GitHub Releases in the background on startup; clicking the update toast installs the new binary and automatically restarts TermOS into the updated version with your session preserved (or run `termos update` from any shell).
- **Low-CPU / Low-RAM Engine** — Event-driven redraw loop (~5.5 MB RSS, <1% idle CPU), lazy System Monitor polling, and battery-smart wallpaper rendering (`wallpaper_fps = 20` by default, configurable `0`–`30` in `config.toml` / Quick Settings / Settings) that stays live behind floating windows (auto-pausing only when fullscreen or on critical battery ≤15%), plus bounded Linux glibc arenas and zero-scrollback fullscreen TUI PTYs.
- **Productivity Modals** — Project Directory Switcher (`Alt+P`), Keyboard Shortcuts Cheat Sheet (`Alt+H`), App Grid (`Ctrl+P`), Command Palette (`Ctrl+K`), Clipboard History (`Alt+V`), and an in-app **Add Custom Dock App** form in Settings.

### Platform support

| Area | Linux (`x86_64` & `aarch64`) | macOS (`arm64` & `x86_64`) |
| :--- | :---: | :---: |
| Window manager, terminal, Git, Notes, Store, wallpapers | Yes | Yes |
| System Monitor and top-bar telemetry (CPU, RAM, ports, battery, network, uptime) | Yes | Yes |
| Audio tray controls | Yes (`wpctl` / `pactl`) | Yes (`osascript`) |

---

## Quick Start

### Option 1: One-Line Installer (Linux & macOS)

Installs the latest prebuilt release binary (`linux-x86_64`, `linux-aarch64`, `macos-aarch64`, `macos-x86_64`) into `~/.local/bin/termos` without `sudo` and automatically adds it to your `PATH` (and symlinks into `/opt/homebrew/bin` or `/usr/local/bin` when writable) so you can just run `termos` from anywhere:

```sh
curl -fsSL https://raw.githubusercontent.com/mhosseinab/termos/main/install.sh | sh
termos
```

To update later from any terminal:

```sh
termos update
```

The installer verifies the SHA-256 published with each release and refuses to install on a mismatch (override with `TERMOS_SKIP_VERIFY=1` or `termos update --skip-verify` at your own risk; set `TERMOS_NO_MODIFY_PATH=1` to skip shell profile updates).

The fork must have a published release with an archive and matching `.sha256` file for your platform. If a release is not available yet, use **Option 2** to build from source. The release workflow publishes these assets to this repository when enabled and triggered by a `main` push or a `v*` tag.

If you previously installed an upstream build, install a newly built release from this fork once, or build from this fork's source. Existing binaries keep their original update URL until replaced; subsequent `termos update` commands and in-app updates then follow this fork.

### Option 2: Build from Source (Linux & macOS)

Requires [Rust](https://rustup.rs/) (1.85+ / Rust 2024 edition):

```bash
git clone https://github.com/mhosseinab/termos.git
cd termos
cargo run --release
```

To install `termos` globally into `~/.cargo/bin`:

```bash
cargo install --path .
termos
```

### Option 3: Prebuilt Release Archive

Download the latest release archive from the **[Releases](https://github.com/mhosseinab/termos/releases)** page:

```bash
tar -xzf termos-v0.3.5-linux-x86_64.tar.gz
./termos
```

---

## Keyboard Shortcuts

Press **`Alt+H`** inside TermOS at any time to open the interactive cheat sheet, or **`Ctrl+K`** to search and run any command.

| Shortcut | Action |
| :--- | :--- |
| `Ctrl+K` | Open **Command Palette** (search 34 actions) |
| `Ctrl+P` / `Alt+Space` | Open **App Grid** (search & pin apps to dock) |
| `Alt+F` / `Alt+T` / `Alt+C` | Open **Files (Yazi)** / **Terminal** / **Code** |
| `Alt+Shift+C` | Switch **Code** editor (Helix / Neovim / Micro) |
| `Alt+I` / `Alt+M` / `Alt+N` | Open **Git** / **System Monitor** / **Notes** |
| `Alt+S` / `Alt+D` / `Alt+A` / `Alt+,` | Open **Store** / **Messages** / **AI (Herdr)** / **Settings** |
| `Alt+1` – `Alt+4` | Switch virtual workspace 1–4 |
| `Alt+Shift+1` – `Alt+Shift+4` | Move focused window to workspace 1–4 |
| `Alt+Tab` | Cycle focus across open windows |
| `Alt+Left` / `Alt+Right` | Snap focused window to Left / Right half |
| `Alt+Up` / `Alt+Z` | True edge-to-edge fullscreen / restore focused window |
| `Alt+G` | Auto-tile all windows in current workspace |
| `Alt+P` | Open **Project Directory Switcher** |
| `Alt+H` | Toggle **Keyboard Shortcuts** cheat sheet |
| `Alt+B` | Cycle hi-res wallpaper |
| `Alt+V` | Open **Clipboard History** |
| `Ctrl+Q` / `⌽` | Quit TermOS cleanly (or click **`⌽`** top-right) |

### Inside Store (`Alt+S`) & Yazi (`Alt+F`)

| Context | Key | Action |
| :--- | :--- | :--- |
| **Store** | `/` | Search packages |
| **Store** | `Left` / `Right` | Switch category (`All`, `Installed`, `AI Agents`, `Languages`, `Apps`, `DevOps`, `CLI`, `Packs`) |
| **Store** | `Enter` | Install (with confirmation) or Open / Check |
| **Store** | `r` | Update installed package |
| **Store** | `u` or `x` | Uninstall installed or failed package |
| **Store** | `p` | Pin / unpin TUI app to dock |
| **Yazi** | `Enter` | Open file in your selected Code editor |
| **Yazi** | `t` | Open selected folder in a new Terminal tab |

---

## Configuration & Custom Wallpapers

TermOS saves your theme, wallpaper, chosen Code editor, and pinned dock apps automatically to:

```text
~/.config/termos/config.toml
```

### Custom Wallpapers (Kitty Graphics + Sub-Pixel Fallback)

Drop any `.png`, `.jpg`, `.jpeg`, or `.webp` image into:

```text
~/.config/termos/wallpapers/
```

It will automatically appear as a clickable pill in **Settings (`Alt+,`)**, the **Quick Settings tray**, and the `Alt+B` wallpaper cycle:
- In **Kitty, Ghostty, or WezTerm**, custom images render at **native pixel resolution** behind TUI windows using the Kitty Graphics Protocol (`z=-1`), clearing cleanly on switch or exit.
- In all other terminals (and over SSH), custom images render via the **2×2 quadrant sub-pixel engine**.

---

## Project Structure

```text
src/
├── main.rs            # Event loop, terminal setup, CLI entry
├── cli.rs             # CLI flags & subcommands (update, notify, clipboard)
├── app.rs             # Window manager, workspaces, Command Palette, key/mouse dispatch
├── config.rs          # Private TOML config & sanitization
├── pty_term.rs        # Embedded PTY + vt100 emulator
├── store.rs           # 42-entry Dev & AI Store catalog + installers
├── git.rs             # Native Git graph, diffs, staging & branches
├── sysinfo.rs         # CPU, RAM, disk, ports, battery, audio & network telemetry
├── theme.rs           # 4 built-in themes + window chrome
└── ui/
    ├── mod.rs         # Top bar, dock, window compositor
    ├── wallpaper.rs   # Kitty Graphics Protocol, 2×2 Quadrant & 2×4 Braille wallpaper engine
    ├── windows.rs     # App views & Store UI
    ├── settings_view.rs # Settings, wallpaper picker, Code editor picker
    ├── launcher.rs    # App Grid, Command Palette, Quick Settings, Cheat Sheet & modals
    ├── terminal_view.rs # Multi-tab & split Terminal UI
    ├── git_view.rs    # Visual Git workbench UI
    ├── monitor_view.rs # System Monitor UI
    ├── notes_view.rs  # Markdown Notes UI
    └── toasts.rs      # Notifications & Clipboard modal
```

---

## Development

```bash
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
cargo build --release
```

See [CONTRIBUTING.md](CONTRIBUTING.md) for guidelines and [CHANGELOG.md](CHANGELOG.md) for release notes.

---

## License

Licensed under the [Apache-2.0 License](LICENSE).
