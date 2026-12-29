import {
  NB, $, $$, api, closeModal, confirmDialog, copyText, debounce, el, enhanceSelects, extensionOf,
  fileIcon, icon, navigate, openModal, rootUrl, sleep, syncCustomSelects, toast,
} from "./core.js";
import {
  downloadUrl, initPreviewCleanup, inlineUrl, isThumbImage, openPreview, previewable,
} from "./preview.js";
import { initUpload, uploadFiles } from "./upload.js";
import { initSpeedTest } from "./speed.js";
import { initNotes } from "./notes.js";
import { createQrSvg } from "./qrcode.js";

const MAX_THUMB_BYTES = 15 * 1024 * 1024;
const KIND_LABELS = {
  dir: "文件夹",
  image: "图片",
  video: "视频",
  audio: "音频",
  doc: "文档",
  code: "代码与文本",
  archive: "压缩包",
};

function renderKindFilterOptions() {
  const sel = $("#kindFilter");
  if (!sel || !Array.isArray(NB.file_types)) return;
  const prev = sel.value;
  sel.innerHTML = "";
  const add = (value, label, title = "") => {
    const opt = document.createElement("option");
    opt.value = value;
    opt.textContent = label;
    if (title) opt.title = title;
    sel.appendChild(opt);
  };
  add("", "全部类型");
  add("dir", "文件夹");
  for (const key of Object.keys(KIND_LABELS)) {
    if (key !== "dir") delete KIND_LABELS[key];
  }
  for (const item of NB.file_types) {
    if (!item || !item.key || !item.label) continue;
    KIND_LABELS[item.key] = item.label;
    const extsText = Array.isArray(item.exts) && item.exts.length
      ? "后缀：" + item.exts.map((e) => "." + e).join(" ")
      : "";
    add(item.key, item.label, extsText);
  }
  sel.value = Array.from(sel.options).some((o) => o.value === prev) ? prev : "";
  syncCustomSelects();
}

const state = {
  path: "",
  q: "",
  kind: "",
  page: 1,
  pageSize: 20,
  sort: "name",
  order: "asc",
  mode: "list",
  items: [],
  total: 0,
  totalPages: 1,
  selection: new Set(),
  truncated: false,
  loadSeq: 0,
  renamePath: "",
  destSources: [],
  destAction: "move",
  destFolders: [],
  destSelected: null,
  destExpanded: new Set([""]),
  activeTaskId: null,
  taskHideTimer: null,
  zipSources: [],
  statPath: "",
  shareTarget: null,
};

const PREFS = {
  pageSize: "nb_page_size",
  sort: "nb_sort",
  order: "nb_order",
  mode: "nb_view",
  path: "nb_last_path",
  favs: "nb_favorites",
};

function pref(key, fallback) {
  const value = localStorage.getItem(key);
  return value === null ? fallback : value;
}

function clampPageSize(value) {
  const n = parseInt(value, 10);
  return [20, 50, 100, 500, 1000].includes(n) ? n : 20;
}

export function applyParams(params) {
  const hasPath = params.has("path");
  const wantsLast = params.get("view") === "files" && !hasPath;
  const path = hasPath ? params.get("path") : (wantsLast ? (sessionStorage.getItem(PREFS.path) || "") : "");
  state.path = (path || "").replace(/\\/g, "/").replace(/^\/+|\/+$/g, "");
  state.q = params.get("q") || "";
  const kind = params.get("kind") || "";
  state.kind = Object.prototype.hasOwnProperty.call(KIND_LABELS, kind) ? kind : "";
  const page = parseInt(params.get("page") || "1", 10);
  state.page = Number.isFinite(page) && page > 0 ? page : 1;
  state.pageSize = clampPageSize(params.get("page_size") || pref(PREFS.pageSize, "20"));
  const sort = params.get("sort") || pref(PREFS.sort, "name");
  state.sort = ["name", "size", "mtime"].includes(sort) ? sort : "name";
  const order = params.get("order") || pref(PREFS.order, "asc");
  state.order = order === "desc" ? "desc" : "asc";
  state.mode = pref(PREFS.mode, "list") === "grid" ? "grid" : "list";
  state.selection.clear();
  state.destSelected = null;
  localStorage.setItem(PREFS.pageSize, String(state.pageSize));
  localStorage.setItem(PREFS.sort, state.sort);
  localStorage.setItem(PREFS.order, state.order);
  sessionStorage.setItem(PREFS.path, state.path);
  $("#searchInput").value = state.q;
  const kindSel = $("#kindFilter");
  if (kindSel) kindSel.value = state.kind;
  syncCustomSelects();
  renderBreadcrumbs();
  renderFavorites();
  renderSearchNotice();
  renderModeButtons();
  sortMark();
  renderSelection();
  loadFiles();
}

function urlForListing(overrides = {}) {
  const next = {
    view: "files",
    path: state.path || "/",
    q: state.q,
    kind: state.kind,
    page: state.page,
    page_size: state.pageSize,
    sort: state.sort,
    order: state.order,
    ...overrides,
  };
  if (!next.path) next.path = "/";
  return next;
}

async function loadFiles({ silent = false } = {}) {
  const seq = ++state.loadSeq;
  if (!silent) $("#tableWrap").classList.add("is-loading");
  try {
    const query = new URLSearchParams({
      path: state.path,
      page: String(state.page),
      page_size: String(state.pageSize),
      sort: state.sort,
      order: state.order,
      q: state.q,
      kind: state.kind,
    });
    const data = await api("/api/list?" + query.toString());
    if (seq !== state.loadSeq) return;
    state.items = data.items || [];
    state.total = data.total || 0;
    state.totalPages = data.total_pages || 1;
    state.page = data.page || 1;
    state.truncated = !!data.truncated;
    const validSet = new Set(state.items.map((x) => x.rel_path));
    for (const sel of Array.from(state.selection)) {
      if (!validSet.has(sel)) state.selection.delete(sel);
    }
    renderList();
    renderPager();
    renderSearchNotice();
    renderBreadcrumbs();
    renderFavorites();
    sessionStorage.setItem(PREFS.path, state.path);
  } catch (err) {
    if (seq !== state.loadSeq) return;
    if (err.status === 404) {
      toast("目录不存在，已返回根目录", "warning");
      navigate({ view: "files", path: "/" });
      return;
    }
    if (err.status !== 401 && err.status !== 423) toast(err.message || "读取目录失败");
  } finally {
    if (!silent) $("#tableWrap").classList.remove("is-loading");
  }
}

function renderBreadcrumbs() {
  const box = $("#breadcrumbs");
  box.innerHTML = "";
  box.classList.remove("expanded");
  const root = el("a", "", "");
  root.href = "#";
  root.dataset.path = "";
  root.appendChild(icon("i-home"));
  root.appendChild(el("span", "", "根目录"));
  root.addEventListener("click", (event) => {
    event.preventDefault();
    navigate(urlForListing({ path: "", q: "", page: 1 }));
  });
  box.appendChild(root);
  const parts = state.path ? state.path.split("/").filter(Boolean) : [];
  const hiddenFrom = parts.length > 4 ? 1 : -1;
  const hiddenTo = parts.length - 3;
  let current = "";
  let toggleAdded = false;
  parts.forEach((part, index) => {
    current = current ? current + "/" + part : part;
    const hidden = parts.length > 4 && index >= hiddenFrom && index <= hiddenTo;
    if (hidden && !toggleAdded) {
      const toggle = el("button", "crumb-toggle", "…");
      toggle.type = "button";
      toggle.title = "展开完整路径";
      toggle.addEventListener("click", () => {
        box.classList.add("expanded");
        toggle.remove();
      });
      box.append(el("span", "crumb-sep", "›"), toggle);
      toggleAdded = true;
    }
    const sep = el("span", "crumb-sep " + (hidden ? "crumb-hide" : ""), "›");
    const link = el("a", hidden ? "crumb-hide" : "", part);
    link.href = "#";
    link.dataset.path = current;
    link.addEventListener("click", (event) => {
      event.preventDefault();
      navigate(urlForListing({ path: current, q: "", kind: "", page: 1 }));
    });
    box.append(sep, link);
  });
}

function loadFavorites() {
  try {
    const raw = JSON.parse(localStorage.getItem(PREFS.favs) || "[]");
    if (!Array.isArray(raw)) return [];
    return raw.filter((x) => x && typeof x.path === "string" && x.path.length > 0);
  } catch (e) {
    return [];
  }
}

function saveFavorites(list) {
  try { localStorage.setItem(PREFS.favs, JSON.stringify(list.slice(0, 20))); } catch (e) {}
}

function renderFavorites() {
  const toggle = $("#btnFavToggle");
  const bar = $("#favBar");
  const favs = loadFavorites();
  const isCurrentFav = !!state.path && favs.some((f) => f.path === state.path);
  if (toggle) {
    toggle.classList.toggle("hidden", !state.path);
    toggle.classList.toggle("is-fav", isCurrentFav);
    toggle.title = isCurrentFav ? "取消收藏当前目录" : "收藏当前目录";
  }
  if (!bar) return;
  bar.innerHTML = "";
  if (!favs.length) {
    bar.classList.add("hidden");
    return;
  }
  bar.classList.remove("hidden");
  const label = el("span", "fav-bar-label");
  label.append(icon("i-star"), el("span", "", "收藏："));
  bar.appendChild(label);
  for (const fav of favs) {
    const chip = el("button", "fav-chip" + (fav.path === state.path ? " active" : ""), fav.name || fav.path);
    chip.type = "button";
    chip.title = "/" + fav.path;
    chip.addEventListener("click", () => {
      navigate(urlForListing({ path: fav.path, q: "", kind: "", page: 1 }));
    });
    bar.appendChild(chip);
  }
}

function toggleFavoriteCurrent() {
  if (!state.path) return;
  const favs = loadFavorites();
  const idx = favs.findIndex((f) => f.path === state.path);
  if (idx >= 0) {
    favs.splice(idx, 1);
    saveFavorites(favs);
    renderFavorites();
    toast("已取消目录收藏", "info");
  } else {
    const name = state.path.split("/").filter(Boolean).pop() || state.path;
    favs.unshift({ path: state.path, name });
    saveFavorites(favs);
    renderFavorites();
    toast("已收藏目录：" + name, "success");
  }
}

function renderSearchNotice() {
  const notice = $("#searchNotice");
  if (!state.q && !state.kind) {
    notice.classList.add("hidden");
    return;
  }
  notice.classList.remove("hidden");
  const parts = [];
  if (state.q) parts.push(`关键词「${state.q}」`);
  if (state.kind && KIND_LABELS[state.kind]) parts.push(`类型「${KIND_LABELS[state.kind]}」`);
  parts.push(`共 ${state.total} 项`);
  $("#filterSummary").textContent = "筛选：" + parts.join(" · ");
  $("#searchTruncated").classList.toggle("hidden", !state.truncated);
}

function renderModeButtons() {
  $$("#viewModeSwitch button").forEach((button) => {
    button.classList.toggle("active", button.dataset.mode === state.mode);
  });
  $("#fileTable").classList.toggle("hidden", state.mode === "grid");
  $("#gridView").classList.toggle("hidden", state.mode !== "grid");
  $("#listControls")?.classList.toggle("is-grid", state.mode === "grid");
}

function renderList() {
  const body = $("#fileBody");
  const grid = $("#gridView");
  body.innerHTML = "";
  grid.innerHTML = "";
  const empty = $("#emptyState");
  const isEmpty = state.items.length === 0;
  const table = $("#fileTable");
  table.classList.toggle("hidden", isEmpty || state.mode === "grid");
  grid.classList.toggle("hidden", isEmpty || state.mode !== "grid");
  empty.classList.toggle("hidden", !isEmpty);
  $("#listControls")?.classList.toggle("hidden", isEmpty);
  $("#listControls")?.classList.toggle("is-grid", !isEmpty && state.mode === "grid");
  const filtered = !!(state.q || state.kind);
  $("#emptyTitle").textContent = filtered ? "未找到匹配结果" : "当前目录为空";
  const emptyHint = $("#emptyHint");
  if (emptyHint) {
    if (filtered) emptyHint.textContent = "尝试更换关键词或清除筛选条件";
    else if (NB.read_only) emptyHint.textContent = "当前为只读浏览模式";
    else emptyHint.textContent = "把文件拖拽到页面，或按 Ctrl+V 粘贴即可上传";
  }
  if (isEmpty) {
    renderSelection();
    return;
  }
  // 仅渲染当前激活视图模式的 DOM，避免列表模式下创建隐藏缩略图
  if (state.mode === "grid") {
    const frag = document.createDocumentFragment();
    for (const item of state.items) frag.appendChild(buildCard(item));
    grid.appendChild(frag);
  } else {
    const frag = document.createDocumentFragment();
    for (const item of state.items) frag.appendChild(buildRow(item));
    body.appendChild(frag);
  }
  sortMark();
  renderSelection();
}

function parentPathOf(item) {
  const parts = item.rel_path.split("/");
  parts.pop();
  return parts.join("/") || "根目录";
}

function openItemPreview(item) {
  const gallery = state.items.filter((x) => !x.is_dir && isThumbImage(x.name));
  openPreview(item, {
    gallery,
    onExtract: extractZip,
    onSaved: () => loadFiles({ silent: true }),
  });
}

async function extractZip(item) {
  const choice = await confirmDialog({
    title: "解压压缩包",
    message: `确定将 [${item.name}] 解压到当前目录的同名文件夹中？`,
    okText: "开始解压",
    danger: false,
  });
  if (choice !== "ok") return;
  showTask("正在解压…", { cancellable: true });
  try {
    const result = await api("/api/zip/extract", { method: "POST", body: { path: item.rel_path } });
    state.activeTaskId = result.task_id;
    const done = await waitTask(result.task_id, (data) => setTaskProgress(data.done, data.total, data.message));
    hideTask();
    if (!done) return;
    toast(done.message || "解压完成", "success");
    loadFiles({ silent: true });
  } catch (err) {
    hideTask();
    toast(err.message);
  }
}

function closeMenus() {
  $("#uploadMenu")?.classList.add("hidden");
  $("#rowMenu")?.classList.add("hidden");
}

function positionMenu(menu, x, y) {
  menu.classList.remove("hidden");
  const rect = menu.getBoundingClientRect();
  const left = Math.max(8, Math.min(x, window.innerWidth - rect.width - 8));
  const top = Math.max(8, Math.min(y, window.innerHeight - rect.height - 8));
  menu.style.left = left + "px";
  menu.style.top = top + "px";
}

function openRowMenu(item, x, y) {
  closeMenus();
  const menu = $("#rowMenu");
  if (!menu) return;
  menu.innerHTML = "";
  const addItem = (label, iconName, onClick, danger = false) => {
    const btn = el("button", "pop-item" + (danger ? " danger" : ""));
    btn.type = "button";
    btn.appendChild(icon(iconName));
    btn.appendChild(el("span", "", label));
    btn.addEventListener("click", () => {
      closeMenus();
      onClick();
    });
    menu.appendChild(btn);
  };
  if (!item.is_dir && previewable(item.name)) {
    addItem("预览", "i-eye", () => openItemPreview(item));
  }
  if (item.is_dir) {
    addItem("打包下载", "i-download", () => downloadFolder(item.rel_path));
  } else {
    const a = el("a", "pop-item");
    a.href = downloadUrl(item.rel_path);
    a.appendChild(icon("i-download"));
    a.appendChild(el("span", "", "下载"));
    a.addEventListener("click", closeMenus);
    menu.appendChild(a);
    addItem("复制下载链接", "i-copy", async () => {
      const fullUrl = location.origin + downloadUrl(item.rel_path);
      if (await copyText(fullUrl)) toast("下载链接已复制", "success");
      else toast("复制失败，请手动复制");
    });
  }
  if (!NB.read_only && NB.role !== "guest") {
    addItem("创建临时分享", "i-share", () => openShareCreateModal(item));
  }
  addItem("属性与校验", "i-info", () => openStatModal(item));
  if (!NB.read_only) {
    menu.appendChild(el("div", "pop-sep"));
    if (!item.is_dir && extensionOf(item.name) === "zip") {
      addItem("解压到此处", "i-archive", () => extractZip(item));
    }
    addItem("压缩为 ZIP", "i-archive", () => openZipCreateModal([item.rel_path]));
    addItem("重命名", "i-edit", () => setRename(item.rel_path, item.name));
    addItem("移动", "i-move", () => openMoveModal([item.rel_path], "move"));
    addItem("复制", "i-copy", () => openMoveModal([item.rel_path], "copy"));
    menu.appendChild(el("div", "pop-sep"));
    addItem("删除", "i-trash", () => deletePaths([item.rel_path]), true);
  }
  positionMenu(menu, x, y);
}

function buildRow(item) {
  const tr = el("tr");
  tr.dataset.path = item.rel_path;
  const tdCheck = el("td", "col-check");
  const check = el("input");
  check.type = "checkbox";
  check.className = "item-check";
  check.dataset.path = item.rel_path;
  check.checked = state.selection.has(item.rel_path);
  check.addEventListener("change", () => {
    toggleSelection(item.rel_path, check.checked);
    tr.classList.toggle("selected", check.checked);
  });
  tdCheck.appendChild(check);
  tr.appendChild(tdCheck);

  const tdName = el("td", "col-name");
  const nameBox = el("div", "file-name");
  nameBox.appendChild(fileIcon(item.name, item.is_dir));
  const fn = el("div", "fn-text");
  const link = el("a", "", item.name);
  if (item.is_dir) {
    link.href = "#";
    link.addEventListener("click", (event) => {
      event.preventDefault();
      navigate(urlForListing({ path: item.rel_path, q: "", page: 1 }));
    });
  } else {
    link.href = downloadUrl(item.rel_path);
    link.addEventListener("click", (event) => {
      if (previewable(item.name)) {
        event.preventDefault();
        openItemPreview(item);
      }
    });
  }
  fn.appendChild(link);
  if (state.q) fn.appendChild(el("span", "file-sub", parentPathOf(item)));
  nameBox.appendChild(fn);
  tdName.appendChild(nameBox);
  tr.appendChild(tdName);

  tr.appendChild(el("td", "col-size", item.size || "—"));
  tr.appendChild(el("td", "col-time", item.mtime || "—"));

  const tdActions = el("td", "col-actions");
  const actions = el("div", "row-actions");
  if (item.is_dir) {
    const dl = el("button", "row-icon-btn");
    dl.type = "button";
    dl.title = "打包下载";
    dl.setAttribute("aria-label", "打包下载");
    dl.appendChild(icon("i-download"));
    dl.addEventListener("click", () => downloadFolder(item.rel_path));
    actions.appendChild(dl);
  } else {
    const dl = el("a", "row-icon-btn");
    dl.href = downloadUrl(item.rel_path);
    dl.title = "下载";
    dl.setAttribute("aria-label", "下载");
    dl.appendChild(icon("i-download"));
    actions.appendChild(dl);
  }
  const hasMore = true;
  if (hasMore) {
    const more = el("button", "row-icon-btn");
    more.type = "button";
    more.title = "更多操作";
    more.setAttribute("aria-label", "更多操作");
    more.appendChild(icon("i-more"));
    more.addEventListener("click", (event) => {
      event.stopPropagation();
      const rect = more.getBoundingClientRect();
      openRowMenu(item, rect.right - 152, rect.bottom + 4);
    });
    actions.appendChild(more);
  }
  tdActions.appendChild(actions);
  tr.appendChild(tdActions);

  tr.addEventListener("contextmenu", (event) => {
    event.preventDefault();
    openRowMenu(item, event.clientX, event.clientY);
  });

  if (check.checked) tr.classList.add("selected");
  return tr;
}

function buildCard(item) {
  const card = el("div", "grid-card" + (state.selection.has(item.rel_path) ? " selected" : ""));
  const check = el("input", "grid-check");
  check.type = "checkbox";
  check.className = "item-check grid-check";
  check.dataset.path = item.rel_path;
  check.checked = state.selection.has(item.rel_path);
  check.addEventListener("click", (event) => event.stopPropagation());
  check.addEventListener("change", () => {
    toggleSelection(item.rel_path, check.checked);
    card.classList.toggle("selected", check.checked);
  });
  card.appendChild(check);
  const more = el("button", "grid-more");
  more.type = "button";
  more.title = "更多操作";
  more.setAttribute("aria-label", "更多操作");
  more.appendChild(icon("i-more"));
  more.addEventListener("click", (event) => {
    event.stopPropagation();
    const rect = more.getBoundingClientRect();
    openRowMenu(item, rect.right - 152, rect.bottom + 4);
  });
  card.appendChild(more);
  const thumb = el("div", "grid-thumb");
  const sizeOk = typeof item.size_bytes === "number" && item.size_bytes <= MAX_THUMB_BYTES;
  if (!item.is_dir && isThumbImage(item.name) && sizeOk) {
    const img = el("img");
    img.loading = "lazy";
    img.decoding = "async";
    img.src = inlineUrl(item.rel_path);
    img.alt = item.name;
    img.addEventListener("error", () => {
      thumb.innerHTML = "";
      thumb.appendChild(fileIcon(item.name, false));
    });
    thumb.appendChild(img);
  } else {
    thumb.appendChild(fileIcon(item.name, item.is_dir));
  }
  card.appendChild(thumb);
  const meta = el("div", "grid-meta");
  meta.appendChild(el("div", "grid-name", item.name));
  const sub = el("div", "grid-sub");
  sub.appendChild(el("span", "", item.is_dir ? "文件夹" : (item.size || "")));
  sub.appendChild(el("span", "", item.mtime ? item.mtime.slice(5) : ""));
  meta.appendChild(sub);
  card.appendChild(meta);
  card.addEventListener("click", () => {
    if (item.is_dir) navigate(urlForListing({ path: item.rel_path, q: "", kind: "", page: 1 }));
    else if (previewable(item.name)) openItemPreview(item);
    else window.location.href = downloadUrl(item.rel_path);
  });
  card.addEventListener("contextmenu", (event) => {
    event.preventDefault();
    openRowMenu(item, event.clientX, event.clientY);
  });
  return card;
}

function toggleSelection(path, selected) {
  if (selected) state.selection.add(path);
  else state.selection.delete(path);
  renderSelection();
}

function renderSelection() {
  const count = state.selection.size;
  $("#selectionInfo").textContent = count ? "已选 " + count + " 项" : "";
  $("#batchBar")?.classList.toggle("hidden", count === 0);
  $("#normalActions")?.classList.toggle("hidden", count > 0 || !!NB.read_only);
  ["btnBatchZip", "btnBatchCopy", "btnBatchMove", "btnBatchDelete"].forEach((id) => {
    $("#" + id)?.classList.toggle("hidden", !!NB.read_only);
  });
  const scope = state.mode === "grid" ? "#gridView" : "#fileBody";
  const visible = $$(scope + " .item-check[data-path]");
  visible.forEach((node) => {
    const on = state.selection.has(node.dataset.path);
    node.checked = on;
    const host = node.closest("tr, .grid-card");
    if (host) host.classList.toggle("selected", on);
  });
  const checked = visible.filter((node) => node.checked);
  const isAll = visible.length > 0 && checked.length === visible.length;
  const isSome = checked.length > 0 && checked.length < visible.length;
  for (const id of ["#checkAll", "#checkAllMobile"]) {
    const box = $(id);
    if (!box) continue;
    box.checked = isAll;
    box.indeterminate = isSome;
  }
}

function sortMark() {
  $$(".sort-btn").forEach((button) => {
    const mark = button.querySelector(".sort-mark");
    if (button.dataset.sort === state.sort) {
      mark.textContent = state.order === "asc" ? "↑" : "↓";
    } else {
      mark.textContent = "";
    }
  });
  const sel = $("#mobileSortSelect");
  if (sel) sel.value = state.sort;
  syncCustomSelects();
  const orderBtn = $("#mobileSortOrder");
  if (orderBtn) orderBtn.textContent = state.order === "asc" ? "↑ 升序" : "↓ 降序";
}

function renderPager() {
  const pager = $("#pager");
  pager.innerHTML = "";
  if (state.total === 0) return;
  const start = (state.page - 1) * state.pageSize + 1;
  const end = Math.min(state.page * state.pageSize, state.total);
  const info = el("div", "pager-info");
  info.append(`共 ${state.total} 项 · 第 ${start}-${end} 项 · 第 ${state.page} / ${state.totalPages} 页`);
  const buttons = el("div", "pager-btns");
  const sizeSelect = el("select", "page-select");
  [20, 50, 100, 500, 1000].forEach((n) => {
    const option = el("option", "", n + " 条/页");
    option.value = String(n);
    option.selected = n === state.pageSize;
    sizeSelect.appendChild(option);
  });
  sizeSelect.addEventListener("change", () => {
    navigate(urlForListing({ page: 1, page_size: sizeSelect.value }));
  });
  buttons.appendChild(sizeSelect);
  const addPage = (label, page, disabled, current) => {
    const button = el("button", "page-btn" + (disabled ? " disabled" : "") + (current ? " current" : ""), label);
    button.type = "button";
    if (!disabled && !current) {
      button.addEventListener("click", () => navigate(urlForListing({ page })));
    }
    buttons.appendChild(button);
  };
  addPage("«", 1, state.page <= 1, false);
  addPage("‹", state.page - 1, state.page <= 1, false);
  const pages = new Set([1, state.totalPages]);
  for (let p = state.page - 2; p <= state.page + 2; p++) {
    if (p >= 1 && p <= state.totalPages) pages.add(p);
  }
  const sortedPages = Array.from(pages).sort((a, b) => a - b);
  let prev = 0;
  for (const p of sortedPages) {
    if (prev && p - prev > 1) {
      buttons.appendChild(el("span", "muted", "…"));
    }
    addPage(String(p), p, false, p === state.page);
    prev = p;
  }
  addPage("›", state.page + 1, state.page >= state.totalPages, false);
  addPage("»", state.totalPages, state.page >= state.totalPages, false);
  pager.append(info, buttons);
  enhanceSelects(pager);
}

function clearSearch() {
  navigate(urlForListing({ q: "", kind: "", page: 1 }));
}

function setRename(path, name) {
  state.renamePath = path;
  $("#renameInput").value = name;
  openModal("renameModal");
  setTimeout(() => $("#renameInput").select(), 50);
}

async function doRename() {
  const name = $("#renameInput").value.trim();
  if (!name) { toast("请输入新名称", "warning"); return; }
  try {
    await api("/api/rename", { method: "POST", body: { path: state.renamePath, new_name: name } });
    state.selection.delete(state.renamePath);
    closeModal("renameModal");
    toast("重命名成功", "success");
    loadFiles();
  } catch (err) {
    toast(err.message);
  }
}

async function doMkfile() {
  const name = $("#newFileName").value.trim();
  if (!name) { toast("请输入文件名", "warning"); return; }
  const content = $("#newFileContent").value || "";
  const btn = $("#btnCreateFile");
  btn.disabled = true;
  try {
    await api("/api/mkfile", {
      method: "POST",
      body: { current_path: state.path, name, content },
    });
    closeModal("mkfileModal");
    $("#newFileName").value = "";
    $("#newFileContent").value = "";
    toast("文件已创建", "success");
    loadFiles();
  } catch (err) {
    toast(err.message);
  } finally {
    btn.disabled = false;
  }
}

function openZipCreateModal(paths) {
  if (!paths || !paths.length) return;
  state.zipSources = paths.slice();
  const baseName = paths.length === 1
    ? (paths[0].split("/").filter(Boolean).pop() || "归档") + ".zip"
    : "批量压缩.zip";
  $("#zipCreateName").value = baseName;
  $("#zipCreateHint").textContent = `将选中的 ${paths.length} 个项目打包到当前目录。`;
  openModal("zipCreateModal");
  setTimeout(() => $("#zipCreateName").select(), 50);
}

async function doZipCreate() {
  const name = $("#zipCreateName").value.trim();
  if (!name) { toast("请输入压缩包文件名", "warning"); return; }
  const paths = state.zipSources.slice();
  closeModal("zipCreateModal");
  showTask("正在压缩为 ZIP…", { cancellable: true });
  try {
    const result = await api("/api/zip/create", {
      method: "POST",
      body: { current_path: state.path, paths, name },
    });
    state.activeTaskId = result.task_id;
    const done = await waitTask(result.task_id, (data) => setTaskProgress(data.done, data.total, data.message));
    hideTask();
    if (!done) return;
    toast(done.message || "压缩完成", "success");
    state.selection.clear();
    loadFiles({ silent: true });
  } catch (err) {
    hideTask();
    toast(err.message);
  }
}

async function openStatModal(item) {
  state.statPath = item.rel_path;
  const list = $("#statList");
  list.innerHTML = "<dt>名称</dt><dd>" + item.name + "</dd><dt>状态</dt><dd>正在读取详情…</dd>";
  $("#statHashBox").classList.add("hidden");
  $("#statHashValue").textContent = "—";
  $("#btnCalcHash").classList.add("hidden");
  $("#btnCopyHash").classList.add("hidden");
  openModal("statModal");
  try {
    const data = await api("/api/stat?path=" + encodeURIComponent(item.rel_path));
    if (state.statPath !== item.rel_path) return;
    list.innerHTML = "";
    const rows = [
      ["名称", data.name],
      ["路径", "/" + (data.rel_path || "")],
      ["类型", data.is_dir ? "文件夹" : (data.mime || "文件")],
      ["大小", data.is_dir ? `${data.size}（共 ${data.dir_files || 0} 个文件）` : `${data.size}（${data.size_bytes} 字节）`],
      ["修改时间", data.mtime || "—"],
    ];
    for (const [k, v] of rows) {
      list.append(el("dt", "", k), el("dd", "", String(v)));
    }
    if (!data.is_dir) {
      $("#btnCalcHash").classList.remove("hidden");
      $("#btnCalcHash").disabled = false;
      $("#btnCalcHash").textContent = "计算 SHA-256";
    }
  } catch (err) {
    list.innerHTML = "";
    list.append(el("dt", "", "错误"), el("dd", "", err.message || "读取失败"));
  }
}

async function calcStatHash() {
  if (!state.statPath) return;
  const btn = $("#btnCalcHash");
  btn.disabled = true;
  btn.textContent = "计算中…";
  try {
    const data = await api("/api/stat?hash=1&path=" + encodeURIComponent(state.statPath));
    $("#statHashBox").classList.remove("hidden");
    $("#statHashValue").textContent = data.sha256 || "—";
    btn.classList.add("hidden");
    $("#btnCopyHash").classList.remove("hidden");
  } catch (err) {
    toast(err.message);
    btn.disabled = false;
    btn.textContent = "计算 SHA-256";
  }
}

function openShareCreateModal(item) {
  state.shareTarget = item;
  $("#shareTargetLabel").textContent = (item.is_dir ? "文件夹：" : "文件：") + "/" + item.rel_path;
  $("#shareExpire").value = "24";
  $("#shareMaxDl").value = "0";
  $("#shareCode").value = "";
  $("#shareNoteInput").value = "";
  $("#shareCreateForm").classList.remove("hidden");
  $("#shareCreatedBox").classList.add("hidden");
  $("#btnCopyShareUrl").classList.add("hidden");
  $("#btnSubmitShare").classList.remove("hidden");
  $("#btnSubmitShare").disabled = false;
  openModal("shareCreateModal");
}

async function submitShareCreate() {
  if (!state.shareTarget) return;
  const btn = $("#btnSubmitShare");
  btn.disabled = true;
  btn.textContent = "生成中…";
  try {
    const data = await api("/api/shares", {
      method: "POST",
      body: {
        path: state.shareTarget.rel_path,
        expire_hours: Number($("#shareExpire").value || 0),
        max_downloads: Number($("#shareMaxDl").value || 0),
        code: $("#shareCode").value.trim(),
        note: $("#shareNoteInput").value.trim(),
      },
    });
    const fullUrl = location.origin + data.url_path;
    $("#shareResultUrl").value = fullUrl;
    const qrBox = $("#shareQrBox");
    if (qrBox) {
      qrBox.innerHTML = "";
      try {
        qrBox.appendChild(createQrSvg(fullUrl, 156));
        qrBox.parentElement?.classList.remove("hidden");
      } catch (e) {
        qrBox.parentElement?.classList.add("hidden");
      }
    }
    $("#shareCreateForm").classList.add("hidden");
    $("#shareCreatedBox").classList.remove("hidden");
    btn.classList.add("hidden");
    $("#btnCopyShareUrl").classList.remove("hidden");
    if (await copyText(fullUrl)) toast("分享链接已生成并复制到剪贴板", "success");
    else toast("分享链接已生成", "success");
  } catch (err) {
    toast(err.message);
    btn.disabled = false;
  } finally {
    btn.textContent = "生成链接";
  }
}

async function loadShares({ silent = false } = {}) {
  const list = $("#sharesList");
  if (!list) return;
  if (!silent && !list.children.length) {
    list.innerHTML = '<div class="tree-empty">加载中…</div>';
  }
  try {
    const data = await api("/api/shares");
    renderShares(data.items || []);
  } catch (err) {
    if (!silent) {
      list.innerHTML = "";
      list.appendChild(el("div", "tree-empty", err.message || "读取失败"));
    }
  }
}

function renderShares(items) {
  const list = $("#sharesList");
  list.innerHTML = "";
  if (!items.length) {
    list.appendChild(el("div", "tree-empty", "暂无临时分享链接，可在文件操作菜单中创建"));
    return;
  }
  for (const item of items) {
    const card = el("div", "note-card");
    const head = el("div", "note-foot");
    const title = el("strong", "", item.name + (item.is_dir ? "（文件夹）" : ""));
    const statusText = item.expired ? "已过期" : item.exhausted ? "次数已满" : "有效中";
    const badge = el("span", "share-badge " + (item.expired || item.exhausted ? "bad" : "ok"), statusText);
    head.append(title, badge);

    const meta = [];
    meta.push("路径：/" + item.rel_path);
    meta.push(item.expires_time ? "到期：" + item.expires_time : "长期有效");
    meta.push(item.max_downloads ? `下载：${item.downloads}/${item.max_downloads} 次` : `下载：${item.downloads} 次`);
    if (item.has_code) meta.push("已设提取码");
    if (item.note) meta.push("备注：" + item.note);
    const info = el("div", "muted", meta.join(" · "));
    info.style.fontSize = "12px";

    const foot = el("div", "note-foot");
    const shareUrl = location.origin + rootUrl("/s/" + item.id);
    foot.appendChild(el("span", "muted", "创建于 " + item.created_time));
    const actions = el("div", "note-actions");
    const copyBtn = el("button", "btn btn-secondary btn-sm", "复制链接");
    copyBtn.type = "button";
    copyBtn.addEventListener("click", async () => {
      if (await copyText(shareUrl)) toast("分享链接已复制", "success");
      else toast("复制失败");
    });
    const delBtn = el("button", "btn btn-ghost-danger btn-sm", "撤销");
    delBtn.type = "button";
    delBtn.addEventListener("click", async () => {
      try {
        await api("/api/shares/delete", { method: "POST", body: { id: item.id } });
        toast("已撤销分享", "info");
        loadShares({ silent: true });
      } catch (err) {
        toast(err.message);
      }
    });
    actions.append(copyBtn, delBtn);
    foot.appendChild(actions);
    card.append(head, info, foot);
    list.appendChild(card);
  }
}

async function doMkdir() {
  const name = $("#newFolderName").value.trim();
  if (!name) { toast("请输入文件夹名称", "warning"); return; }
  try {
    await api("/api/mkdir", { method: "POST", body: { current_path: state.path, name } });
    closeModal("mkdirModal");
    $("#newFolderName").value = "";
    toast("文件夹已创建", "success");
    loadFiles();
  } catch (err) {
    toast(err.message);
  }
}

function selectedPaths() {
  return Array.from(state.selection);
}

async function deletePaths(paths) {
  if (!paths.length) return;
  const choice = await confirmDialog({
    title: "删除确认",
    message: `确定删除选中的 ${paths.length} 项？\n删除后将移入回收站，可在控制台还原。`,
    okText: "删除",
  });
  if (choice !== "ok") return;
  showTask("正在删除…", { cancellable: false });
  try {
    const body = paths.length === 1 ? { path: paths[0] } : { paths };
    const endpoint = paths.length === 1 ? "/api/delete" : "/api/delete_many";
    const result = await api(endpoint, { method: "POST", body });
    const done = await waitTask(result.task_id, (data) => setTaskProgress(data.done, data.total, data.message));
    hideTask();
    if (!done) return;
    toast(done.message || "删除完成", "success");
    state.selection.clear();
    loadFiles();
  } catch (err) {
    hideTask();
    toast(err.message);
  }
}

async function downloadFolder(path) {
  showTask("正在打包文件夹…", { cancellable: true });
  try {
    const result = await api("/api/download_folder", { method: "POST", body: { path } });
    state.activeTaskId = result.task_id;
    const done = await waitTask(result.task_id, (data) => setTaskProgress(data.done, data.total, data.message));
    if (!done) { hideTask(); return; }
    setTaskProgress(1, 1, "打包完成，开始下载…");
    window.location.href = rootUrl("/api/download_file?task_id=" + encodeURIComponent(result.task_id));
    state.taskHideTimer = setTimeout(hideTask, 2500);
  } catch (err) {
    hideTask();
    toast(err.message);
  }
}

async function downloadMany(paths) {
  if (!paths.length) return;
  if (paths.length === 1) {
    const single = state.items.find((x) => x.rel_path === paths[0]);
    if (single && !single.is_dir) {
      window.location.href = downloadUrl(single.rel_path);
      return;
    }
    if (single && single.is_dir) {
      downloadFolder(single.rel_path);
      return;
    }
  }
  const choice = await confirmDialog({
    title: "打包下载",
    message: `确定打包下载选中的 ${paths.length} 个项目？`,
    okText: "开始打包",
    danger: false,
  });
  if (choice !== "ok") return;
  showTask("正在打包…", { cancellable: true });
  try {
    const result = await api("/api/download_many", { method: "POST", body: { paths } });
    state.activeTaskId = result.task_id;
    const done = await waitTask(result.task_id, (data) => setTaskProgress(data.done, data.total, data.message));
    if (!done) { hideTask(); return; }
    setTaskProgress(1, 1, "打包完成，开始下载…");
    window.location.href = rootUrl("/api/download_file?task_id=" + encodeURIComponent(result.task_id));
    state.taskHideTimer = setTimeout(hideTask, 2500);
  } catch (err) {
    hideTask();
    toast(err.message);
  }
}

function showTask(text, { cancellable = false } = {}) {
  if (state.taskHideTimer) {
    clearTimeout(state.taskHideTimer);
    state.taskHideTimer = null;
  }
  let panel = $("#taskPanel");
  if (!panel) {
    panel = el("div", "task-panel");
    panel.id = "taskPanel";
    const head = el("div", "task-head");
    const title = el("b", "", "任务进行中");
    title.id = "taskTitle";
    const cancelBtn = el("button", "btn btn-ghost btn-sm", "取消");
    cancelBtn.id = "taskCancelBtn";
    cancelBtn.type = "button";
    cancelBtn.addEventListener("click", async () => {
      if (!state.activeTaskId) return;
      cancelBtn.disabled = true;
      cancelBtn.textContent = "取消中…";
      try {
        await api("/api/task/cancel", { method: "POST", body: { task_id: state.activeTaskId } });
      } catch (e) {}
    });
    head.append(title, cancelBtn);
    const bar = el("div", "task-bar");
    const inner = el("span");
    inner.id = "taskBar";
    bar.appendChild(inner);
    const textNode = el("div", "task-text");
    textNode.id = "taskText";
    panel.append(head, bar, textNode);
    document.body.appendChild(panel);
  }
  state.activeTaskId = null;
  const cancelBtn = $("#taskCancelBtn");
  if (cancelBtn) {
    cancelBtn.disabled = false;
    cancelBtn.textContent = "取消";
    cancelBtn.classList.toggle("hidden", !cancellable);
  }
  setTaskText(text);
  $("#taskBar").style.width = "2%";
  panel.classList.remove("hidden");
}

function setTaskText(text) {
  const node = $("#taskText");
  if (node) node.textContent = text;
}

function setTaskProgress(done, total, message) {
  const bar = $("#taskBar");
  if (bar) bar.style.width = total > 0 ? Math.min(100, Math.round(done / total * 100)) + "%" : "35%";
  if (message) setTaskText(message);
}

function hideTask() {
  if (state.taskHideTimer) {
    clearTimeout(state.taskHideTimer);
    state.taskHideTimer = null;
  }
  state.activeTaskId = null;
  const panel = $("#taskPanel");
  if (panel) panel.classList.add("hidden");
}

async function waitTask(taskId, onProgress) {
  let misses = 0;
  while (true) {
    try {
      const data = await api("/api/task/status?task_id=" + encodeURIComponent(taskId));
      if (onProgress) onProgress(data);
      if (data.status === "done") return data;
      if (data.status === "cancelled") { toast(data.message || "任务已取消", "info"); return null; }
      if (data.status === "failed") { toast(data.message || "操作失败"); return null; }
    } catch (err) {
      if (err.status === 404) {
        toast("任务不存在或已过期");
        return null;
      }
      if (++misses >= 5) { toast(err.message || "查询任务状态失败"); return null; }
    }
    await sleep(700);
  }
}

async function openMoveModal(paths, action) {
  state.destSources = paths;
  state.destAction = action;
  state.destSelected = null;
  state.destExpanded = new Set([""]);
  $("#moveTitle").textContent = action === "move" ? "移动到文件夹" : "复制到文件夹";
  $("#destFilter").value = "";
  openModal("moveModal");
  await loadDests();
}

async function loadDests() {
  const tree = $("#destTree");
  tree.innerHTML = '<div class="tree-empty">加载中…</div>';
  try {
    const q = new URLSearchParams({
      exclude: state.destSources.join(","),
      exclude_json: JSON.stringify(state.destSources),
    });
    const data = await api("/api/folders?" + q.toString());
    state.destFolders = data.folders || [];
    renderDestTree();
  } catch (err) {
    tree.innerHTML = "";
    tree.appendChild(el("div", "tree-empty", err.message || "加载文件夹失败"));
  }
}

function buildDestTree() {
  const nodes = new Map();
  let root = null;
  for (const folder of state.destFolders) {
    nodes.set(folder.path, { ...folder, children: [] });
  }
  for (const folder of state.destFolders) {
    const node = nodes.get(folder.path);
    if (folder.depth === 0) { root = node; continue; }
    const index = folder.path.lastIndexOf("/");
    const parent = nodes.get(index === -1 ? "" : folder.path.slice(0, index));
    if (parent) parent.children.push(node);
  }
  return root;
}

function renderDestTree() {
  const box = $("#destTree");
  const filter = $("#destFilter").value.trim().toLowerCase();
  box.innerHTML = "";
  if (!state.destFolders.length) {
    box.appendChild(el("div", "tree-empty", "没有可选的文件夹"));
    return;
  }
  if (filter) {
    const hits = state.destFolders.filter((f) =>
      f.name.toLowerCase().includes(filter) || ("/" + f.path).toLowerCase().includes(filter));
    if (!hits.length) {
      box.appendChild(el("div", "tree-empty", "无匹配文件夹"));
      return;
    }
    hits.slice(0, 300).forEach((folder) => {
      const row = el("div", "tree-row" + (folder.path === state.destSelected ? " selected" : ""));
      row.appendChild(icon("i-folder", "icon tree-icon"));
      const name = el("span", "", folder.name);
      const path = el("span", "tree-path", "/" + (folder.path || ""));
      const wrap = el("span", "", "");
      wrap.append(name, path);
      row.appendChild(wrap);
      row.addEventListener("click", () => { state.destSelected = folder.path; renderDestTree(); });
      box.appendChild(row);
    });
    return;
  }
  const root = buildDestTree();
  if (!root) return;
  const append = (node, depth) => {
    const row = el("div", "tree-row" + (node.path === state.destSelected ? " selected" : ""));
    row.style.paddingLeft = (8 + depth * 16) + "px";
    const hasChildren = node.children.length > 0;
    const arrow = el("span", "tree-arrow" + (hasChildren ? "" : " hidden-arrow"),
      hasChildren && state.destExpanded.has(node.path) ? "▼" : "▶");
    if (hasChildren) {
      arrow.addEventListener("click", (event) => {
        event.stopPropagation();
        if (state.destExpanded.has(node.path)) state.destExpanded.delete(node.path);
        else state.destExpanded.add(node.path);
        renderDestTree();
      });
    }
    row.append(arrow, icon("i-folder", "icon tree-icon"), el("span", "", node.name));
    row.addEventListener("click", () => { state.destSelected = node.path; renderDestTree(); });
    box.appendChild(row);
    if (hasChildren && state.destExpanded.has(node.path)) {
      node.children.forEach((child) => append(child, depth + 1));
    }
  };
  append(root, 0);
}

async function submitMoveCopy() {
  if (state.destSelected === null) {
    toast("请先选择目标文件夹", "warning");
    return;
  }
  const action = state.destAction;
  const sources = state.destSources;
  const dest = state.destSelected;
  closeModal("moveModal");
  showTask(action === "move" ? "正在移动…" : "正在复制…", { cancellable: true });
  try {
    let endpoint;
    let body;
    if (sources.length > 1) {
      endpoint = action === "move" ? "/api/move_many" : "/api/copy_many";
      body = { srcs: sources, dest_dir: dest };
    } else {
      endpoint = action === "move" ? "/api/move" : "/api/copy";
      body = { src: sources[0], dest_dir: dest };
    }
    const result = await api(endpoint, { method: "POST", body });
    if (result.task_id) {
      state.activeTaskId = result.task_id;
      const done = await waitTask(result.task_id, (data) => setTaskProgress(data.done, data.total, data.message));
      hideTask();
      if (!done) return;
      toast(done.message || "操作完成", "success");
    } else {
      hideTask();
      toast("操作完成", "success");
    }
    state.selection.clear();
    loadFiles();
  } catch (err) {
    hideTask();
    toast(err.message);
  }
}

function bindTableEvents() {
  const handleCheckAll = (checked) => {
    state.selection.clear();
    const scope = state.mode === "grid" ? "#gridView" : "#fileBody";
    $$(scope + " .item-check[data-path]").forEach((node) => {
      node.checked = checked;
      if (checked) state.selection.add(node.dataset.path);
      const host = node.closest("tr, .grid-card");
      if (host) host.classList.toggle("selected", checked);
    });
    renderSelection();
  };
  $("#checkAll").addEventListener("change", (event) => handleCheckAll(event.target.checked));
  $("#checkAllMobile")?.addEventListener("change", (event) => handleCheckAll(event.target.checked));
  $("#mobileSortSelect")?.addEventListener("change", (event) => {
    navigate(urlForListing({ sort: event.target.value, page: 1 }));
  });
  $("#mobileSortOrder")?.addEventListener("click", () => {
    const nextOrder = state.order === "asc" ? "desc" : "asc";
    navigate(urlForListing({ order: nextOrder, page: 1 }));
  });
}

function bindToolbar() {
  $("#btnUploadFiles")?.addEventListener("click", () => $("#fileInput").click());
  $("#btnUploadMenu")?.addEventListener("click", (event) => {
    event.stopPropagation();
    const menu = $("#uploadMenu");
    if (!menu) return;
    if (!menu.classList.contains("hidden")) { closeMenus(); return; }
    closeMenus();
    const rect = $("#uploadSplit").getBoundingClientRect();
    positionMenu(menu, rect.left, rect.bottom + 6);
  });
  $("#menuUploadFiles")?.addEventListener("click", () => { closeMenus(); $("#fileInput").click(); });
  $("#menuUploadFolder")?.addEventListener("click", () => { closeMenus(); $("#folderInput").click(); });
  $("#btnClearSelection")?.addEventListener("click", () => {
    state.selection.clear();
    renderSelection();
  });
  document.addEventListener("click", (event) => {
    if (!event.target.closest(".pop-menu")) closeMenus();
  });
  window.addEventListener("scroll", closeMenus, true);
  window.addEventListener("resize", closeMenus);
  document.addEventListener("keydown", (event) => {
    if (event.key === "Escape") closeMenus();
  });
  $("#btnNewFolder").addEventListener("click", () => {
    $("#newFolderName").value = "";
    openModal("mkdirModal");
    setTimeout(() => $("#newFolderName").focus(), 50);
  });
  $("#btnCreateFolder").addEventListener("click", doMkdir);
  $("#newFolderName").addEventListener("keydown", (event) => {
    if (event.key === "Enter") { event.preventDefault(); doMkdir(); }
  });
  $("#btnNewFile")?.addEventListener("click", () => {
    $("#newFileName").value = "";
    $("#newFileContent").value = "";
    openModal("mkfileModal");
    setTimeout(() => $("#newFileName").focus(), 50);
  });
  $("#btnCreateFile")?.addEventListener("click", doMkfile);
  $("#newFileName")?.addEventListener("keydown", (event) => {
    if (event.key === "Enter") { event.preventDefault(); doMkfile(); }
  });
  $("#btnDoZipCreate")?.addEventListener("click", doZipCreate);
  $("#zipCreateName")?.addEventListener("keydown", (event) => {
    if (event.key === "Enter") { event.preventDefault(); doZipCreate(); }
  });
  $("#btnCalcHash")?.addEventListener("click", calcStatHash);
  $("#btnCopyHash")?.addEventListener("click", async () => {
    const hash = $("#statHashValue").textContent;
    if (hash && hash !== "—" && await copyText(hash)) toast("SHA-256 已复制", "success");
    else toast("复制失败");
  });
  $("#btnSubmitShare")?.addEventListener("click", submitShareCreate);
  $("#btnCopyShareUrl")?.addEventListener("click", async () => {
    const u = $("#shareResultUrl").value;
    if (u && await copyText(u)) toast("分享链接已复制", "success");
    else toast("复制失败");
  });
  $("#btnShares")?.addEventListener("click", () => {
    openModal("sharesModal");
    loadShares();
  });
  $("#btnRefreshShares")?.addEventListener("click", () => loadShares());
  $("#btnFavToggle")?.addEventListener("click", toggleFavoriteCurrent);
  $("#btnRename").addEventListener("click", doRename);
  $("#renameInput").addEventListener("keydown", (event) => {
    if (event.key === "Enter") { event.preventDefault(); doRename(); }
  });
  $("#fileInput").addEventListener("change", (event) => {
    uploadFiles(event.target.files);
    event.target.value = "";
  });
  $("#folderInput").addEventListener("change", (event) => {
    uploadFiles(event.target.files);
    event.target.value = "";
  });
  $("#btnRefresh").addEventListener("click", () => loadFiles());
  $("#kindFilter")?.addEventListener("change", (event) => {
    navigate(urlForListing({ kind: event.target.value, page: 1 }));
  });
  const runSearch = () => {
    const q = $("#searchInput").value.trim();
    if (q !== state.q) navigate(urlForListing({ q, page: 1 }), { replace: true });
  };
  $("#searchForm").addEventListener("submit", (event) => {
    event.preventDefault();
    const q = $("#searchInput").value.trim();
    navigate(urlForListing({ q, page: 1 }));
  });
  $("#searchInput").addEventListener("input", debounce(runSearch, 350));
  $("#btnClearSearch").addEventListener("click", clearSearch);
  $("#btnBatchDownload").addEventListener("click", () => downloadMany(selectedPaths()));
  $("#btnBatchZip")?.addEventListener("click", () => openZipCreateModal(selectedPaths()));
  $("#btnBatchDelete").addEventListener("click", () => deletePaths(selectedPaths()));
  $("#btnBatchMove").addEventListener("click", () => openMoveModal(selectedPaths(), "move"));
  $("#btnBatchCopy").addEventListener("click", () => openMoveModal(selectedPaths(), "copy"));
  $$("#viewModeSwitch button").forEach((button) => {
    button.addEventListener("click", () => {
      state.mode = button.dataset.mode === "grid" ? "grid" : "list";
      localStorage.setItem(PREFS.mode, state.mode);
      renderModeButtons();
      renderList();
    });
  });
  $$(".sort-btn").forEach((button) => {
    button.addEventListener("click", () => {
      const sort = button.dataset.sort;
      let order = "asc";
      if (state.sort === sort) order = state.order === "asc" ? "desc" : "asc";
      navigate(urlForListing({ sort, order, page: 1 }));
    });
  });
  $("#btnReloadDests").addEventListener("click", loadDests);
  $("#destFilter").addEventListener("input", debounce(renderDestTree, 120));
  $("#btnMoveOk").addEventListener("click", submitMoveCopy);
}

export function initFiles() {
  renderKindFilterOptions();
  const syncPermissions = () => {
    const ro = !!NB.read_only;
    const isGuest = NB.role === "guest";
    $("#normalActions")?.classList.toggle("hidden", ro || state.selection.size > 0);
    $("#btnShares")?.classList.toggle("hidden", ro || isGuest);
  };
  syncPermissions();
  window.addEventListener("nb:readonly-change", () => {
    syncPermissions();
    renderSelection();
    renderList();
  });
  bindTableEvents();
  bindToolbar();
  initUpload({
    getPath: () => state.path,
    onComplete: () => loadFiles({ silent: true }),
  });
  initSpeedTest();
  initPreviewCleanup();
  initNotes();
  $("#searchInput").addEventListener("keydown", (event) => {
    if (event.key === "Escape") clearSearch();
  });
  // PC 快捷键：/ 聚焦搜索，Backspace 返回上级目录
  document.addEventListener("keydown", (event) => {
    const tag = (event.target && event.target.tagName) || "";
    if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || event.target?.isContentEditable) return;
    if ($(".modal.open") || event.ctrlKey || event.metaKey || event.altKey) return;
    if (event.key === "/") {
      event.preventDefault();
      const input = $("#searchInput");
      if (input) { input.focus(); input.select(); }
    } else if (event.key === "Backspace" && state.path) {
      event.preventDefault();
      const parts = state.path.split("/").filter(Boolean);
      parts.pop();
      navigate(urlForListing({ path: parts.join("/"), q: "", page: 1 }));
    }
  });
}
