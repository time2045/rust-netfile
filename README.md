<div align="center">

<img src="icons/logo.svg" alt="NetFile Logo" width="72" height="72" />

# NetFile

**轻量、高速、零依赖的局域网文件管理与共享服务器**

单可执行文件 · 无需数据库 · 无需 Nginx · Windows 桌面管理端 + Linux 无界面服务

**简体中文** | [English](README_EN.md)

[![Build & Release](https://github.com/time2045/rust-netfile/actions/workflows/build-windows.yml/badge.svg)](https://github.com/time2045/rust-netfile/actions/workflows/build-windows.yml)
[![Release](https://img.shields.io/github/v/release/time2045/rust-netfile?color=2563eb&label=Release)](https://github.com/time2045/rust-netfile/releases/latest)
[![Rust](https://img.shields.io/badge/Rust-1.87%2B-orange?logo=rust)](https://www.rust-lang.org/)
[![License](https://img.shields.io/badge/License-MITNC--1.1-slate)](LICENSE)

[下载最新版](https://github.com/time2045/rust-netfile/releases/latest) · [界面预览](#-界面预览) · [快速开始](#-快速开始) · [安全机制](#-安全机制) · [从源码构建](#-从源码构建)

</div>

---

## ✨ 项目简介

**NetFile** 面向局域网与企业内网场景，采用 Rust 单内核同时驱动 **Windows 桌面管理端（Tauri + 系统托盘）** 与 **Linux 无界面命令行服务**。

在架构上坚持**管理与访问彻底分离**：桌面端负责服务器启停、端口配置、日志审计、回收站、临时分享与安全控制；Web 页面只提供纯粹的文件浏览与高速传输，不暴露任何后台管理接口。

---

## 🖼️ 界面预览

### Web 文件管理页（自适应 PC / 平板 / 手机）

![Web 文件管理页](docs/screenshots/web-files.png)

### Windows 桌面管理端

<table>
  <tr>
    <td width="50%" align="center">
      <b>服务概览与在线设备监控</b><br /><br />
      <img src="docs/screenshots/desktop-overview.png" alt="桌面管理端概览" />
    </td>
    <td width="50%" align="center">
      <b>分栏式服务器设置</b><br /><br />
      <img src="docs/screenshots/desktop-settings.png" alt="桌面管理端服务器设置" />
    </td>
  </tr>
</table>

---

## 🚀 核心特性

| 模块 | 能力说明 |
| --- | --- |
| **文件浏览与管理** | 列表/网格双视图、图片缩略图、递归搜索、按类型筛选、常用目录收藏、排序与分页（20~1000 条/页）、文件属性与 SHA-256 校验 |
| **高速传输** | 8 MB 分片断点续传、失败自动重试、3 路并发上传、拖拽文件夹与 Ctrl+V 粘贴截图；单文件 HTTP Range 断点下载与文件夹后台 ZIP 打包 |
| **在线预览与编辑** | 图片画廊（缩放、旋转、手势切换）、音视频、PDF 内嵌预览；代码/文本/Markdown 渲染与在线编辑；ZIP 免解压浏览、单文件提取、在线压缩与解压 |
| **临时分享与访客** | 生成带有效期、下载次数上限、提取码、备注与**扫码直达二维码**的临时分享链接；支持独立只读访客密码与子目录隔离 |
| **实用内网工具** | 跨设备文本互传、专业局域网测速面板（实时 Canvas 速率曲线、延迟/抖动、多线程测速、IP 连接信息）、Nginx 反向代理配置一键生成 |
| **低资源占用** | 真实文件系统直读、零数据库依赖；桌面端关闭到托盘时自动调用 Windows WebView2 原生 `TrySuspend` 挂起并在空闲 10 分钟后释放内存 |

---

## 📦 快速开始

### Windows 桌面版 & Windows Server 版

- **Windows 10/11 桌面单文件版**：前往 [Releases](https://github.com/time2045/rust-netfile/releases/latest) 下载 `NetFile-Desktop-v1.5.0-windows-x64.exe`，双击直接运行，带图形管理窗口与系统托盘（需系统内置 WebView2 Runtime）。
- **Windows Server 专用版（免 WebView2）**：下载 `NetFile-Server-v1.5.0-windows-x64.exe`，**零 WebView2 依赖**，启动后自动开启仅限本机访问的图形管理台（默认 `http://127.0.0.1:8889`），在服务器远程桌面用浏览器即可获得与桌面端完全一致的管理界面。

### Linux 桌面版 & 服务器版（x64 / ARM64）

- **Ubuntu 等 Linux 桌面版**：下载 `NetFile-Desktop-v1.5.0-linux-x64`（或 `linux-arm64`），`chmod +x` 后直接运行（依赖系统 `libwebkit2gtk-4.1` 与 `libayatana-appindicator3`）。
- **Linux 服务器版（零依赖）**：下载 `NetFile-Server-v1.5.0-linux-x64` 或 `NetFile-Server-v1.5.0-linux-arm64`：

```bash
chmod +x NetFile-Server-v1.5.0-linux-x64
./NetFile-Server-v1.5.0-linux-x64 --port 8888 --dir /srv/share --password 'your-password'
```

> 服务器版默认同步在 `127.0.0.1:8889` 启动本机图形管理台（严格仅限本机访问，Linux 可通过 `ssh -L 8889:127.0.0.1:8889` 远程安全管理；传 `--no-admin` 可关闭）。

<details>
<summary><b>展开查看 systemd 后台服务配置示例</b></summary>

```ini
[Unit]
Description=NetFile Server
After=network.target

[Service]
ExecStart=/opt/netfile/NetFile-Server-v1.5.0-linux-x64 --port 8888 --dir /srv/share
Restart=on-failure
WorkingDirectory=/opt/netfile

[Install]
WantedBy=multi-user.target
```

</details>

### 常用命令行参数

| 参数 | 说明 |
| --- | --- |
| `--port <端口>` | 文件服务监听端口（默认读取已保存配置，首次为 `8888`） |
| `--admin-port <端口>` | 本机图形管理台端口，仅监听 `127.0.0.1`（默认 `8889`，`0` 为关闭） |
| `--no-admin` | 关闭本机图形管理台 |
| `--dir <目录>` | 共享根目录（默认 `数据目录/files`） |
| `--data-dir <目录>` | 配置、日志与临时文件目录（亦支持环境变量 `NETFILE_DATA_DIR`） |
| `--password <密码>` | 设置网页访问密码 |
| `--no-password` | 清除访问密码（局域网匿名访问，请谨慎使用） |
| `--max-upload <MB>` | 单文件上传上限，`0` 表示不限制 |
| `--bind <lan\|loopback>` | 监听范围：`0.0.0.0`（局域网）或 `127.0.0.1`（仅本机） |
| `--read-only` / `--read-write` | 开启或关闭全局只读模式 |
| `--no-banner` | 启动时不打印横幅信息 |
| `-h, --help` / `--version` | 查看帮助 / 版本号 |

---

## 🔒 安全机制

- **密码与会话**：使用 **Argon2id** 哈希保存密码，绝不明文落盘；会话 Cookie 采用 HMAC-SHA256 签名（`HttpOnly` + `SameSite=Lax`），修改密码后所有旧会话立即失效。
- **防爆破与服务锁定**：同一 IP 连续登录失败自动按配置时长封禁；桌面端与托盘支持一键「锁定服务」，锁定后拒绝一切网页访问并隐藏登录入口。
- **CSRF 与严格 CSP**：所有写操作强制双提交 CSRF Token 校验；全站启用严格 CSP，零第三方外链与 CDN；HTML / SVG 等可执行脚本类型预览强制以附件下载。
- **路径与文件隔离**：所有路径均在共享根目录内执行 `canonicalize` 校验，拦截 `..` 穿越、符号链接逃逸、Windows 保留设备名及系统目录（`.recycle` / `.upload_tmp`）。
- **可信反代头**：仅当请求来自本机回环地址时才信任 `X-Forwarded-*` 与 `X-Real-IP`，防止直连客户端伪造 IP 或前缀。

---

## 🛠️ 从源码构建

### 环境要求

- Rust `1.87+`
- Windows 桌面版：Visual Studio 2022 C++ 生成工具 + Windows SDK（MSVC）
- Linux 无界面服务：常规 `build-essential` 编译环境

### 构建命令

```bash
# 运行全部单元与集成测试（无界面模式，Windows / Linux 通用）
cargo test --no-default-features

# 构建无界面命令行服务
cargo build --release --no-default-features --bin netfile-server

# 构建 Windows 桌面单文件版
cargo build --release
```

Windows 下也可直接使用构建脚本：

```powershell
.\build.ps1 -Mode Test      # 运行测试
.\build.ps1 -Mode Release   # 构建桌面端与命令行服务
```

<details>
<summary><b>展开查看项目目录结构与数据目录说明</b></summary>

```text
src/
  main.rs            桌面入口（Tauri）
  bin/server.rs      命令行服务入口
  desktop.rs         桌面端命令、系统托盘、WebView2 挂起与优雅停机
  server/            axum 路由、安全中间件、文件/上传/下载/分享/测速 API
  state.rs           运行状态、网卡识别、磁盘监控与后台定时清理
  config.rs          配置加载、校验与持久化
  auth.rs            Argon2id、HMAC 会话、CSRF 与登录限流
  paths.rs           路径安全校验与目录大小缓存
  archive.rs         ZIP 安全打包、列表与防 Zip Slip 解压
  fsops.rs           文件与目录复制/移动
  tasks.rs           后台重任务进度与并发控制
  recycle.rs         回收站与超期清理
  uploads.rs         分片上传暂存与续传管理
  shares.rs          临时分享链接管理
  logging.rs         环形日志缓冲、关键词检索与文件轮转
web/                 Web 文件管理前端（原生 ES Module，零构建）
ui/                  Windows 桌面管理端前端
docs/screenshots/    界面预览截图
```

**数据目录优先级**：`NETFILE_DATA_DIR` 环境变量 → 程序同级 `data/`（便携优先）→ `%APPDATA%\NetFile`（Windows）或 `~/.local/share/netfile`（Linux）。

</details>

---

## 📄 许可证

本项目采用 **MIT + No Capture License (MITNC-1.1)** 许可协议发布，完整条款请参阅 [LICENSE](LICENSE)。
