<div align="center">

<img src="icons/logo.svg" alt="NetFile Logo" width="72" height="72" />

# NetFile

**Lightweight, High-Speed, Zero-Dependency LAN File Manager & Sharing Server**

Single Binary · No Database · No Nginx Required · Windows Desktop Console + Linux Headless Server

[简体中文](README.md) | **English**

[![Build & Release](https://github.com/time2045/rust-netfile/actions/workflows/build-windows.yml/badge.svg)](https://github.com/time2045/rust-netfile/actions/workflows/build-windows.yml)
[![Release](https://img.shields.io/github/v/release/time2045/rust-netfile?color=2563eb&label=Release)](https://github.com/time2045/rust-netfile/releases/latest)
[![Rust](https://img.shields.io/badge/Rust-1.87%2B-orange?logo=rust)](https://www.rust-lang.org/)
[![License](https://img.shields.io/badge/License-MITNC--1.1-slate)](LICENSE)

[Download Latest](https://github.com/time2045/rust-netfile/releases/latest) · [Screenshots](#-screenshots) · [Quick Start](#-quick-start) · [Security](#-security) · [Build from Source](#-build-from-source)

</div>

---

## ✨ Overview

**NetFile** is a fast, self-contained file sharing server built in Rust for LAN and enterprise intranet environments. A single Rust core powers both the **Windows Desktop Management Console (Tauri + System Tray)** and the **Linux Headless CLI Server**.

By design, **administration and file access are strictly separated**: server configuration, audit logs, recycle bin, temporary share management, and security controls live exclusively in the desktop console (or CLI flags), while the Web UI focuses solely on file browsing and high-speed transfer without exposing any admin endpoints.

---

## 🖼️ Screenshots

### Web File Manager (Responsive for PC / Tablet / Mobile)

![Web File Manager](docs/screenshots/web-files.png)

### Windows Desktop Console

<table>
  <tr>
    <td width="50%" align="center">
      <b>Service Overview & Active Clients</b><br /><br />
      <img src="docs/screenshots/desktop-overview.png" alt="Desktop Overview" />
    </td>
    <td width="50%" align="center">
      <b>Tabbed Server Settings</b><br /><br />
      <img src="docs/screenshots/desktop-settings.png" alt="Desktop Server Settings" />
    </td>
  </tr>
</table>

---

## 🚀 Key Features

| Category | Capabilities |
| --- | --- |
| **File Browsing & Management** | List & Grid views, image thumbnails, recursive search, file type filters, folder favorites, sorting & pagination (20–1000 items/page), file properties & SHA-256 verification |
| **High-Speed Transfer** | 8 MB chunked resumable uploads, automatic retry, 3-way concurrent uploads, folder drag-and-drop & Ctrl+V screenshot paste; HTTP Range downloads & background ZIP archiving |
| **Online Preview & Editing** | Image gallery (zoom, rotate, swipe), audio/video & inline PDF viewer; code/text/Markdown preview & online editing; ZIP inspection, single-entry extraction, compression & unzip |
| **Temporary Shares & Guests** | Create expiring share links with download limits, optional access codes, notes & **instant QR codes**; independent read-only guest password with subfolder isolation |
| **Built-in LAN Utilities** | Cross-device text clipboard, LAN speed test dashboard (real-time Canvas graph, ping/jitter, multi-stream test, client/server IP info), one-click Nginx reverse proxy generator |
| **Low Resource Footprint** | Direct filesystem access with zero database overhead; desktop tray minimization uses native Windows WebView2 `TrySuspend` and releases the renderer after 10 minutes idle |

---

## 📦 Quick Start

### Windows Desktop & Windows Server

- **Windows 10/11 Desktop (Single EXE)**: Download `NetFile-Desktop-v1.5.1-windows-x64.exe` from [Releases](https://github.com/time2045/rust-netfile/releases/latest) and double-click to run with native desktop console & system tray (requires WebView2 Runtime).
- **Windows Server Edition (No WebView2)**: Download `NetFile-Server-v1.5.1-windows-x64.exe` — **zero WebView2 dependency**. Automatically launches a loopback-only (`http://127.0.0.1:8889`) web management console matching the full desktop UI.

### Linux Desktop & Server (x64 / ARM64)

- **Linux Desktop (Ubuntu, etc.)**: Download `NetFile-Desktop-v1.5.1-linux-x64` (or `linux-arm64`), `chmod +x`, and run directly (requires system `libwebkit2gtk-4.1` & `libayatana-appindicator3`).
- **Linux Server (Zero GUI Dependency)**: Download `NetFile-Server-v1.5.1-linux-x64` or `NetFile-Server-v1.5.1-linux-arm64`:

```bash
chmod +x NetFile-Server-v1.5.1-linux-x64
./NetFile-Server-v1.5.1-linux-x64 --port 8888 --dir /srv/share --password 'your-password'
```

> The server edition also starts a local-only management console at `127.0.0.1:8889` (use `ssh -L 8889:127.0.0.1:8889` on Linux for secure remote administration, or pass `--no-admin` to disable).

<details>
<summary><b>Example systemd unit file</b></summary>

```ini
[Unit]
Description=NetFile Server
After=network.target

[Service]
ExecStart=/opt/netfile/NetFile-Server-v1.5.1-linux-x64 --port 8888 --dir /srv/share
Restart=on-failure
WorkingDirectory=/opt/netfile

[Install]
WantedBy=multi-user.target
```

</details>

### CLI Options

| Option | Description |
| --- | --- |
| `--port <port>` | File server listening port (defaults to saved config, `8888` on first run) |
| `--admin-port <port>` | Local-only admin console port on `127.0.0.1` (default `8889`, `0` disables) |
| `--no-admin` | Disable the local-only admin console |
| `--dir <path>` | Shared root directory (defaults to `<data_dir>/files`) |
| `--data-dir <path>` | Directory for config, logs, and temp files (also supports `NETFILE_DATA_DIR`) |
| `--password <pwd>` | Set web access password |
| `--no-password` | Clear password (enables anonymous LAN access; use with caution) |
| `--max-upload <MB>` | Max single-file upload size in MB (`0` = unlimited) |
| `--bind <lan\|loopback>` | Bind to `0.0.0.0` (LAN) or `127.0.0.1` (localhost only) |
| `--read-only` / `--read-write` | Enable or disable global read-only mode |
| `--no-banner` | Suppress startup banner output |
| `-h, --help` / `--version` | Show help or version |

---

## 🔒 Security

- **Password & Sessions**: Passwords are hashed with **Argon2id** (never stored in plaintext). Session cookies are HMAC-SHA256 signed (`HttpOnly`, `SameSite=Lax`), and password changes immediately invalidate all active sessions.
- **Rate Limiting & Service Lock**: Per-IP login failure throttling with configurable lockout duration; one-click **Lock Service** in the desktop app or tray immediately blocks all web requests and hides the login form.
- **CSRF & Strict CSP**: Double-submit CSRF protection on all mutating requests; strict Content-Security-Policy with zero external CDNs; active scriptable types (HTML, SVG) are forced as attachment downloads.
- **Path & Symlink Protection**: All file operations are canonicalized against the shared root, blocking `..` traversal, symlink escapes, Windows reserved device names, and internal directories (`.recycle`, `.upload_tmp`).
- **Trusted Proxy Headers**: `X-Forwarded-*` and `X-Real-IP` are honored only when the direct peer is loopback, preventing header spoofing on direct LAN connections.

---

## 🛠️ Build from Source

### Prerequisites

- Rust `1.87+`
- Windows Desktop: Visual Studio 2022 C++ Build Tools + Windows SDK (MSVC)
- Linux Headless Server: Standard `build-essential` toolchain

### Commands

```bash
# Run unit & integration tests (headless, Windows & Linux)
cargo test --no-default-features

# Build headless CLI server
cargo build --release --no-default-features --bin netfile-server

# Build Windows single-file desktop app
cargo build --release
```

On Windows, you can also use the helper script:

```powershell
.\build.ps1 -Mode Test      # Run test suite
.\build.ps1 -Mode Release   # Build desktop app & CLI server
```

<details>
<summary><b>Project Layout & Data Directory Resolution</b></summary>

```text
src/
  main.rs            Desktop entrypoint (Tauri)
  bin/server.rs      Headless CLI server entrypoint
  desktop.rs         Desktop commands, system tray, WebView2 suspend & graceful exit
  server/            Axum router, security middleware, file/upload/download/share/speed APIs
  state.rs           App state, NIC detection, disk monitoring & background maintenance
  config.rs          Configuration persistence & validation
  auth.rs            Argon2id, HMAC sessions, CSRF & login rate limiter
  paths.rs           Path traversal protection & directory size cache
  archive.rs         ZIP archiving, inspection & Zip Slip safe extraction
  fsops.rs           File and directory copy/move operations
  tasks.rs           Background heavy task tracking & concurrency limits
  recycle.rs         Recycle bin & retention cleanup
  uploads.rs         Chunked upload staging & resume management
  shares.rs          Temporary share link store
  logging.rs         Ring-buffer logs, keyword filtering & log rotation
web/                 Web UI (vanilla ES Modules, zero bundler)
ui/                  Windows Desktop Console UI
docs/screenshots/    README preview screenshots
```

**Data Directory Priority**: `NETFILE_DATA_DIR` env var → portable `data/` beside the executable → `%APPDATA%\NetFile` (Windows) or `~/.local/share/netfile` (Linux).

</details>

---

## 📄 License

Licensed under the **MIT + No Capture License (MITNC-1.1)**. See [LICENSE](LICENSE) for full terms.
