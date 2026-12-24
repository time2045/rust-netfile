import {
  NB, $, $$, api, closeModal, confirmDialog, debounce, el, fileIcon, icon, navigate, openModal,
  rootUrl, sleep, toast,
} from "./core.js";
import {
  downloadUrl, initPreviewCleanup, inlineUrl, isThumbImage, openPreview, previewable,
} from "./preview.js";
import { initUpload, uploadFiles } from "./upload.js";
import { initSpeedTest } from "./speed.js";
import { initNotes } from "./notes.js";

const MAX_THUMB_BYTES = 15 * 1024 * 1024;

const state = {
  path: "",
  q: "",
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
};

const PREFS = {
  pageSize: "nb_page_size",
  sort: "nb_sort",
  order: "nb_order",
  mode: "nb_view",
  path: "nb_last_path",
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
  renderBreadcrumbs();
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
    });
    const data = await api("/api/list?" + query.toString());
    if (seq !== state.loadSeq) return;
    state.items = data.items || [];
    state.total = data.total || 0;
    state.totalPages = data.total_pages || 1;
    state.page = data.page || 1;
    state.truncated = !!data.truncated;
    renderList();
    renderPager();
    renderSearchNotice();
    renderBreadcrumbs();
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
      navigate(urlForListing({ path: current, q: "", page: 1 }));
    });
    box.append(sep, link);
  });
  if (state.q) {
    const tag = el("span", "search-tag", "搜索: " + state.q);
    const clear = el("button", "crumb-toggle", "✕");
    clear.type = "button";
    clear.title = "清除搜索";
    clear.addEventListener("click", clearSearch);
    tag.append(" ", clear);
    box.appendChild(tag);
  }
}

function renderSearchNotice() {
  const notice = $("#searchNotice");
  if (!state.q) {
    notice.classList.add("hidden");
    return;
  }
  notice.classList.remove("hidden");
  $("#searchKeyword").textContent = state.q;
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
  $("#emptyTitle").textContent = state.q ? "未找到匹配结果" : "当前目录为空";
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
  }
  if (!NB.read_only) {
    menu.appendChild(el("div", "pop-sep"));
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
  const hasMore = !NB.read_only || (!item.is_dir && previewable(item.name));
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
    if (item.is_dir) navigate(urlForListing({ path: item.rel_path, q: "", page: 1 }));
    else if (previewable(item.name)) openItemPreview(item);
    else window.location.href = downloadUrl(item.rel_path);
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
  ["btnBatchCopy", "btnBatchMove", "btnBatchDelete"].forEach((id) => {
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
  addPage(String(state.page), state.page, false, true);
  addPage("›", state.page + 1, state.page >= state.totalPages, false);
  addPage("»", state.totalPages, state.page >= state.totalPages, false);
  pager.append(info, buttons);
}

function clearSearch() {
  navigate(urlForListing({ q: "", page: 1 }));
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
    closeModal("renameModal");
    toast("重命名成功", "success");
    loadFiles();
  } catch (err) {
    toast(err.message);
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
    setTimeout(hideTask, 2500);
  } catch (err) {
    hideTask();
    toast(err.message);
  }
}

async function downloadMany(paths) {
  if (!paths.length) return;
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
    setTimeout(hideTask, 2500);
  } catch (err) {
    hideTask();
    toast(err.message);
  }
}

function showTask(text, { cancellable = false } = {}) {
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
    const exclude = encodeURIComponent(state.destSources.join(","));
    const data = await api("/api/folders?exclude=" + exclude);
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
  const runSearch = () => {
    const q = $("#searchInput").value.trim();
    if (q !== state.q) navigate(urlForListing({ q, page: 1 }));
  };
  $("#searchForm").addEventListener("submit", (event) => {
    event.preventDefault();
    const q = $("#searchInput").value.trim();
    navigate(urlForListing({ q, page: 1 }));
  });
  $("#searchInput").addEventListener("input", debounce(runSearch, 350));
  $("#btnClearSearch").addEventListener("click", clearSearch);
  $("#btnBatchDownload").addEventListener("click", () => downloadMany(selectedPaths()));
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
  if (NB.read_only) {
    $("#normalActions")?.classList.add("hidden");
  }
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
