import { createQrSvg } from "./qrcode.js";

const $ = (sel) => document.querySelector(sel);
const $$ = (sel) => Array.from(document.querySelectorAll(sel));
const hasTauri = !!(window.__TAURI__ && window.__TAURI__.core && window.__TAURI__.core.invoke);
const adminToken = window.__NETFILE_ADMIN_TOKEN__ || "";
const hasAdminHttp = !hasTauri && !!adminToken;

async function adminHttpInvoke(cmd, args = {}) {
  if (cmd === "open_url") {
    if (args && args.url) window.open(args.url, "_blank", "noopener");
    return null;
  }
  const resp = await fetch("/_admin/invoke", {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      "X-Admin-Token": adminToken,
    },
    body: JSON.stringify({ cmd, args }),
  });
  let payload = {};
  try { payload = await resp.json(); } catch (e) {}
  if (!resp.ok || !payload.ok) {
    throw new Error(payload.error || `管理请求失败（${resp.status}）`);
  }
  if (cmd === "open_web" && payload.data) {
    window.open(payload.data, "_blank", "noopener");
  }
  return payload.data;
}

const invoke = (cmd, args = {}) => {
  if (hasTauri) return window.__TAURI__.core.invoke(cmd, args);
  if (hasAdminHttp) return adminHttpInvoke(cmd, args);
  return demoInvoke(cmd, args);
};

const PAGE_TITLES = {
  overview: "运行概览",
  shares: "临时分享",
  recycle: "文件回收",
  logs: "运行日志",
  settings: "服务配置",
  about: "关于系统",
};

let snapshot = null;
let currentPage = "overview";
let settingsDirty = false;
let fileTypesDirty = false;
let nginxText = "";
let confirmResolver = null;
let lastUrlsKey = null;
let showAllUrls = false;

let settingsTab = "basic";
const logsState = { kind: "access", page: 1, totalPages: 1, total: 0, query: "", timer: null, searchTimer: null };
const recycleState = { entries: [], selected: new Set(), days: 30 };

function formatSize(bytes) {
  const value = Number(bytes);
  if (!Number.isFinite(value) || value < 0) return "—";
  if (value < 1024) return Math.round(value) + " B";
  const units = ["KB", "MB", "GB", "TB"];
  let v = value;
  for (const unit of units) {
    v /= 1024;
    if (v < 1024) return v.toFixed(1) + " " + unit;
  }
  return v.toFixed(1) + " PB";
}

function formatDuration(seconds) {
  const s = Math.max(0, Math.floor(Number(seconds) || 0));
  const pad = (n) => String(n).padStart(2, "0");
  const h = Math.floor(s / 3600);
  if (h >= 24) return Math.floor(h / 24) + " 天 " + (h % 24) + " 小时";
  return pad(h) + ":" + pad(Math.floor((s % 3600) / 60)) + ":" + pad(s % 60);
}

function errText(err) {
  if (typeof err === "string") return err;
  if (err && err.message) return err.message;
  return String(err);
}

function toast(message, type = "error") {
  const box = $("#toastBox");
  const node = document.createElement("div");
  node.className = "toast " + type;
  node.textContent = message;
  box.appendChild(node);
  setTimeout(() => {
    node.style.opacity = "0";
    setTimeout(() => node.remove(), 300);
  }, 3800);
}

async function copyText(text) {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch (err) {
    const area = document.createElement("textarea");
    area.value = text;
    area.style.position = "fixed";
    area.style.opacity = "0";
    document.body.appendChild(area);
    area.select();
    let ok = false;
    try { ok = document.execCommand("copy"); } catch (e) { ok = false; }
    area.remove();
    return ok;
  }
}

function confirmDialog(message, { title = "操作确认", okText = "确定", danger = true } = {}) {
  $("#confirmTitle").textContent = title;
  $("#confirmMessage").textContent = message;
  const ok = $("#confirmOk");
  ok.textContent = okText;
  ok.className = "btn " + (danger ? "danger" : "primary");
  $("#confirmModal").classList.add("open");
  return new Promise((resolve) => { confirmResolver = resolve; });
}

function finishConfirm(value) {
  $("#confirmModal").classList.remove("open");
  const resolve = confirmResolver;
  confirmResolver = null;
  if (resolve) resolve(value);
}

async function withBusy(button, fn) {
  if (!button) return;
  const label = button.querySelector("span");
  const prevText = label ? label.textContent : button.textContent;
  const prevHtml = label ? null : button.innerHTML;
  button.disabled = true;
  if (label) label.textContent = "处理中…";
  else button.textContent = "处理中…";
  try {
    await fn();
  } catch (err) {
    toast(errText(err));
  } finally {
    if (label) label.textContent = prevText;
    else button.innerHTML = prevHtml;
    button.disabled = false;
    if (snapshot) renderSnapshot();
  }
}

function setPage(page) {
  if (!PAGE_TITLES[page]) return;
  currentPage = page;
  $$(".nav-item").forEach((item) => item.classList.toggle("active", item.dataset.page === page));
  $$(".page").forEach((node) => node.classList.toggle("hidden", node.id !== "page" + page[0].toUpperCase() + page.slice(1)));
  $("#pageTitle").textContent = PAGE_TITLES[page];
  try { if (location.hash !== "#" + page) history.replaceState(null, "", "#" + page); } catch (e) {}
  if (logsState.timer) {
    clearInterval(logsState.timer);
    logsState.timer = null;
  }
  if (page === "overview") {
    refreshSnapshot({ silent: true });
  } else if (page === "settings") {
    if (!settingsDirty) fillSettings();
    loadAutoLaunch();
    if (!$("#ngBackend").value && snapshot) $("#ngBackend").value = `127.0.0.1:${snapshot.port}`;
  } else if (page === "logs") {
    loadLogs();
    startLogTimer();
  } else if (page === "shares") {
    loadShares();
  } else if (page === "recycle") {
    loadRecycle();
  } else if (page === "about") {
    fillAbout();
  }
  if (snapshot) renderSnapshot();
}

async function refreshSnapshot({ silent = false } = {}) {
  try {
    const data = await invoke("get_snapshot");
    snapshot = data;
    renderSnapshot();
  } catch (err) {
    if (!silent) toast("读取服务状态失败：" + errText(err));
    $("#statusBadge").className = "badge bad";
    $("#statusBadge").textContent = "无法连接";
  }
}

function renderSnapshot() {
  if (!snapshot) return;
  const snap = snapshot;
  const running = snap.running;
  const locked = running && snap.locked;
  $("#sideVersion").textContent = "v" + snap.version;
  const badge = $("#statusBadge");
  badge.className = "badge " + (!running ? "bad" : locked ? "warn" : "ok");
  badge.textContent = !running ? "已停止" : locked ? "已锁定" : "运行中";
  if (currentPage === "overview") {
    $("#statusDot").className = "dot " + (!running ? "bad" : locked ? "warn" : "ok");
    $("#statusTitle").textContent = !running ? "服务已停止" : locked ? "服务已锁定" : "服务运行中";
    const hintText = `${running ? "端口 " + snap.port + " · " : ""}${snap.read_only ? "只读模式 · " : ""}共享目录 ${snap.root_dir}`;
    $("#statusHint").textContent = hintText;
    $("#statusHint").title = hintText;
    $("#btnStart").classList.toggle("hidden", running);
    $("#btnWeb").classList.toggle("hidden", !running);
    $("#btnLock").classList.toggle("hidden", !running || locked);
    $("#btnUnlock").classList.toggle("hidden", !running || !locked);
    $("#btnStop").classList.toggle("hidden", !running);
    renderUrls();
    $("#statUptime").textContent = running ? formatDuration(snap.stats.uptime_secs) : "—";
    $("#statUpload").textContent = formatSize(snap.stats.upload_bytes || 0);
    $("#statDownload").textContent = formatSize(snap.stats.download_bytes || 0);
    $("#statOnline").textContent = (snap.stats.online_clients || 0) + " 台";
    const total = snap.disk_total || 0;
    const free = snap.disk_free || 0;
    const bar = $("#diskBar");
    const diskText = $("#diskText");
    if (total > 0) {
      const pct = Math.min(100, ((total - free) / total) * 100);
      const lowSpace = free < 1024 * 1024 * 1024;
      const critical = free < 512 * 1024 * 1024 || pct >= 95;
      bar.style.width = pct.toFixed(1) + "%";
      bar.className = critical ? "bad" : (lowSpace || pct >= 88) ? "warn" : "";
      diskText.classList.toggle("disk-warn", critical || lowSpace);
      diskText.textContent = `已用 ${formatSize(total - free)} / 共 ${formatSize(total)} · 剩余 ${formatSize(free)}${lowSpace ? "（空间不足预警）" : ""}`;
    } else {
      bar.style.width = "0%";
      bar.className = "";
      diskText.classList.remove("disk-warn");
      diskText.textContent = "磁盘信息不可用";
    }
    $("#kvPort").textContent = String(snap.port);
    $("#kvBind").textContent = snap.bind_lan ? "允许局域网" : "仅本机";
    const setPath = (sel, val) => {
      const node = $(sel);
      if (!node) return;
      node.textContent = val || "—";
      node.title = val ? val + "（点击复制）" : "";
      node.classList.toggle("copyable", !!val);
    };
    setPath("#pathRoot", snap.root_dir);
    setPath("#pathData", snap.data_dir);
    setPath("#pathLog", snap.log_path);
    $("#lastError").textContent = snap.last_server_error || "无";
    $("#ovAdminPwd").textContent = snap.has_password ? "已设置" : "未启用（匿名访问）";
    $("#ovGuestPwd").textContent = snap.has_guest_password
      ? (snap.guest_subpath ? `已启用（/${snap.guest_subpath}）` : "已启用（全目录只读）")
      : "未启用";
    $("#ovAccessMode").textContent = snap.read_only ? "全局只读" : "读写";
    $("#errorCard").classList.toggle("has-error", !!snap.last_server_error);
    renderClients((snap.stats && snap.stats.clients) || []);
  }
  $("#pwdState").textContent = snap.has_password ? "已设置" : "未启用（匿名访问）";
  $("#guestPwdState").textContent = snap.has_guest_password
    ? (snap.guest_subpath ? `已启用（限定目录：/${snap.guest_subpath}）` : "已启用（全目录只读）")
    : "未启用";
  if (currentPage === "settings" && !settingsDirty) fillSettings();
  if (currentPage === "about") fillAbout();
}

function renderClients(clients) {
  const body = $("#clientsBody");
  const summary = $("#clientsSummary");
  if (!body) return;
  if (summary) summary.textContent = `${clients.length} 台在线`;
  body.innerHTML = "";
  if (!clients.length) {
    const tr = document.createElement("tr");
    const td = document.createElement("td");
    td.colSpan = 4;
    td.className = "muted";
    td.style.textAlign = "center";
    td.style.padding = "18px";
    td.textContent = "暂无活跃连接";
    tr.appendChild(td);
    body.appendChild(tr);
    return;
  }
  for (const c of clients) {
    const tr = document.createElement("tr");
    const cells = [
      [c.ip, "mono nowrap"],
      [c.idle_secs <= 3 ? "刚刚活跃" : `${c.idle_secs} 秒前`, "nowrap"],
      [String(c.requests || 0), "nowrap"],
      [c.last_path || "—", "mono path-cell"],
    ];
    for (const [text, cls] of cells) {
      const td = document.createElement("td");
      if (cls) td.className = cls;
      td.textContent = text;
      tr.appendChild(td);
    }
    body.appendChild(tr);
  }
}

function getUrlItems() {
  if (Array.isArray(snapshot.url_items)) return snapshot.url_items;
  return (snapshot.urls || []).map((url) => ({
    url,
    ip: "",
    name: url.includes("127.0.0.1") ? "本机回环" : "局域网",
    is_virtual: false,
    is_primary: false,
    is_loopback: url.includes("127.0.0.1"),
  }));
}

function renderUrls() {
  const allItems = getUrlItems();
  const key = (showAllUrls ? "1|" : "0|") + allItems.map((i) => `${i.url}:${i.name}:${i.is_primary ? 1 : 0}:${i.is_virtual ? 1 : 0}`).join("|");
  if (key === lastUrlsKey) return;
  lastUrlsKey = key;
  const list = $("#urlList");
  list.innerHTML = "";
  if (!allItems.length) {
    const span = document.createElement("span");
    span.className = "muted";
    span.textContent = "服务未运行";
    list.appendChild(span);
  } else {
    const mainItems = allItems.filter((i) => !i.is_virtual);
    const virtualItems = allItems.filter((i) => i.is_virtual);
    const visible = showAllUrls || !mainItems.length ? allItems : mainItems;

    for (const item of visible) {
      const url = item.url;
      const row = document.createElement("div");
      row.className = "url-row" + (item.is_virtual ? " is-virtual" : "");

      const info = document.createElement("div");
      info.className = "url-info";

      const open = document.createElement("button");
      open.className = "url-link";
      open.textContent = url;
      open.title = `在浏览器中打开（${item.name}）`;
      open.addEventListener("click", async () => {
        try { await invoke("open_url", { url }); } catch (err) { toast(errText(err)); }
      });

      const meta = document.createElement("div");
      meta.className = "url-meta";
      const iface = document.createElement("span");
      iface.className = "url-iface";
      iface.textContent = item.name || "网卡";
      iface.title = item.name || "";
      meta.appendChild(iface);
      if (item.is_primary && !item.is_loopback) {
        const tag = document.createElement("span");
        tag.className = "url-tag primary";
        tag.textContent = "推荐";
        meta.appendChild(tag);
      } else if (item.is_virtual) {
        const tag = document.createElement("span");
        tag.className = "url-tag";
        tag.textContent = "虚拟";
        meta.appendChild(tag);
      }

      info.append(open, meta);

      const qr = document.createElement("button");
      qr.className = "url-copy";
      qr.textContent = "二维码";
      qr.addEventListener("click", () => openQrModal(url));
      const copy = document.createElement("button");
      copy.className = "url-copy";
      copy.textContent = "复制";
      copy.addEventListener("click", async () => {
        if (await copyText(url)) toast("地址已复制", "success");
        else toast("复制失败，请手动选择");
      });
      row.append(info, qr, copy);
      list.appendChild(row);
    }

    if (virtualItems.length && mainItems.length) {
      const toggle = document.createElement("button");
      toggle.className = "url-toggle";
      toggle.type = "button";
      toggle.textContent = showAllUrls
        ? `收起虚拟/其他网卡（${virtualItems.length}）`
        : `显示虚拟/其他网卡（${virtualItems.length}）`;
      toggle.addEventListener("click", () => {
        showAllUrls = !showAllUrls;
        lastUrlsKey = null;
        renderUrls();
      });
      list.appendChild(toggle);
    }
  }
  $("#urlHint").textContent = allItems.length
    ? "优先使用标记「推荐」的物理网卡地址；点击地址可直接访问。"
    : "服务启动后自动生成局域网访问端点。";
}

let currentQrUrl = "";
function openQrModal(url) {
  currentQrUrl = url;
  const box = $("#qrCanvas");
  box.innerHTML = "";
  try {
    box.appendChild(createQrSvg(url, 210));
  } catch (err) {
    toast(errText(err));
    return;
  }
  $("#qrUrl").textContent = url;
  $("#qrModal").classList.add("open");
}

function closeQrModal() {
  $("#qrModal").classList.remove("open");
}

async function loadAutoLaunch() {
  try {
    const enabled = await invoke("get_auto_launch");
    $("#setAutoLaunch").checked = !!enabled;
  } catch (e) {}
}

function fillSettings() {
  if (!snapshot) return;
  const snap = snapshot;
  $("#setPort").value = snap.port;
  $("#setBind").value = snap.bind_lan ? "lan" : "local";
  $("#setRoot").value = snap.root_dir;
  $("#setUploadLimit").value = snap.upload_limit_mb;
  $("#setConflict").value = snap.conflict_mode;
  $("#setZip").value = snap.zip_compress;
  $("#setIncludeFolder").checked = !!snap.zip_include_folder;
  $("#setRecycleDays").value = snap.recycle_days;
  $("#setSessionHours").value = snap.session_hours;
  $("#setMaxFailures").value = snap.max_login_failures;
  $("#setBlockMinutes").value = snap.login_block_minutes;
  $("#setAutoStart").checked = !!snap.auto_start;
  $("#setReadOnly").checked = !!snap.read_only;
  syncCustomSelects();
  $("#pwdState").textContent = snap.has_password ? "已设置" : "未启用（匿名访问）";
  $("#guestSubpath").value = snap.guest_subpath || "";
  $("#guestPwdState").textContent = snap.has_guest_password
    ? (snap.guest_subpath ? `已启用（限定目录：/${snap.guest_subpath}）` : "已启用（全目录只读）")
    : "未启用";
  if (!$("#ngBackend").value) $("#ngBackend").value = `127.0.0.1:${snap.port}`;
  if (!fileTypesDirty) renderFileTypesEditor(snap.file_types || []);
}

function createFileTypeRow(item = { key: "", label: "", exts: [] }) {
  const row = document.createElement("div");
  row.className = "ft-row";
  row.dataset.key = item.key || "";
  const labelInput = document.createElement("input");
  labelInput.type = "text";
  labelInput.className = "ft-label";
  labelInput.maxLength = 24;
  labelInput.placeholder = "分类名称，如 图纸";
  labelInput.value = item.label || "";

  const extsInput = document.createElement("input");
  extsInput.type = "text";
  extsInput.className = "ft-exts";
  extsInput.placeholder = "后缀，如 dwg, dxf, pdf";
  extsInput.value = Array.isArray(item.exts) ? item.exts.join(", ") : "";

  const delBtn = document.createElement("button");
  delBtn.type = "button";
  delBtn.className = "btn btn-sm";
  delBtn.textContent = "删除";
  delBtn.addEventListener("click", () => {
    fileTypesDirty = true;
    row.remove();
  });
  labelInput.addEventListener("input", () => { fileTypesDirty = true; });
  extsInput.addEventListener("input", () => { fileTypesDirty = true; });

  row.append(labelInput, extsInput, delBtn);
  return row;
}

function renderFileTypesEditor(items) {
  const list = $("#fileTypesList");
  if (!list) return;
  list.innerHTML = "";
  for (const item of items) {
    list.appendChild(createFileTypeRow(item));
  }
}

async function saveFileTypes() {
  const rows = $$("#fileTypesList .ft-row");
  const list = [];
  for (const row of rows) {
    const label = row.querySelector(".ft-label").value.trim();
    const rawExts = row.querySelector(".ft-exts").value.trim();
    if (!label && !rawExts) continue;
    if (!label || !rawExts) {
      toast("请填写完整的分类名称与后缀列表", "warning");
      return;
    }
    const exts = rawExts.split(/[,，;\s]+/).map((s) => s.replace(/^\.+/, "").trim().toLowerCase()).filter(Boolean);
    if (!exts.length) {
      toast(`分类「${label}」至少需要一个有效后缀`, "warning");
      return;
    }
    list.push({ key: row.dataset.key || "", label, exts });
  }
  const btn = $("#btnSaveFileTypes");
  btn.disabled = true;
  btn.textContent = "保存中…";
  try {
    const snap = await invoke("save_file_types", { fileTypes: list });
    snapshot = snap;
    fileTypesDirty = false;
    renderFileTypesEditor(snap.file_types || []);
    toast("文件类型筛选已保存，刷新 Web 页即生效", "success");
  } catch (err) {
    toast(errText(err));
  } finally {
    btn.disabled = false;
    btn.textContent = "保存类型设置";
  }
}

async function resetFileTypes() {
  const ok = await confirmDialog("恢复系统默认的文件类型与后缀分类？", {
    title: "恢复默认分类", okText: "恢复默认",
  });
  if (!ok) return;
  try {
    const snap = await invoke("reset_file_types");
    snapshot = snap;
    fileTypesDirty = false;
    renderFileTypesEditor(snap.file_types || []);
    toast("已恢复默认文件类型分类", "success");
  } catch (err) {
    toast(errText(err));
  }
}

function fillAbout() {
  if (!snapshot) return;
  $("#aboutVersion").textContent = "NetFile v" + snapshot.version;
  $("#aboutData").textContent = snapshot.data_dir;
  $("#aboutLog").textContent = snapshot.log_path;
  $("#aboutRoot").textContent = snapshot.root_dir;
}

async function saveSettings(event) {
  event.preventDefault();
  const number = (id) => Number($(id).value);
  const payload = {
    port: number("#setPort"),
    bindLan: $("#setBind").value === "lan",
    rootDir: $("#setRoot").value.trim(),
    uploadLimitMb: number("#setUploadLimit"),
    conflictMode: $("#setConflict").value,
    zipCompress: $("#setZip").value,
    zipIncludeFolder: $("#setIncludeFolder").checked,
    recycleDays: number("#setRecycleDays"),
    sessionHours: number("#setSessionHours"),
    maxLoginFailures: number("#setMaxFailures"),
    loginBlockMinutes: number("#setBlockMinutes"),
    autoStart: $("#setAutoStart").checked,
    readOnly: $("#setReadOnly").checked,
  };
  if (!payload.rootDir) { toast("共享目录不能为空", "warning"); return; }
  const checks = [
    ["监听端口", payload.port, 1, 65535],
    ["上传限制", payload.uploadLimitMb, 0, 10 * 1024 * 1024],
    ["回收站保留天数", payload.recycleDays, 1, 3650],
    ["登录有效期", payload.sessionHours, 1, 720],
    ["登录失败上限", payload.maxLoginFailures, 3, 100],
    ["封禁时长", payload.loginBlockMinutes, 1, 1440],
  ];
  for (const [label, value, min, max] of checks) {
    if (!Number.isInteger(value) || value < min || value > max) {
      toast(`${label}必须是 ${min}-${max} 之间的整数`, "warning");
      return;
    }
  }
  const buttons = $$(".js-save-settings");
  buttons.forEach((b) => { b.disabled = true; b.textContent = "保存中…"; });
  try {
    const result = await invoke("save_settings", { settings: payload });
    snapshot = result.snapshot;
    settingsDirty = false;
    toast(result.message || "设置已保存", "success");
    renderSnapshot();
    fillSettings();
  } catch (err) {
    toast(errText(err));
  } finally {
    buttons.forEach((b) => { b.disabled = false; b.textContent = "保存设置"; });
  }
}

async function resetPassword() {
  const next = $("#newPwd").value;
  if (next !== $("#newPwd2").value) { toast("两次输入的新密码不一致", "warning"); return; }
  if (!next) {
    const ok = await confirmDialog("清空密码将允许局域网匿名访问，确认继续？", {
      title: "清除访问密码", okText: "清除",
    });
    if (!ok) return;
  }
  try {
    const snap = await invoke("reset_password", { newPassword: next });
    snapshot = snap;
    $("#newPwd").value = "";
    $("#newPwd2").value = "";
    renderSnapshot();
    toast(next ? "访问密码已重置，网页登录已失效" : "访问密码已清除", "success");
  } catch (err) {
    toast(errText(err));
  }
}

async function resetGuestPassword() {
  const next = $("#guestPwd").value;
  if (next !== $("#guestPwd2").value) { toast("两次输入的访客密码不一致", "warning"); return; }
  const subpath = $("#guestSubpath").value.trim();
  if (!next && snapshot && snapshot.has_guest_password) {
    const ok = await confirmDialog("清空访客密码将禁用只读访客账号，确认继续？", {
      title: "关闭只读访客账号", okText: "确定关闭",
    });
    if (!ok) return;
  }
  try {
    const snap = await invoke("reset_guest_password", { newPassword: next, guestSubpath: subpath });
    snapshot = snap;
    $("#guestPwd").value = "";
    $("#guestPwd2").value = "";
    renderSnapshot();
    toast(next ? "只读访客账号设置已保存" : "已关闭只读访客账号", "success");
  } catch (err) {
    toast(errText(err));
  }
}

async function loadShares() {
  try {
    const data = await invoke("get_shares");
    renderShares((data && data.items) || []);
  } catch (err) {
    toast("读取临时分享失败：" + errText(err));
  }
}

function renderShares(items) {
  const table = $("#sharesTable");
  const body = $("#sharesBody");
  const empty = $("#sharesEmpty");
  const summary = $("#sharesSummary");
  if (summary) summary.textContent = `共 ${items.length} 条临时分享记录`;
  body.innerHTML = "";
  empty.classList.toggle("hidden", items.length > 0);
  table.classList.toggle("hidden", items.length === 0);
  const urls = (snapshot && snapshot.urls) || [];
  const base = urls.find((u) => !u.includes("127.0.0.1")) || urls[0] || `http://127.0.0.1:${(snapshot && snapshot.port) || 8888}`;
  for (const item of items) {
    const tr = document.createElement("tr");
    const statusText = item.expired ? "已过期" : item.exhausted ? "次数已满" : "有效中";
    const bad = item.expired || item.exhausted;
    if (bad) tr.className = "fail";

    const tdName = document.createElement("td");
    tdName.className = "path-cell";
    const b = document.createElement("b");
    b.textContent = item.name + (item.is_dir ? "（文件夹）" : "");
    const sub = document.createElement("div");
    sub.className = "muted mono";
    sub.style.fontSize = "11px";
    sub.textContent = "/" + item.rel_path + (item.note ? ` · ${item.note}` : "");
    tdName.append(b, sub);
    tr.appendChild(tdName);

    const cells = [
      [statusText, "nowrap " + (bad ? "status-bad" : "status-ok")],
      [item.has_code ? "已设" : "无", "nowrap"],
      [item.max_downloads ? `${item.downloads} / ${item.max_downloads}` : `${item.downloads} 次`, "nowrap"],
      [item.expires_time || "长期有效", "nowrap"],
    ];
    for (const [text, cls] of cells) {
      const td = document.createElement("td");
      td.className = cls;
      td.textContent = text;
      tr.appendChild(td);
    }

    const tdAct = document.createElement("td");
    tdAct.className = "nowrap";
    const shareUrl = `${base}/s/${item.id}`;
    const copyBtn = document.createElement("button");
    copyBtn.className = "btn btn-sm";
    copyBtn.style.marginRight = "6px";
    copyBtn.textContent = "复制";
    copyBtn.addEventListener("click", async () => {
      if (await copyText(shareUrl)) toast("分享链接已复制", "success");
      else toast("复制失败");
    });
    const delBtn = document.createElement("button");
    delBtn.className = "btn btn-sm danger";
    delBtn.textContent = "撤销";
    delBtn.addEventListener("click", async () => {
      try {
        await invoke("delete_share", { id: item.id });
        toast("已撤销分享", "info");
        loadShares();
      } catch (err) {
        toast(errText(err));
      }
    });
    tdAct.append(copyBtn, delBtn);
    tr.appendChild(tdAct);
    body.appendChild(tr);
  }
}

async function pickRoot() {
  try {
    const picked = await invoke("pick_directory", { current: $("#setRoot").value.trim() });
    if (picked) {
      $("#setRoot").value = picked;
      settingsDirty = true;
    }
  } catch (err) {
    toast(errText(err));
  }
}

let proxyKind = "nginx";

function selectProxyKind(kind) {
  proxyKind = kind || "nginx";
  $$("#proxyKindTabs button").forEach((btn) => {
    btn.classList.toggle("active", btn.dataset.proxy === proxyKind);
  });
  const listenInput = $("#ngListen");
  const listenField = $("#ngListenField");
  if (listenInput) listenInput.disabled = proxyKind === "iis";
  if (listenField) listenField.classList.toggle("muted", proxyKind === "iis");
  if (nginxText) generateNginx();
}

async function generateNginx() {
  const backend = $("#ngBackend").value.trim() || `127.0.0.1:${snapshot ? snapshot.port : 8888}`;
  const prefix = $("#ngPrefix").value.trim();
  const listen = $("#ngListen").value.trim();
  try {
    const text = await invoke("generate_nginx", { backend, prefix, listen, kind: proxyKind });
    nginxText = text;
    $("#nginxOutput").textContent = text;
    $("#btnCopyNginx").disabled = false;
  } catch (err) {
    toast(errText(err));
  }
}

function startLogTimer() {
  if (logsState.timer || !$("#autoLogs").checked) return;
  logsState.timer = setInterval(() => {
    if (currentPage === "logs" && document.visibilityState === "visible") loadLogs({ silent: true });
  }, 3000);
}

function selectSettingsTab(tab) {
  settingsTab = tab || "basic";
  $$("#settingsTabs button").forEach((btn) => {
    btn.classList.toggle("active", btn.dataset.tab === settingsTab);
  });
  $$("#pageSettings .settings-panel").forEach((panel) => {
    panel.classList.toggle("hidden", panel.dataset.tab !== settingsTab);
  });
}

async function loadLogs({ silent = false } = {}) {
  try {
    const data = await invoke("get_logs", {
      kind: logsState.kind,
      page: logsState.page,
      pageSize: 50,
      query: logsState.query,
    });
    logsState.total = data.total || 0;
    logsState.totalPages = data.total_pages || 1;
    logsState.page = data.page || 1;
    renderLogs(data.items || []);
  } catch (err) {
    if (!silent) toast("读取日志失败：" + errText(err));
  }
}

function renderLogs(items) {
  const table = $("#logTable");
  const head = table.querySelector("thead");
  const body = table.querySelector("tbody");
  head.innerHTML = "";
  body.innerHTML = "";
  const access = logsState.kind === "access";
  const columns = access
    ? ["时间", "客户端", "方法", "路径", "状态", "耗时"]
    : ["时间", "文件", "大小", "客户端", "结果"];
  const row = document.createElement("tr");
  for (const text of columns) {
    const th = document.createElement("th");
    th.textContent = text;
    row.appendChild(th);
  }
  head.appendChild(row);
  if (!items.length) {
    const empty = document.createElement("tr");
    const td = document.createElement("td");
    td.colSpan = columns.length;
    td.className = "muted";
    td.style.textAlign = "center";
    td.style.padding = "26px";
    td.textContent = "暂无记录";
    empty.appendChild(td);
    body.appendChild(empty);
  }
  for (const item of items) {
    const tr = document.createElement("tr");
    const cell = (text, cls = "") => {
      const td = document.createElement("td");
      if (cls) td.className = cls;
      td.textContent = text;
      tr.appendChild(td);
      return td;
    };
    if (access) {
      if (item.status >= 400) tr.className = "fail";
      cell(item.time, "nowrap");
      cell(item.ip, "mono nowrap");
      cell(item.method, "mono");
      cell(item.path, "mono path-cell");
      cell(String(item.status), "mono " + (item.status >= 400 ? "status-bad" : "status-ok"));
      cell(item.ms + " ms", "nowrap");
    } else {
      const failed = String(item.result || "").startsWith("失败");
      if (failed) tr.className = "fail";
      cell(item.time, "nowrap");
      cell(item.name);
      cell(item.size ? formatSize(item.size) : "—", "nowrap");
      cell(item.ip, "mono nowrap");
      cell(item.result);
    }
    body.appendChild(tr);
  }
  const pager = $("#logPager");
  pager.innerHTML = "";
  const info = document.createElement("div");
  info.className = "pager-info";
  info.textContent = `共 ${logsState.total} 条 · 第 ${logsState.page} / ${logsState.totalPages} 页`;
  const buttons = document.createElement("div");
  buttons.className = "pager-btns";
  const mk = (label, delta, disabled) => {
    const button = document.createElement("button");
    button.className = "page-btn";
    button.textContent = label;
    button.disabled = disabled;
    button.addEventListener("click", () => {
      logsState.page += delta;
      loadLogs();
    });
    buttons.appendChild(button);
  };
  mk("上一页", -1, logsState.page <= 1);
  mk("下一页", 1, logsState.page >= logsState.totalPages);
  pager.append(info, buttons);
}

function selectKind(kind) {
  logsState.kind = kind;
  logsState.page = 1;
  $$("#logKinds button").forEach((button) => button.classList.toggle("active", button.dataset.kind === kind));
  loadLogs();
}

async function loadRecycle() {
  try {
    const data = await invoke("get_recycle");
    recycleState.entries = data.entries || [];
    recycleState.days = data.days ?? 30;
    recycleState.selected.clear();
    $("#recycleDays").textContent = String(recycleState.days);
    renderRecycle();
  } catch (err) {
    toast("读取回收站失败：" + errText(err));
  }
}

function renderRecycle() {
  const table = $("#recycleTable");
  const head = table.querySelector("thead");
  const body = table.querySelector("tbody");
  head.innerHTML = "";
  body.innerHTML = "";
  const tableRow = document.createElement("tr");
  const checkTh = document.createElement("th");
  checkTh.className = "col-check";
  const checkAll = document.createElement("input");
  checkAll.type = "checkbox";
  const syncCheckAll = () => {
    const total = recycleState.entries.length;
    const selected = recycleState.selected.size;
    checkAll.checked = total > 0 && selected === total;
    checkAll.indeterminate = selected > 0 && selected < total;
    $("#btnRestoreRecycle").disabled = selected === 0;
    $("#btnPurgeRecycle").disabled = selected === 0;
    $("#btnClearRecycle").disabled = total === 0;
    const summary = $("#recycleSummary");
    if (summary) summary.textContent = selected > 0 ? `共 ${total} 项 · 已选 ${selected} 项` : `共 ${total} 项`;
  };
  checkAll.addEventListener("change", () => {
    recycleState.selected.clear();
    if (checkAll.checked) recycleState.entries.forEach((entry) => recycleState.selected.add(entry.name));
    body.querySelectorAll("input[type='checkbox']").forEach((cb) => {
      cb.checked = checkAll.checked;
    });
    syncCheckAll();
  });
  checkTh.appendChild(checkAll);
  tableRow.append(checkTh);
  for (const text of ["名称", "原位置", "删除时间", "大小", "剩余"]) {
    const th = document.createElement("th");
    th.textContent = text;
    tableRow.appendChild(th);
  }
  head.appendChild(tableRow);
  $("#recycleEmpty").classList.toggle("hidden", recycleState.entries.length > 0);
  table.classList.toggle("hidden", recycleState.entries.length === 0);
  for (const entry of recycleState.entries) {
    const tr = document.createElement("tr");
    const tdCheck = document.createElement("td");
    tdCheck.className = "col-check";
    const check = document.createElement("input");
    check.type = "checkbox";
    check.checked = recycleState.selected.has(entry.name);
    check.addEventListener("change", () => {
      if (check.checked) recycleState.selected.add(entry.name);
      else recycleState.selected.delete(entry.name);
      syncCheckAll();
    });
    tdCheck.appendChild(check);
    const time = new Date(entry.deleted_ts * 1000).toLocaleString("zh-CN", { hour12: false });
    const days = entry.days_left <= 0 ? "不足 1 天" : entry.days_left + " 天";
    tr.append(tdCheck);
    for (const [text, cls] of [
      [entry.name, ""],
      ["/" + entry.orig, "path-cell"],
      [time, "nowrap"],
      [entry.is_dir ? "文件夹" : formatSize(entry.size), "nowrap"],
      [days, "nowrap"],
    ]) {
      const td = document.createElement("td");
      if (cls) td.className = cls;
      td.textContent = text;
      tr.appendChild(td);
    }
    body.appendChild(tr);
  }
  syncCheckAll();
}

async function recycleAction(kind) {
  const names = Array.from(recycleState.selected);
  if (kind !== "clear" && !names.length) { toast("请先选中要操作的条目", "warning"); return; }
  if (kind === "clear" && !recycleState.entries.length) { toast("回收站已经为空", "info"); return; }
  if (kind === "purge" || kind === "clear") {
    const message = kind === "purge"
      ? `永久删除选中的 ${names.length} 项？此操作不可恢复。`
      : `清空回收站全部 ${recycleState.entries.length} 项？此操作不可恢复。`;
    const ok = await confirmDialog(message, {
      title: kind === "purge" ? "永久删除" : "清空回收站",
      okText: kind === "purge" ? "永久删除" : "清空",
    });
    if (!ok) return;
  }
  try {
    let result;
    if (kind === "restore") result = await invoke("restore_recycle", { names });
    else if (kind === "purge") result = await invoke("purge_recycle", { names });
    else result = await invoke("clear_recycle");
    const failures = result.failures || [];
    toast(`完成：成功 ${result.ok} 项` + (failures.length ? `，失败 ${failures.length} 项` : ""),
      failures.length ? "warning" : "success");
    loadRecycle();
  } catch (err) {
    toast(errText(err));
  }
}

let activeSelect = null;
const customSelects = [];

function closeCustomSelect() {
  if (!activeSelect) return;
  activeSelect.wrap.classList.remove("open");
  activeSelect.menu.classList.add("hidden");
  activeSelect = null;
}

function syncCustomSelects() {
  for (const cs of customSelects) cs.sync();
}

function enhanceSelect(select) {
  if (!select || select.dataset.enhanced) return;
  select.dataset.enhanced = "1";
  select.classList.add("hidden");
  const wrap = document.createElement("div");
  wrap.className = "cselect";
  const btn = document.createElement("button");
  btn.type = "button";
  btn.className = "cselect-btn";
  const label = document.createElement("span");
  label.className = "cselect-label";
  const caret = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  caret.setAttribute("class", "cselect-caret");
  caret.setAttribute("viewBox", "0 0 24 24");
  caret.setAttribute("fill", "none");
  caret.setAttribute("stroke", "currentColor");
  caret.setAttribute("stroke-width", "2");
  caret.setAttribute("stroke-linecap", "round");
  caret.setAttribute("stroke-linejoin", "round");
  const path = document.createElementNS("http://www.w3.org/2000/svg", "path");
  path.setAttribute("d", "m6 9 6 6 6-6");
  caret.appendChild(path);
  btn.append(label, caret);
  wrap.appendChild(btn);
  select.parentNode.insertBefore(wrap, select.nextSibling);

  const menu = document.createElement("div");
  menu.className = "cselect-menu hidden";
  document.body.appendChild(menu);

  const sync = () => {
    const opt = select.options[select.selectedIndex];
    label.textContent = opt ? opt.textContent : "";
  };

  const renderMenu = () => {
    menu.innerHTML = "";
    for (const opt of Array.from(select.options)) {
      const item = document.createElement("button");
      item.type = "button";
      item.className = "cselect-opt" + (opt.value === select.value ? " active" : "");
      const span = document.createElement("span");
      span.textContent = opt.textContent;
      item.appendChild(span);
      if (opt.value === select.value) {
        const chk = document.createElementNS("http://www.w3.org/2000/svg", "svg");
        chk.setAttribute("viewBox", "0 0 24 24");
        chk.setAttribute("fill", "none");
        chk.setAttribute("stroke", "currentColor");
        chk.setAttribute("stroke-width", "2.2");
        chk.setAttribute("stroke-linecap", "round");
        chk.setAttribute("stroke-linejoin", "round");
        const p = document.createElementNS("http://www.w3.org/2000/svg", "path");
        p.setAttribute("d", "m5 12 5 5L20 6");
        chk.appendChild(p);
        item.appendChild(chk);
      }
      item.addEventListener("click", () => {
        if (select.value !== opt.value) {
          select.value = opt.value;
          select.dispatchEvent(new Event("change", { bubbles: true }));
        }
        sync();
        closeCustomSelect();
        btn.focus();
      });
      menu.appendChild(item);
    }
  };

  const openMenu = () => {
    if (activeSelect && activeSelect.wrap === wrap) {
      closeCustomSelect();
      return;
    }
    closeCustomSelect();
    renderMenu();
    const rect = btn.getBoundingClientRect();
    menu.style.minWidth = rect.width + "px";
    menu.classList.remove("hidden");
    const mh = menu.offsetHeight || 160;
    const below = window.innerHeight - rect.bottom;
    const top = below >= mh + 8 || below >= rect.top ? rect.bottom + 4 : Math.max(8, rect.top - mh - 4);
    menu.style.left = Math.min(rect.left, window.innerWidth - menu.offsetWidth - 8) + "px";
    menu.style.top = top + "px";
    wrap.classList.add("open");
    activeSelect = { wrap, menu, btn };
  };

  btn.addEventListener("click", (e) => {
    e.stopPropagation();
    openMenu();
  });
  select.addEventListener("change", sync);
  sync();
  customSelects.push({ sync });
}

function initChrome() {
  $$("select").forEach(enhanceSelect);
  document.addEventListener("click", (e) => {
    if (activeSelect && !activeSelect.wrap.contains(e.target) && !activeSelect.menu.contains(e.target)) {
      closeCustomSelect();
    }
  });
  window.addEventListener("resize", closeCustomSelect);
  window.addEventListener("scroll", (e) => {
    if (activeSelect && activeSelect.menu.contains(e.target)) return;
    closeCustomSelect();
  }, true);
  ["#pathRoot", "#pathData", "#pathLog"].forEach((sel) => {
    const node = $(sel);
    if (!node) return;
    node.addEventListener("click", async () => {
      const text = node.textContent.trim();
      if (!text || text === "—") return;
      if (await copyText(text)) toast("路径已复制", "success");
    });
  });
  $$(".nav-item").forEach((item) => {
    item.addEventListener("click", () => setPage(item.dataset.page));
  });
  $("#btnStart").addEventListener("click", () => withBusy($("#btnStart"), async () => {
    snapshot = await invoke("start_server");
    renderSnapshot();
    toast("服务已启动", "success");
  }));
  $("#btnStop").addEventListener("click", () => withBusy($("#btnStop"), async () => {
    snapshot = await invoke("stop_server");
    renderSnapshot();
    toast("服务已停止", "info");
  }));
  $("#btnWeb").addEventListener("click", () => withBusy($("#btnWeb"), async () => {
    const url = await invoke("open_web");
    toast("已在浏览器打开：" + url, "success");
  }));
  $("#btnAboutWeb").addEventListener("click", () => withBusy($("#btnAboutWeb"), async () => {
    const url = await invoke("open_web");
    toast("已在浏览器打开：" + url, "success");
  }));
  $("#btnLock").addEventListener("click", async () => {
    const ok = await confirmDialog("锁定后将拒绝所有 Web 客户端请求，确认锁定服务？", {
      title: "锁定服务", okText: "锁定",
    });
    if (!ok) return;
    withBusy($("#btnLock"), async () => {
      snapshot = await invoke("set_locked", { locked: true });
      renderSnapshot();
      toast("服务已锁定", "warning");
    });
  });
  $("#btnUnlock").addEventListener("click", () => withBusy($("#btnUnlock"), async () => {
    snapshot = await invoke("set_locked", { locked: false });
    renderSnapshot();
    toast("服务已解锁", "success");
  }));
  $("#btnOpenDir").addEventListener("click", () => withBusy($("#btnOpenDir"), () => invoke("open_shared_dir")));
  $("#btnOpenData").addEventListener("click", () => withBusy($("#btnOpenData"), () => invoke("open_data_dir")));
  $("#btnOpenLogs").addEventListener("click", () => withBusy($("#btnOpenLogs"), () => invoke("open_logs_dir")));
let updateInfo = null;
let updatePollTimer = null;
let updateBusy = false;

function closeUpdateModal() {
  if (updateBusy) return;
  $("#updateModal")?.classList.remove("open");
}

function cleanReleaseNotes(text) {
  return String(text || "")
    .replace(/^#{1,6}\s*/gm, "")
    .replace(/\*\*([^*]+)\*\*/g, "$1")
    .replace(/`([^`]+)`/g, "$1")
    .trim();
}

function renderUpdateInfo(info) {
  const modal = $("#updateModal");
  if (!modal || !info) return;
  const badge = $("#updateBadge");
  const title = $("#updateTitle");
  const meta = $("#updateMeta");
  const notes = $("#updateNotes");
  const mirrorRow = $("#updateMirrorRow");
  const progressWrap = $("#updateProgressWrap");
  const startBtn = $("#btnStartUpdate");
  const relBtn = $("#btnOpenRelease");
  const restartBtn = $("#btnRestartApp");

  restartBtn.classList.add("hidden");
  progressWrap.classList.add("hidden");
  relBtn.classList.toggle("hidden", !info.release_url);
  if (info.has_update) {
    title.textContent = `发现新版本 v${info.latest_version}`;
    badge.className = "badge ok";
    badge.textContent = "可更新";
    meta.textContent = `当前 v${info.current_version} → 最新 v${info.latest_version} · 匹配文件：${info.asset_name}`;
    mirrorRow.classList.remove("hidden");
    startBtn.classList.remove("hidden");
    startBtn.disabled = false;
    const cleaned = cleanReleaseNotes(info.notes);
    if (cleaned) {
      notes.textContent = cleaned;
      notes.classList.remove("hidden");
    } else {
      notes.classList.add("hidden");
    }
  } else {
    title.textContent = `当前已是最新版本`;
    badge.className = "badge ok";
    badge.textContent = `v${info.current_version}`;
    meta.textContent = `当前版本 v${info.current_version} 已是最新发布版本。`;
    mirrorRow.classList.add("hidden");
    notes.classList.add("hidden");
    startBtn.classList.add("hidden");
  }
  modal.classList.add("open");
}

async function checkUpdate() {
  const btn = $("#btnCheckUpdate");
  const mirror = ($("#updateMirror")?.value || "").trim();
  if (btn) {
    btn.disabled = true;
    const sp = btn.querySelector("span");
    if (sp) sp.textContent = "检查中…";
  }
  try {
    const info = await invoke("check_update", { mirror });
    updateInfo = info;
    renderUpdateInfo(info);
  } catch (err) {
    toast(errText(err));
  } finally {
    if (btn) {
      btn.disabled = false;
      const sp = btn.querySelector("span");
      if (sp) sp.textContent = "检查更新";
    }
  }
}

async function startUpdate() {
  if (!updateInfo || !updateInfo.has_update) return;
  const mirror = ($("#updateMirror")?.value || "").trim();
  const startBtn = $("#btnStartUpdate");
  const closeBtn = $("#btnCloseUpdate");
  updateBusy = true;
  startBtn.disabled = true;
  if (closeBtn) closeBtn.disabled = true;
  $("#updateProgressWrap").classList.remove("hidden");
  $("#updateBar").style.width = "4%";
  $("#updateProgressText").textContent = "正在连接加速节点…";
  try {
    await invoke("start_update", {
      tag: updateInfo.tag,
      assetName: updateInfo.asset_name,
      downloadUrl: updateInfo.download_url,
      mirror,
    });
    pollUpdateStatus();
  } catch (err) {
    toast(errText(err));
    updateBusy = false;
    startBtn.disabled = false;
    if (closeBtn) closeBtn.disabled = false;
  }
}

function pollUpdateStatus() {
  if (updatePollTimer) clearInterval(updatePollTimer);
  const tick = async () => {
    try {
      const st = await invoke("get_update_status");
      if (!st) return;
      const bar = $("#updateBar");
      const text = $("#updateProgressText");
      const startBtn = $("#btnStartUpdate");
      const restartBtn = $("#btnRestartApp");
      if (st.phase === "downloading") {
        const pct = st.total > 0 ? Math.min(95, (st.downloaded / st.total) * 95) : 35;
        bar.style.width = pct.toFixed(1) + "%";
        const sizeInfo = st.total > 0
          ? `${formatSize(st.downloaded)} / ${formatSize(st.total)}`
          : formatSize(st.downloaded);
        text.textContent = `${st.message}（${sizeInfo}）`;
      } else if (st.phase === "verifying" || st.phase === "applying") {
        bar.style.width = "98%";
        text.textContent = st.message;
      } else if (st.phase === "ready") {
        clearInterval(updatePollTimer);
        updatePollTimer = null;
        updateBusy = false;
        const closeBtn = $("#btnCloseUpdate");
        if (closeBtn) closeBtn.disabled = false;
        bar.style.width = "100%";
        text.textContent = st.message;
        startBtn.classList.add("hidden");
        restartBtn.classList.remove("hidden");
        toast("新版本校验通过，点击「立即重启生效」完成更新", "success");
      } else if (st.phase === "error") {
        clearInterval(updatePollTimer);
        updatePollTimer = null;
        updateBusy = false;
        const closeBtn = $("#btnCloseUpdate");
        if (closeBtn) closeBtn.disabled = false;
        bar.style.width = "0%";
        text.textContent = st.message;
        startBtn.disabled = false;
        toast(st.message);
      }
    } catch (e) {}
  };
  tick();
  updatePollTimer = setInterval(tick, 400);
}

async function restartAfterUpdate() {
  const btn = $("#btnRestartApp");
  if (btn) {
    btn.disabled = true;
    btn.textContent = "正在重启…";
  }
  try {
    await invoke("restart_app");
    if (hasAdminHttp) {
      toast("新版本正在重启，请 2 秒后刷新页面", "info");
      setTimeout(() => location.reload(), 2200);
    }
  } catch (err) {
    toast(errText(err));
    if (btn) {
      btn.disabled = false;
      btn.textContent = "立即重启生效";
    }
  }
}

  $("#btnAboutData").addEventListener("click", () => withBusy($("#btnAboutData"), () => invoke("open_data_dir")));
  $("#btnCheckUpdate")?.addEventListener("click", checkUpdate);
  $("#btnStartUpdate")?.addEventListener("click", startUpdate);
  $("#btnRestartApp")?.addEventListener("click", restartAfterUpdate);
  $("#btnCloseUpdate")?.addEventListener("click", closeUpdateModal);
  $("#updateModal")?.addEventListener("mousedown", (event) => {
    if (event.target === $("#updateModal")) closeUpdateModal();
  });
  $("#btnOpenRelease")?.addEventListener("click", () => {
    if (updateInfo && updateInfo.release_url) {
      invoke("open_url", { url: updateInfo.release_url }).catch((e) => toast(errText(e)));
    }
  });
  $("#btnAboutLogs").addEventListener("click", () => withBusy($("#btnAboutLogs"), () => invoke("open_logs_dir")));
  $("#btnOpenRepo").addEventListener("click", () => withBusy($("#btnOpenRepo"), () => invoke("open_url", {
    url: "https://github.com/time2045/rust-netfile",
  })));
  $$("#settingsTabs button").forEach((button) => {
    button.addEventListener("click", () => selectSettingsTab(button.dataset.tab));
  });
  selectSettingsTab(settingsTab);
  $("#btnPickRoot").addEventListener("click", pickRoot);
  $("#settingsForm").addEventListener("submit", saveSettings);
  $("#settingsForm").addEventListener("input", () => { settingsDirty = true; });
  $("#settingsForm").addEventListener("change", () => { settingsDirty = true; });
  $("#btnResetPwd").addEventListener("click", () => withBusy($("#btnResetPwd"), resetPassword));
  $("#btnResetGuestPwd")?.addEventListener("click", () => withBusy($("#btnResetGuestPwd"), resetGuestPassword));
  $("#btnAddFileType")?.addEventListener("click", () => {
    const list = $("#fileTypesList");
    if (!list) return;
    if (list.children.length >= 24) { toast("最多支持 24 个自定义分类", "warning"); return; }
    fileTypesDirty = true;
    const row = createFileTypeRow();
    list.appendChild(row);
    row.querySelector(".ft-label")?.focus();
  });
  $("#btnSaveFileTypes")?.addEventListener("click", saveFileTypes);
  $("#btnResetFileTypes")?.addEventListener("click", resetFileTypes);
  $("#btnRefreshShares")?.addEventListener("click", loadShares);
  $("#btnGenNginx").addEventListener("click", generateNginx);
  $$("#proxyKindTabs button").forEach((btn) => {
    btn.addEventListener("click", () => selectProxyKind(btn.dataset.proxy));
  });
  $("#btnCopyNginx").addEventListener("click", async () => {
    if (!nginxText) return;
    if (await copyText(nginxText)) toast("配置已复制", "success");
    else toast("复制失败，请手动选择");
  });
  $$("#logKinds button").forEach((button) => {
    button.addEventListener("click", () => selectKind(button.dataset.kind));
  });
  const logQueryEl = $("#logQuery");
  if (logQueryEl) {
    logQueryEl.addEventListener("input", () => {
      logsState.query = logQueryEl.value.trim();
      logsState.page = 1;
      clearTimeout(logsState.searchTimer);
      logsState.searchTimer = setTimeout(() => loadLogs(), 220);
    });
    logQueryEl.addEventListener("keydown", (event) => {
      if (event.key === "Enter") {
        clearTimeout(logsState.searchTimer);
        logsState.query = logQueryEl.value.trim();
        logsState.page = 1;
        loadLogs();
      }
    });
  }
  $("#btnRefreshLogs").addEventListener("click", () => loadLogs());
  $("#btnClearLogs").addEventListener("click", async () => {
    const ok = await confirmDialog("清空访问、上传与下载日志（日志文件也会被清空）？", {
      title: "清空日志", okText: "清空",
    });
    if (!ok) return;
    try {
      await invoke("clear_logs");
      toast("日志已清空", "success");
      loadLogs();
    } catch (err) { toast(errText(err)); }
  });
  $("#autoLogs").addEventListener("change", () => {
    if (logsState.timer) { clearInterval(logsState.timer); logsState.timer = null; }
    startLogTimer();
  });
  $("#btnRefreshRecycle").addEventListener("click", loadRecycle);
  $("#btnRestoreRecycle").addEventListener("click", () => recycleAction("restore"));
  $("#btnPurgeRecycle").addEventListener("click", () => recycleAction("purge"));
  $("#btnClearRecycle").addEventListener("click", () => recycleAction("clear"));
  $("#confirmOk").addEventListener("click", () => finishConfirm(true));
  $("#confirmCancel").addEventListener("click", () => finishConfirm(false));
  $("#confirmModal").addEventListener("mousedown", (event) => {
    if (event.target === $("#confirmModal")) finishConfirm(false);
  });
  $("#qrClose").addEventListener("click", closeQrModal);
  $("#qrCopy").addEventListener("click", async () => {
    if (currentQrUrl && await copyText(currentQrUrl)) toast("地址已复制", "success");
    else toast("复制失败，请手动选择");
  });
  $("#qrModal").addEventListener("mousedown", (event) => {
    if (event.target === $("#qrModal")) closeQrModal();
  });
  $("#setAutoLaunch").addEventListener("change", async (event) => {
    event.stopPropagation();
    const enabled = event.target.checked;
    try {
      const actual = await invoke("set_auto_launch", { enabled });
      event.target.checked = !!actual;
      toast(actual ? "已开启开机自启" : "已关闭开机自启", "success");
    } catch (err) {
      event.target.checked = !enabled;
      toast(errText(err));
    }
  });
  document.addEventListener("keydown", (event) => {
    if (event.key === "Escape") {
      closeCustomSelect();
      closeUpdateModal();
      finishConfirm(false);
      closeQrModal();
    }
  });
}

function initTheme() {
  const saved = localStorage.getItem("nb_theme");
  const preferDark = window.matchMedia && window.matchMedia("(prefers-color-scheme: dark)").matches;
  const theme = saved === "light" || saved === "dark" ? saved : (preferDark ? "dark" : "light");
  const syncIcon = (t) => {
    const use = $("#themeIcon");
    if (use) use.setAttribute("href", t === "dark" ? "#i-sun" : "#i-moon");
  };
  document.documentElement.dataset.theme = theme;
  syncIcon(theme);
  $("#themeToggle").addEventListener("click", () => {
    const next = document.documentElement.dataset.theme === "dark" ? "light" : "dark";
    document.documentElement.dataset.theme = next;
    localStorage.setItem("nb_theme", next);
    syncIcon(next);
  });
}

/* ---------- 浏览器演示模式 ---------- */
const demo = {
  running: true,
  locked: false,
  password: true,
  guestPassword: false,
  guestSubpath: "",
  port: 8888,
  bindLan: true,
  rootDir: "D:\\共享文件",
  dataDir: "C:\\Users\\Public\\NetFile",
  uploadLimitMb: 0,
  conflictMode: "ask",
  zipCompress: "standard",
  zipIncludeFolder: true,
  recycleDays: 30,
  sessionHours: 8,
  maxLoginFailures: 5,
  loginBlockMinutes: 10,
  autoStart: true,
  readOnly: false,
  autoLaunch: false,
  version: "1.5.6",
  fileTypes: [
    { key: "image", label: "图片", exts: ["jpg", "jpeg", "png", "gif", "webp", "bmp", "svg"] },
    { key: "video", label: "视频", exts: ["mp4", "mkv", "avi", "mov", "webm"] },
    { key: "audio", label: "音频", exts: ["mp3", "wav", "flac", "aac", "ogg"] },
    { key: "doc", label: "文档", exts: ["pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "md"] },
    { key: "code", label: "代码与文本", exts: ["js", "ts", "rs", "py", "json", "yml", "yaml", "sh", "log"] },
    { key: "archive", label: "压缩包", exts: ["zip", "rar", "7z", "tar", "gz"] },
  ],
  shares: [
    { id: "a1b2c3d4e5f6", name: "产品手册.pdf", rel_path: "资料/产品手册.pdf", is_dir: false, created_time: "2026-12-24 10:00:00", expires_time: "2026-12-25 10:00:00", max_downloads: 5, downloads: 1, has_code: true, expired: false, exhausted: false, note: "客户预览" },
  ],
  recycle: [
    { name: "旧报告_20261120_101500", orig: "资料/旧报告.docx", deleted_ts: Date.now() / 1000 - 3600, size: 52840, is_dir: false, days_left: 29 },
    { name: "临时目录_20261119_182000", orig: "临时目录", deleted_ts: Date.now() / 1000 - 90000, size: 0, is_dir: true, days_left: 27 },
  ],
};

function demoSnapshot() {
  return {
    version: demo.version,
    running: demo.running,
    port: demo.port,
    bind_lan: demo.bindLan,
    root_dir: demo.rootDir,
    data_dir: demo.dataDir,
    has_password: demo.password,
    has_guest_password: demo.guestPassword,
    guest_subpath: demo.guestSubpath,
    active_shares: demo.shares.length,
    auto_start: demo.autoStart,
    read_only: demo.readOnly,
    file_types: demo.fileTypes,
    upload_limit_mb: demo.uploadLimitMb,
    conflict_mode: demo.conflictMode,
    zip_compress: demo.zipCompress,
    zip_include_folder: demo.zipIncludeFolder,
    recycle_days: demo.recycleDays,
    session_hours: demo.sessionHours,
    max_login_failures: demo.maxLoginFailures,
    login_block_minutes: demo.loginBlockMinutes,
    locked: demo.locked,
    urls: demo.running ? ["http://192.168.1.20:" + demo.port, "http://127.0.0.1:" + demo.port] : [],
    url_items: demo.running ? [
      { url: "http://192.168.1.20:" + demo.port, ip: "192.168.1.20", name: "WLAN", is_virtual: false, is_primary: true, is_loopback: false },
      { url: "http://127.0.0.1:" + demo.port, ip: "127.0.0.1", name: "本机回环", is_virtual: false, is_primary: false, is_loopback: true },
      { url: "http://172.18.0.1:" + demo.port, ip: "172.18.0.1", name: "vEthernet (WSL)", is_virtual: true, is_primary: false, is_loopback: false },
      { url: "http://192.168.137.1:" + demo.port, ip: "192.168.137.1", name: "本地连接* 10", is_virtual: true, is_primary: false, is_loopback: false },
    ] : [],
    stats: {
      uptime_secs: demo.running ? 3725 : 0,
      upload_bytes: 104857600,
      download_bytes: 314572800,
      online_clients: demo.running ? 2 : 0,
      clients: demo.running ? [
        { ip: "192.168.1.20", idle_secs: 2, requests: 18, last_path: "/api/list?path=资料" },
        { ip: "192.168.1.35", idle_secs: 14, requests: 6, last_path: "/api/download?path=照片.jpg" },
      ] : [],
      active_requests: 0,
    },
    disk_total: 512 * 1024 * 1024 * 1024,
    disk_free: 128 * 1024 * 1024 * 1024,
    log_path: "C:\\Users\\Public\\NetFile\\logs\\server.log",
    last_server_error: null,
  };
}

function demoLogs(kind, page, pageSize, query = "") {
  const now = new Date();
  const time = (offset) => new Date(now.getTime() - offset * 1000).toLocaleString("zh-CN", { hour12: false });
  let items;
  if (kind === "access") {
    items = Array.from({ length: 23 }, (_, i) => ({
      seq: i, time: time(i * 37), ip: "192.168.1.20", method: i % 5 === 0 ? "POST" : "GET",
      path: i % 5 === 0 ? "/api/upload/complete" : "/api/list?path=&page=1", status: i === 7 ? 404 : 200, ms: 1 + (i % 6),
    }));
  } else {
    items = Array.from({ length: 11 }, (_, i) => ({
      seq: i, time: time(i * 90), name: i % 3 === 0 ? "报告.pdf" : "照片.jpg",
      size: 1024 * 1024 * (i + 1) * 3, ip: "192.168.1.20",
      result: i === 4 ? "失败：超出大小限制" : "成功",
    }));
  }
  const needle = String(query || "").trim().toLowerCase();
  if (needle) {
    items = items.filter((item) => JSON.stringify(item).toLowerCase().includes(needle));
  }
  const totalPages = Math.max(1, Math.ceil(items.length / pageSize));
  const safePage = Math.min(page, totalPages);
  return {
    items: items.slice((safePage - 1) * pageSize, safePage * pageSize),
    total: items.length, total_pages: totalPages, page: safePage, page_size: pageSize,
  };
}

function demoNginx(backend, prefix, listen) {
  const backendSafe = backend.replace(/[^0-9A-Za-z.:\-_\[\]]/g, "") || "127.0.0.1";
  const prefixSafe = "/" + (prefix || "").split("/").filter((s) => s && s !== "." && s !== "..").join("/");
  const p = prefixSafe === "/" ? "" : prefixSafe;
  const port = /^\d+$/.test(listen) ? listen : "9000";
  return `server {\n    listen ${port};\n\n${p ? `    location = ${p} {\n        return 301 ${p}/;\n    }\n\n    location ${p}/ {\n` : "    location / {\n"}        proxy_pass http://${backendSafe}/;\n${p ? `        proxy_set_header X-Forwarded-Prefix ${p};\n` : ""}        proxy_set_header Host $host;\n        proxy_set_header X-Real-IP $remote_addr;\n        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;\n        proxy_http_version 1.1;\n        proxy_read_timeout 3600s;\n        proxy_send_timeout 3600s;\n        client_max_body_size 0;\n        proxy_request_buffering off;\n    }\n\n    gzip on;\n    gzip_types text/css application/javascript application/json image/svg+xml;\n    gzip_min_length 2048;\n}`;
}

function demoInvoke(cmd, args = {}) {
  if (cmd === "get_snapshot") return Promise.resolve(demoSnapshot());
  if (cmd === "start_server") { demo.running = true; return Promise.resolve(demoSnapshot()); }
  if (cmd === "stop_server") { demo.running = false; return Promise.resolve(demoSnapshot()); }
  if (cmd === "set_locked") { demo.locked = !!args.locked; return Promise.resolve(demoSnapshot()); }
  if (cmd === "save_settings") {
    const s = args.settings || {};
    demo.port = s.port; demo.bindLan = s.bindLan; demo.rootDir = s.rootDir;
    demo.uploadLimitMb = s.uploadLimitMb; demo.conflictMode = s.conflictMode;
    demo.zipCompress = s.zipCompress; demo.zipIncludeFolder = s.zipIncludeFolder;
    demo.recycleDays = s.recycleDays; demo.sessionHours = s.sessionHours;
    demo.maxLoginFailures = s.maxLoginFailures; demo.loginBlockMinutes = s.loginBlockMinutes;
    demo.autoStart = s.autoStart; demo.readOnly = !!s.readOnly;
    return Promise.resolve({ snapshot: demoSnapshot(), restarting: false, message: "设置已保存并生效" });
  }
  if (cmd === "get_auto_launch") return Promise.resolve(demo.autoLaunch);
  if (cmd === "set_auto_launch") { demo.autoLaunch = !!args.enabled; return Promise.resolve(demo.autoLaunch); }
  if (cmd === "reset_password") { demo.password = !!args.newPassword; return Promise.resolve(demoSnapshot()); }
  if (cmd === "reset_guest_password") { demo.guestPassword = !!args.newPassword; demo.guestSubpath = args.guestSubpath || ""; return Promise.resolve(demoSnapshot()); }
  if (cmd === "save_file_types") { demo.fileTypes = args.fileTypes || []; return Promise.resolve(demoSnapshot()); }
  if (cmd === "reset_file_types") { return Promise.resolve(demoSnapshot()); }
  if (cmd === "get_shares") return Promise.resolve({ items: demo.shares });
  if (cmd === "delete_share") { demo.shares = demo.shares.filter((s) => s.id !== args.id); return Promise.resolve(true); }
  if (cmd === "get_logs") return Promise.resolve(demoLogs(args.kind, args.page || 1, args.pageSize || 50, args.query || ""));
  if (cmd === "clear_logs") return Promise.resolve(null);
  if (cmd === "get_recycle") return Promise.resolve({ entries: demo.recycle, days: demo.recycleDays });
  if (cmd === "restore_recycle") { demo.recycle = demo.recycle.filter((e) => !args.names.includes(e.name)); return Promise.resolve({ ok: args.names.length, failures: [] }); }
  if (cmd === "purge_recycle") { demo.recycle = demo.recycle.filter((e) => !args.names.includes(e.name)); return Promise.resolve({ ok: args.names.length, failures: [] }); }
  if (cmd === "clear_recycle") { const n = demo.recycle.length; demo.recycle = []; return Promise.resolve({ ok: n, failures: [] }); }
  if (cmd === "generate_nginx") return Promise.resolve(demoNginx(args.backend || "", args.prefix || "", args.listen || "9000"));
  if (cmd === "pick_directory") return Promise.resolve("D:\\共享文件");
  if (cmd === "open_web") { demo.running = true; return Promise.resolve("http://127.0.0.1:" + demo.port + "/"); }
  if (cmd === "check_update") {
    return Promise.resolve({
      current_version: demo.version, latest_version: demo.version, tag: "v" + demo.version,
      has_update: false, notes: "演示模式：当前已是最新版本。", asset_name: "NetFile-Desktop-v" + demo.version + "-windows-x64.exe",
      download_url: "", release_url: "https://github.com/time2045/rust-netfile/releases", published_at: "",
    });
  }
  return Promise.resolve(null);
}

if (!hasTauri && !hasAdminHttp) $("#demoBanner").classList.remove("hidden");
if (hasAdminHttp) {
  const sub = $(".brand-text span");
  if (sub) sub.textContent = "本机管理台";
  const footHint = $(".side-foot .muted");
  if (footHint) footHint.textContent = "仅限本机 127.0.0.1 访问";
  ["#btnPickRoot", "#btnOpenDir", "#btnOpenData", "#btnOpenLogs", "#btnAboutData", "#btnAboutLogs"].forEach((sel) => {
    $(sel)?.classList.add("hidden");
  });
  const autoLaunchLabel = $("#setAutoLaunch")?.closest(".check-field");
  if (autoLaunchLabel) autoLaunchLabel.classList.add("hidden");
}

initTheme();
initChrome();
const initialPage = location.hash.replace(/^#/, "");
setPage(PAGE_TITLES[initialPage] ? initialPage : "overview");
refreshSnapshot().finally(() => {
  if (!hasTauri) return;
  requestAnimationFrame(() => {
    requestAnimationFrame(() => {
      invoke("show_window").catch(() => {});
    });
  });
});
setInterval(() => {
  if (currentPage === "overview" && document.visibilityState === "visible") {
    refreshSnapshot({ silent: true });
  }
}, 2000);
document.addEventListener("visibilitychange", () => {
  if (!document.hidden && currentPage === "overview") refreshSnapshot({ silent: true });
});
window.addEventListener("hashchange", () => {
  const page = location.hash.replace(/^#/, "");
  if (PAGE_TITLES[page]) setPage(page);
});
