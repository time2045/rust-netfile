import {
  NB, $, $$, api, confirmDialog, el, formatEta, formatSize, formatSpeed, readCookie, rootUrl,
  showLockScreen, sleep, toast,
} from "./core.js";

const CHUNK_SIZE = 8 * 1024 * 1024;
const MAX_NET_RETRIES = 4;
const MAX_RESYNC_RETRIES = 3;
const MAX_UPLOAD_ROWS = 200;
const CONCURRENCY = 3;

const uploadState = {
  rows: [],
  running: false,
  stopped: false,
  total: 0,
  done: 0,
  resumedBytes: 0,
  start: 0,
  activeXhrs: new Set(),
  failedItems: [],
  autoHideTimer: null,
  getPath: () => "",
  onComplete: () => {},
};

function fileUploadId(targetPath, rel, file) {
  const seed = targetPath + "|" + rel + "|" + file.size + "|" + (file.lastModified || 0);
  let h = 0x811c9dc5;
  let g = 0x9e3779b9;
  for (let i = 0; i < seed.length; i++) {
    const c = seed.charCodeAt(i);
    h = Math.imul(h ^ c, 0x01000193) >>> 0;
    g = Math.imul(g + c, 0x85ebca6b) >>> 0;
  }
  let x = (h ^ seed.length) >>> 0;
  let out = "";
  for (let i = 0; i < 6; i++) {
    x = Math.imul(x ^ (x >>> 15), 0x2545f491) >>> 0;
    out += (x >>> 0).toString(16).padStart(8, "0");
  }
  return "u" + out + (g >>> 0).toString(16).padStart(8, "0");
}

function uploadStatus(uploadId, targetPath, rel, total) {
  const query = new URLSearchParams({
    upload_id: uploadId,
    rel_path: rel,
    current_path: targetPath,
    total_size: String(total),
  });
  return api("/api/upload/status?" + query.toString())
    .then((data) => (typeof data.offset === "number" ? data.offset : 0))
    .catch(() => 0);
}

function sendChunk(row, uploadId, offset, end, onProgress) {
  return new Promise((resolve) => {
    const xhr = new XMLHttpRequest();
    row.xhr = xhr;
    uploadState.activeXhrs.add(xhr);
    const query = new URLSearchParams({
      upload_id: uploadId,
      rel_path: row.rel,
      current_path: row.targetPath,
      total_size: String(row.file.size),
      offset: String(offset),
    });
    let lastProgress = Date.now();
    let watchdogFired = false;
    const watchdog = setInterval(() => {
      if (Date.now() - lastProgress > 45000) {
        watchdogFired = true;
        try { xhr.abort(); } catch (e) {}
      }
    }, 5000);
    const cleanup = () => {
      uploadState.activeXhrs.delete(xhr);
      clearInterval(watchdog);
      row.xhr = null;
    };
    xhr.upload.onprogress = (event) => {
      lastProgress = Date.now();
      onProgress(offset + event.loaded);
    };
    xhr.onload = () => {
      cleanup();
      let data = {};
      try { data = JSON.parse(xhr.responseText); } catch (e) {}
      if (xhr.status === 200 && data.success) {
        resolve({ ok: true, offset: typeof data.offset === "number" ? data.offset : end });
      } else if (xhr.status === 409) {
        resolve({ ok: false, offset: typeof data.offset === "number" ? data.offset : undefined, message: data.message });
      } else if (xhr.status === 413) {
        resolve({ ok: false, perm: true, message: data.message || "超出大小限制" });
      } else if (xhr.status === 401) {
        location.href = rootUrl("/login");
        resolve({ ok: false, abort: true });
      } else if (xhr.status === 423) {
        showLockScreen();
        resolve({ ok: false, abort: true });
      } else if (xhr.status >= 400 && xhr.status < 500) {
        resolve({ ok: false, perm: true, message: data.message || "请求被拒绝（" + xhr.status + "）" });
      } else {
        resolve({ ok: false, net: true });
      }
    };
    xhr.onerror = () => { cleanup(); resolve({ ok: false, net: true }); };
    xhr.onabort = () => {
      cleanup();
      if (watchdogFired) resolve({ ok: false, timeout: true });
      else resolve({ ok: false, abort: true });
    };
    xhr.open("POST", rootUrl("/api/upload/chunk?" + query.toString()));
    xhr.setRequestHeader("X-CSRF-Token", readCookie("netfile_csrf") || "");
    xhr.setRequestHeader("Content-Type", "application/octet-stream");
    xhr.send(row.file.slice(offset, end));
  });
}

async function completeUpload(uploadId, row, mode) {
  const response = await fetch(rootUrl("/api/upload/complete"), {
    method: "POST",
    credentials: "same-origin",
    headers: {
      "Content-Type": "application/json",
      "X-CSRF-Token": readCookie("netfile_csrf") || "",
    },
    body: JSON.stringify({
      upload_id: uploadId,
      rel_path: row.rel,
      current_path: row.targetPath,
      total_size: row.file.size,
      mode,
    }),
  });
  if (response.status === 401) { location.href = rootUrl("/login"); throw new Error("未登录"); }
  if (response.status === 423) { showLockScreen(); throw new Error("服务已锁定"); }
  let data = {};
  try { data = await response.json(); } catch (e) {}
  return { status: response.status, data };
}

function abortUpload(uploadId) {
  fetch(rootUrl("/api/upload/abort"), {
    method: "POST",
    credentials: "same-origin",
    headers: {
      "Content-Type": "application/json",
      "X-CSRF-Token": readCookie("netfile_csrf") || "",
    },
    body: JSON.stringify({ upload_id: uploadId }),
  }).catch(() => {});
}

async function uploadOne(row, mode) {
  const uploadId = fileUploadId(row.targetPath, row.rel, row.file);
  const total = row.file.size;
  let offset = 0;
  let retries = 0;
  let resyncs = 0;
  let settled = false;
  const setStatus = (text, cls = "") => {
    row.statusEl.textContent = text;
    row.statusEl.className = "u-status" + (cls ? " " + cls : "");
  };
  const setBar = (bytes) => {
    const percent = total > 0 ? Math.round(bytes / total * 100) : 100;
    row.barEl.style.width = percent + "%";
    row.loaded = Math.min(bytes, total);
  };
  const finish = (outcome, label, cls = "") => {
    if (settled) return outcome;
    settled = true;
    if (label) setStatus(label, cls);
    row.outcome = outcome;
    return outcome;
  };

  offset = await uploadStatus(uploadId, row.targetPath, row.rel, total);
  row.loaded = Math.min(offset, total);
  row.initialOffset = row.loaded;
  setBar(row.loaded);
  if (offset > 0 && offset < total) setStatus("继续上传…");

  while (true) {
    while (true) {
      if (uploadState.stopped) {
        abortUpload(uploadId);
        return finish("cancel", "已取消");
      }
      if (offset >= total) break;
      const end = Math.min(offset + CHUNK_SIZE, total);
      const result = await sendChunk(row, uploadId, offset, end, (sent) => {
        row.loaded = sent;
        setBar(sent);
        setStatus("上传中 " + Math.round(total > 0 ? sent / total * 100 : 100) + "%");
        updateUploadProgress();
      });
      if (settled) return "cancel";
      if (result.ok) {
        offset = result.offset;
        retries = 0;
        row.loaded = offset;
        setBar(offset);
        updateUploadProgress();
        continue;
      }
      if (typeof result.offset === "number" && result.offset !== offset) {
        if (++resyncs > MAX_RESYNC_RETRIES) {
          return finish("fail", "断点同步失败", "fail");
        }
        offset = result.offset;
        retries = 0;
        continue;
      }
      if (result.perm) {
        return finish("fail", (result.message || "请求被拒绝").slice(0, 16), "fail");
      }
      if (result.timeout) return finish("fail", "连接超时", "fail");
      if (result.abort) {
        if (uploadState.stopped) abortUpload(uploadId);
        return finish("cancel", "已取消");
      }
      retries++;
      if (retries <= MAX_NET_RETRIES) {
        setStatus(`网络不稳，重试 ${retries}/${MAX_NET_RETRIES}`);
        await sleep(Math.min(600 * retries, 3000));
        offset = await uploadStatus(uploadId, row.targetPath, row.rel, total);
        continue;
      }
      return finish("fail", "网络错误", "fail");
    }

    setBar(total);
    setStatus("正在保存…");
    let response;
    try {
      response = await completeUpload(uploadId, row, mode);
    } catch (err) {
      return finish("fail", err.message || "保存失败", "fail");
    }
    if (response.status === 200 && response.data.success) {
      row.loaded = total;
      row.barEl.style.width = "100%";
      return finish("ok", "完成", "ok");
    }
    if (response.status === 409) {
      const data = response.data || {};
      if (data.conflict) return finish("fail", "同名冲突", "fail");
      if (typeof data.offset === "number" && ++resyncs <= MAX_RESYNC_RETRIES) {
        offset = Math.min(data.offset, total);
        retries = 0;
        continue;
      }
      return finish("fail", (data.message || "同名冲突").slice(0, 16), "fail");
    }
    if (response.status === 413) return finish("fail", "超出大小限制", "fail");
    if (response.status >= 400 && response.status < 500) {
      return finish("fail", (response.data.message || "请求被拒绝").slice(0, 16), "fail");
    }
    return finish("fail", "服务器错误 " + response.status, "fail");
  }
}

function addUploadRow(rel, file, targetPath) {
  if (uploadState.rows.length >= MAX_UPLOAD_ROWS) {
    const stub = {
      rel, file, targetPath,
      statusEl: { textContent: "", className: "" },
      barEl: { style: {} },
      loaded: 0, outcome: null, xhr: null,
    };
    uploadState.rows.push(stub);
    return stub;
  }
  const row = el("div", "upload-row");
  const index = el("div", "u-index", String(uploadState.rows.length + 1) + ".");
  const name = el("div", "u-name", rel);
  const status = el("div", "u-status", "等待中");
  const bar = el("div", "u-bar");
  const inner = el("span");
  bar.appendChild(inner);
  row.append(index, name, status, bar);
  $("#uploadList").appendChild(row);
  const item = { rel, file, targetPath, statusEl: status, barEl: inner, loaded: 0, outcome: null, xhr: null };
  row.__row = item;
  uploadState.rows.push(item);
  return item;
}

function updateUploadProgress() {
  const total = uploadState.total || 1;
  let done = 0;
  let resumed = 0;
  for (const row of uploadState.rows) {
    if (row.outcome === "fail" && row.oversize) continue;
    done += row.outcome === "ok" ? row.file.size : Math.min(row.loaded || 0, row.file.size);
    resumed += Math.min(row.initialOffset || 0, row.file.size);
  }
  uploadState.done = done;
  const percent = Math.min(100, Math.round(done / total * 100));
  $("#globalBar").style.width = percent + "%";
  const pctEl = $("#globalPercent");
  if (pctEl) pctEl.textContent = percent + "%";
  const elapsed = Math.max(0.001, (Date.now() - uploadState.start) / 1000);
  const netSent = Math.max(0, done - resumed);
  const speed = netSent / elapsed;
  const remain = Math.max(0, total - done);
  $("#globalText").textContent = `${formatSpeed(speed)} · 剩余 ${formatEta(speed > 0 ? remain / speed : Infinity)}（${formatSize(done)} / ${formatSize(total)}）`;
}

export async function uploadFiles(fileList, relMap, forcedTargetPath = null) {
  const files = Array.from(fileList || []);
  if (!files.length) return;
  if (NB.read_only) {
    toast("当前为只读模式，无法上传文件", "warning");
    return;
  }
  if (uploadState.running) {
    toast("已有上传任务进行中，请等待完成", "warning");
    return;
  }
  if (uploadState.autoHideTimer) {
    clearTimeout(uploadState.autoHideTimer);
    uploadState.autoHideTimer = null;
  }
  // 捕获上传开始时的目录快照，避免用户中途切目录导致上传串台
  const targetPath = forcedTargetPath !== null ? forcedTargetPath : uploadState.getPath();
  const relOf = (file) => (relMap && relMap.get(file)) || file.webkitRelativePath || file.name;
  const limit = Number(NB.upload_limit_bytes || 0);
  const accepted = [];
  const oversize = [];
  for (const file of files) {
    if (limit > 0 && file.size > limit) oversize.push(file);
    else accepted.push(file);
  }
  uploadState.rows = [];
  $("#uploadList").innerHTML = "";
  $("#uploadPanel").classList.remove("hidden");
  $("#uploadList").style.display = "";
  $("#btnCollapseQueue").textContent = "收起";
  if (oversize.length) {
    for (const file of oversize) {
      const row = addUploadRow(relOf(file), file, targetPath);
      if (!row) break;
      row.oversize = true;
      row.statusEl.textContent = "超出大小限制";
      row.statusEl.className = "u-status fail";
      row.barEl.style.width = "100%";
      row.barEl.style.background = "var(--danger)";
      row.outcome = "fail";
    }
    toast(`已跳过 ${oversize.length} 个文件：超过大小限制（${formatSize(limit)}）`, "error");
  }
  if (!accepted.length) {
    $("#globalBar").style.width = "100%";
    const pctEl = $("#globalPercent");
    if (pctEl) pctEl.textContent = "0%";
    $("#globalText").textContent = `已跳过 ${oversize.length} 个超限文件`;
    return;
  }

  uploadState.running = true;
  let mode = "ask";
  const configured = NB.conflict_mode || "ask";
  if (configured === "ask") {
    try {
      const rels = accepted.map(relOf);
      const result = await api("/api/check_conflicts", {
        method: "POST",
        body: { current_path: targetPath, rel_paths: rels },
      });
      if (result.conflicts && result.conflicts.length) {
        const names = result.conflicts.slice(0, 12).join("、");
        const more = result.conflicts.length > 12 ? ` 等 ${result.conflicts.length} 个` : "";
        const choice = await confirmDialog({
          title: "检测到同名项目",
          message: `以下 ${result.conflicts.length} 个项目已存在：\n${names}${more}\n\n请选择处理方式：`,
          okText: "覆盖",
          showRename: true,
          danger: true,
        });
        if (choice === null) {
          uploadState.running = false;
          if (!oversize.length) $("#uploadPanel").classList.add("hidden");
          return;
        }
        mode = choice === "rename" ? "rename" : "overwrite";
      }
    } catch (err) {
      uploadState.running = false;
      toast(err.message);
      return;
    }
  } else {
    mode = configured;
  }

  uploadState.stopped = false;
  uploadState.failedItems = [];
  const rows = accepted.map((file) => addUploadRow(relOf(file), file, targetPath)).filter(Boolean);
  const totalBytes = accepted.reduce((sum, file) => sum + file.size, 0);
  uploadState.total = totalBytes;
  uploadState.done = 0;
  uploadState.start = Date.now();
  updateUploadProgress();
  $("#uploadCount").textContent = "0 / " + accepted.length;
  $("#uploadCount").classList.remove("hidden");
  $("#globalBar").style.width = "0%";
  const pctEl = $("#globalPercent");
  if (pctEl) pctEl.textContent = "0%";
  $("#globalText").textContent = "准备上传…";
  $("#btnStopUpload").classList.remove("hidden");
  $("#btnRetryFailed").classList.add("hidden");
  $("#btnCollapseQueue").textContent = "收起";
  $("#uploadList").style.display = "";

  let next = 0;
  let success = 0;
  let failed = 0;
  const worker = async () => {
    while (true) {
      const index = next++;
      if (index >= rows.length) return;
      const row = rows[index];
      if (uploadState.stopped) {
        row.statusEl.textContent = "已取消";
        row.outcome = "cancel";
        continue;
      }
      row.statusEl.textContent = "上传中";
      const outcome = await uploadOne(row, mode);
      if (outcome === "ok") {
        success++;
      } else if (outcome === "fail") {
        failed++;
        uploadState.failedItems.push({ file: row.file, rel: row.rel, targetPath: row.targetPath });
      }
      $("#uploadCount").textContent = `${success} / ${accepted.length}`;
      updateUploadProgress();
    }
  };
  const workerCount = Math.min(CONCURRENCY, rows.length);
  try {
    await Promise.all(Array.from({ length: workerCount }, () => worker()));
  } finally {
    uploadState.running = false;
  }

  $("#btnStopUpload").classList.add("hidden");
  uploadState.activeXhrs.clear();
  if (uploadState.stopped) {
    $("#globalText").textContent = "已停止上传（未完成的文件未保存）";
    toast("已停止上传", "info");
  } else if (failed > 0) {
    $("#globalText").textContent = `上传结束：${success} 成功，${failed} 失败`;
    $("#btnRetryFailed").classList.remove("hidden");
    toast(`有 ${failed} 个文件上传失败，可点击重试`, "error");
  } else if (oversize.length > 0) {
    $("#globalText").textContent = `上传完成：${success} 成功，${oversize.length} 个超限已跳过`;
    toast(`上传完成（${oversize.length} 个超限文件已跳过）`, "warning");
  } else {
    $("#globalText").textContent = "上传完成";
    const pctDone = $("#globalPercent");
    if (pctDone) pctDone.textContent = "100%";
    toast("上传完成", "success");
    uploadState.autoHideTimer = setTimeout(() => {
      uploadState.autoHideTimer = null;
      if (uploadState.running) return;
      $("#uploadPanel")?.classList.add("hidden");
      const list = $("#uploadList");
      if (list) list.innerHTML = "";
      uploadState.rows = [];
    }, 1800);
  }
  $("#uploadCount").classList.add("hidden");
  uploadState.stopped = false;
  if (success > 0) uploadState.onComplete();
}

function bindDragAndDrop() {
  const overlay = $("#dropOverlay");
  let depth = 0;
  let internalDrag = false;
  window.addEventListener("dragstart", () => { internalDrag = true; });
  window.addEventListener("dragend", () => {
    internalDrag = false;
    depth = 0;
    overlay.classList.add("hidden");
  });

  const isExternalFileDrag = (event) => {
    if (internalDrag || NB.read_only) return false;
    if (document.querySelector(".modal.open")) return false;
    const types = event.dataTransfer && event.dataTransfer.types;
    if (!types) return false;
    return Array.from(types).includes("Files");
  };

  window.addEventListener("dragenter", (event) => {
    if (!isExternalFileDrag(event)) return;
    event.preventDefault();
    depth++;
    overlay.classList.remove("hidden");
  });
  window.addEventListener("dragover", (event) => {
    if (!isExternalFileDrag(event)) return;
    event.preventDefault();
  });
  window.addEventListener("dragleave", (event) => {
    if (depth === 0) return;
    event.preventDefault();
    depth = Math.max(0, depth - 1);
    if (depth === 0) overlay.classList.add("hidden");
  });
  window.addEventListener("drop", async (event) => {
    const valid = isExternalFileDrag(event);
    depth = 0;
    overlay.classList.add("hidden");
    if (!valid) return;
    event.preventDefault();
    const items = event.dataTransfer?.items;
    if (!items || !items.length) return;
    const files = [];
    const relMap = new Map();
    async function walk(entry, prefix) {
      if (entry.isFile) {
        const file = await new Promise((resolve, reject) => entry.file(resolve, reject));
        files.push(file);
        relMap.set(file, prefix + file.name);
      } else if (entry.isDirectory) {
        const reader = entry.createReader();
        const children = [];
        while (true) {
          const batch = await new Promise((resolve, reject) => reader.readEntries(resolve, reject));
          if (!batch.length) break;
          children.push(...batch);
        }
        for (const child of children) await walk(child, prefix + entry.name + "/");
      }
    }
    const roots = [];
    for (const item of items) {
      const entry = item.webkitGetAsEntry && item.webkitGetAsEntry();
      if (entry) roots.push(entry);
      else if (item.kind === "file") {
        const file = item.getAsFile();
        if (file) { files.push(file); relMap.set(file, file.name); }
      }
    }
    for (const entry of roots) await walk(entry, "");
    if (files.length) uploadFiles(files, relMap);
  });
}

function bindPaste() {
  document.addEventListener("paste", (event) => {
    if (document.querySelector(".modal.open")) return;
    const active = document.activeElement;
    if (active && (active.tagName === "INPUT" || active.tagName === "TEXTAREA" || active.isContentEditable)) {
      return;
    }
    const data = event.clipboardData;
    if (!data || !data.items) return;
    const files = [];
    const stamp = () => {
      const d = new Date();
      const p = (n, l = 2) => String(n).padStart(l, "0");
      return d.getFullYear() + p(d.getMonth() + 1) + p(d.getDate()) + "_" + p(d.getHours()) + p(d.getMinutes()) + p(d.getSeconds()) + p(d.getMilliseconds(), 3);
    };
    for (const item of data.items) {
      if (item.kind !== "file") continue;
      let file = item.getAsFile();
      if (!file) continue;
      if (!file.name || /^image\.(png|jpe?g)$/i.test(file.name) || file.name === "blob") {
        const ext = ((file.type.split("/")[1] || "png").toLowerCase()).replace("jpeg", "jpg");
        file = new File([file], "截图_" + stamp() + "." + ext, { type: file.type });
      }
      files.push(file);
    }
    if (!files.length) return;
    event.preventDefault();
    if (NB.read_only) {
      toast("当前为只读模式，无法粘贴上传", "warning");
      return;
    }
    toast(`检测到 ${files.length} 个剪贴板文件，开始上传`, "info");
    uploadFiles(files);
  }, true);
}

export function initUpload({ getPath, onComplete }) {
  uploadState.getPath = getPath;
  uploadState.onComplete = onComplete;
  bindDragAndDrop();
  bindPaste();
  $("#btnStopUpload").addEventListener("click", () => {
    if (!uploadState.running) return;
    uploadState.stopped = true;
    for (const xhr of [...uploadState.activeXhrs]) {
      try { xhr.abort(); } catch (e) {}
    }
  });
  $("#btnRetryFailed").addEventListener("click", () => {
    const failed = uploadState.failedItems.slice();
    if (!failed.length) return;
    $("#btnRetryFailed").classList.add("hidden");
    uploadState.failedItems = [];
    const files = failed.map((item) => item.file);
    const map = new Map(failed.map((item) => [item.file, item.rel]));
    const targetPath = failed[0].targetPath ?? uploadState.getPath();
    uploadFiles(files, map, targetPath);
  });
  $("#btnClearQueue").addEventListener("click", () => {
    $$("#uploadList .upload-row").forEach((node) => {
      const outcome = node.__row && node.__row.outcome;
      if (outcome === "ok" || outcome === "cancel" || outcome === "fail") {
        node.remove();
      }
    });
    uploadState.rows = uploadState.rows.filter((r) => !r.outcome);
    if (!$("#uploadList .upload-row")) $("#uploadPanel").classList.add("hidden");
  });
  $("#btnCollapseQueue").addEventListener("click", () => {
    const list = $("#uploadList");
    const hidden = list.style.display === "none";
    list.style.display = hidden ? "" : "none";
    $("#btnCollapseQueue").textContent = hidden ? "收起" : "展开";
  });
  window.addEventListener("beforeunload", (event) => {
    if (uploadState.activeXhrs.size > 0) {
      event.preventDefault();
      event.returnValue = "";
    }
  });
}
