import {
  NB, $, $$, api, closeModal, confirmDialog, copyText, el, extensionOf, formatSize, icon, openModal,
  rootUrl, setModalCloseGuard, showLockScreen, toast,
} from "./core.js";

const IMAGE_EXTS = ["jpg", "jpeg", "png", "gif", "webp", "bmp", "avif", "ico"];
const VIDEO_EXTS = ["mp4", "webm", "ogv", "mov", "m4v"];
const AUDIO_EXTS = ["mp3", "wav", "ogg", "m4a", "flac", "aac"];
const TEXT_EXTS = [
  "txt", "md", "log", "json", "xml", "csv", "yml", "yaml", "toml", "ini", "conf", "cfg",
  "env", "properties", "rs", "go", "py", "js", "mjs", "cjs", "jsx", "ts", "tsx",
  "css", "scss", "less", "html", "htm", "svg", "sh", "bat", "cmd", "ps1", "sql",
  "c", "cpp", "h", "hpp", "java", "kt", "swift", "rb", "lua", "php", "vue",
];

const ctx = {
  item: null,
  gallery: [],
  galleryIndex: -1,
  editing: false,
  dirty: false,
  mdRaw: false,
  truncated: false,
  originalText: "",
  imgScale: 1,
  imgRotate: 0,
  imgX: 0,
  imgY: 0,
  onExtract: null,
  onSaved: null,
};

export function downloadUrl(rel) {
  return rootUrl("/api/download?path=" + encodeURIComponent(rel));
}

export function inlineUrl(rel) {
  return rootUrl("/api/download?inline=1&path=" + encodeURIComponent(rel));
}

export function isThumbImage(name) {
  return IMAGE_EXTS.includes(extensionOf(name));
}

export function previewable(name) {
  const ext = extensionOf(name);
  return IMAGE_EXTS.includes(ext)
    || VIDEO_EXTS.includes(ext)
    || AUDIO_EXTS.includes(ext)
    || TEXT_EXTS.includes(ext)
    || ext === "pdf"
    || ext === "zip";
}

function resetExtraControls() {
  ctx.editing = false;
  ctx.dirty = false;
  ctx.mdRaw = false;
  ctx.truncated = false;
  ctx.imgScale = 1;
  ctx.imgRotate = 0;
  ctx.imgX = 0;
  ctx.imgY = 0;
  $("#previewNav")?.classList.add("hidden");
  $("#previewImgTools")?.classList.add("hidden");
  $("#previewOpenTab")?.classList.add("hidden");
  $("#previewMdRaw")?.classList.add("hidden");
  $("#previewEdit")?.classList.add("hidden");
  $("#previewSave")?.classList.add("hidden");
  $("#previewCancelEdit")?.classList.add("hidden");
  $("#previewExtract")?.classList.add("hidden");
}

function updateGalleryControls() {
  const nav = $("#previewNav");
  if (!nav) return;
  const show = ctx.gallery.length > 1 && ctx.galleryIndex >= 0;
  nav.classList.toggle("hidden", !show);
  if (show) {
    $("#previewCounter").textContent = `${ctx.galleryIndex + 1} / ${ctx.gallery.length}`;
    $("#previewPrev").disabled = ctx.galleryIndex <= 0;
    $("#previewNext").disabled = ctx.galleryIndex >= ctx.gallery.length - 1;
  }
}

function stepGallery(delta) {
  if (ctx.editing || ctx.gallery.length <= 1 || ctx.galleryIndex < 0) return;
  const next = ctx.galleryIndex + delta;
  if (next < 0 || next >= ctx.gallery.length) return;
  openPreview(ctx.gallery[next], {
    gallery: ctx.gallery,
    onExtract: ctx.onExtract,
    onSaved: ctx.onSaved,
  });
}

function enterTextEdit() {
  if (!ctx.item || NB.read_only) return;
  ctx.editing = true;
  ctx.dirty = false;
  const body = $("#previewBody");
  body.innerHTML = "";
  const area = el("textarea", "preview-editor");
  area.id = "previewEditor";
  area.value = ctx.originalText;
  area.spellcheck = false;
  area.addEventListener("input", () => {
    ctx.dirty = area.value !== ctx.originalText;
  });
  body.appendChild(area);
  $("#previewMdRaw")?.classList.add("hidden");
  $("#previewEdit").classList.add("hidden");
  $("#previewSave").classList.remove("hidden");
  $("#previewCancelEdit").classList.remove("hidden");
  area.focus();
}

function appendInline(parent, text) {
  const tokenRe = /(\*\*[^*]+\*\*|\*[^*\n]+\*|~~[^~]+~~|`[^`]+`|\[[^\]]+\]\(https?:\/\/[^)\s]+\))/g;
  let last = 0;
  let match;
  while ((match = tokenRe.exec(text)) !== null) {
    if (match.index > last) parent.append(text.slice(last, match.index));
    const tok = match[0];
    if (tok.startsWith("**") && tok.endsWith("**")) {
      parent.appendChild(el("strong", "", tok.slice(2, -2)));
    } else if (tok.startsWith("*") && tok.endsWith("*")) {
      parent.appendChild(el("em", "", tok.slice(1, -1)));
    } else if (tok.startsWith("~~") && tok.endsWith("~~")) {
      parent.appendChild(el("del", "", tok.slice(2, -2)));
    } else if (tok.startsWith("`") && tok.endsWith("`")) {
      parent.appendChild(el("code", "", tok.slice(1, -1)));
    } else if (tok.startsWith("[")) {
      const m = tok.match(/^\[([^\]]+)\]\((https?:\/\/[^)\s]+)\)$/);
      if (m) {
        const a = el("a", "", m[1]);
        a.href = m[2];
        a.target = "_blank";
        a.rel = "noopener noreferrer";
        parent.appendChild(a);
      } else {
        parent.append(tok);
      }
    }
    last = tokenRe.lastIndex;
  }
  if (last < text.length) parent.append(text.slice(last));
}

function renderMarkdown(text) {
  const wrap = el("div", "md-view");
  const lines = String(text || "").replace(/\r\n?/g, "\n").split("\n");
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    if (!line.trim()) { i++; continue; }
    if (line.trim().startsWith("```")) {
      const codeLines = [];
      i++;
      while (i < lines.length && !lines[i].trim().startsWith("```")) {
        codeLines.push(lines[i++]);
      }
      if (i < lines.length) i++;
      const pre = el("pre", "md-code");
      pre.appendChild(el("code", "", codeLines.join("\n")));
      wrap.appendChild(pre);
      continue;
    }
    const heading = line.match(/^(#{1,4})\s+(.+)$/);
    if (heading) {
      const h = el("h" + heading[1].length);
      appendInline(h, heading[2].trim());
      wrap.appendChild(h);
      i++;
      continue;
    }
    if (/^\s*([-*_])\1{2,}\s*$/.test(line)) {
      wrap.appendChild(el("hr"));
      i++;
      continue;
    }
    if (line.startsWith(">")) {
      const quote = el("blockquote");
      while (i < lines.length && lines[i].startsWith(">")) {
        const p = el("p");
        appendInline(p, lines[i].replace(/^>\s?/, ""));
        quote.appendChild(p);
        i++;
      }
      wrap.appendChild(quote);
      continue;
    }
    // GFM 表格
    if (line.includes("|") && i + 1 < lines.length && /^\s*\|?[\s:-]+\|[\s|:-]*$/.test(lines[i + 1])) {
      const parseCells = (row) => row.trim().replace(/^\||\|$/g, "").split("|").map((s) => s.trim());
      const table = el("table", "md-table");
      const thead = el("thead");
      const headTr = el("tr");
      for (const cell of parseCells(line)) {
        const th = el("th");
        appendInline(th, cell);
        headTr.appendChild(th);
      }
      thead.appendChild(headTr);
      table.appendChild(thead);
      const tbody = el("tbody");
      i += 2;
      while (i < lines.length && lines[i].includes("|") && lines[i].trim()) {
        const tr = el("tr");
        for (const cell of parseCells(lines[i])) {
          const td = el("td");
          appendInline(td, cell);
          tr.appendChild(td);
        }
        tbody.appendChild(tr);
        i++;
      }
      table.appendChild(tbody);
      wrap.appendChild(table);
      continue;
    }
    if (/^\s*[-*+]\s+/.test(line)) {
      const ul = el("ul");
      while (i < lines.length && /^\s*[-*+]\s+/.test(lines[i])) {
        const li = el("li");
        appendInline(li, lines[i].replace(/^\s*[-*+]\s+/, ""));
        ul.appendChild(li);
        i++;
      }
      wrap.appendChild(ul);
      continue;
    }
    if (/^\s*\d+\.\s+/.test(line)) {
      const ol = el("ol");
      while (i < lines.length && /^\s*\d+\.\s+/.test(lines[i])) {
        const li = el("li");
        appendInline(li, lines[i].replace(/^\s*\d+\.\s+/, ""));
        ol.appendChild(li);
        i++;
      }
      wrap.appendChild(ol);
      continue;
    }
    const p = el("p");
    appendInline(p, line);
    wrap.appendChild(p);
    i++;
  }
  return wrap;
}

function renderTextContent(body, text) {
  body.innerHTML = "";
  const isMd = ctx.item && extensionOf(ctx.item.name) === "md";
  const rawBtn = $("#previewMdRaw");
  if (rawBtn) {
    rawBtn.classList.toggle("hidden", !isMd);
    rawBtn.textContent = ctx.mdRaw ? "渲染预览" : "源码";
  }
  if (isMd && !ctx.mdRaw) {
    body.appendChild(renderMarkdown(text));
  } else {
    body.appendChild(el("pre", "", text));
  }
  if (ctx.truncated) {
    body.appendChild(el("p", "preview-note", "文件超过 512 KB，仅预览前 512 KB（大文件不支持在线编辑）"));
  }
}

async function cancelTextEdit() {
  if (ctx.dirty) {
    const choice = await confirmDialog({
      title: "放弃修改",
      message: "当前文本有未保存的修改，确定放弃吗？",
      okText: "放弃修改",
    });
    if (choice !== "ok") return;
  }
  exitTextEdit(ctx.originalText);
}

function exitTextEdit(text) {
  ctx.editing = false;
  ctx.dirty = false;
  const body = $("#previewBody");
  renderTextContent(body, text);
  $("#previewSave").classList.add("hidden");
  $("#previewCancelEdit").classList.add("hidden");
  if (!NB.read_only && !ctx.truncated) $("#previewEdit").classList.remove("hidden");
}

async function saveTextEdit() {
  const area = $("#previewEditor");
  if (!area || !ctx.item) return;
  const content = area.value;
  const btn = $("#previewSave");
  btn.disabled = true;
  btn.textContent = "保存中…";
  try {
    await api("/api/text/save", {
      method: "POST",
      body: { path: ctx.item.rel_path, content },
    });
    ctx.originalText = content;
    exitTextEdit(content);
    toast("文件已保存", "success");
    if (ctx.onSaved) ctx.onSaved();
  } catch (err) {
    toast(err.message);
  } finally {
    btn.disabled = false;
    btn.textContent = "保存";
  }
}

export async function openPreview(item, { gallery = [], onExtract = null, onSaved = null } = {}) {
  const ext = extensionOf(item.name);
  ctx.item = item;
  ctx.onExtract = onExtract;
  ctx.onSaved = onSaved;
  ctx.gallery = IMAGE_EXTS.includes(ext) ? gallery : [];
  ctx.galleryIndex = ctx.gallery.findIndex((x) => x.rel_path === item.rel_path);
  resetExtraControls();

  $("#previewName").textContent = item.name;
  $("#previewMeta").textContent = [item.size || "文件夹", item.mtime, "/" + item.rel_path].filter(Boolean).join(" · ");
  $("#previewDownload").href = downloadUrl(item.rel_path);
  const body = $("#previewBody");
  body.innerHTML = "";
  body.classList.toggle("is-image", IMAGE_EXTS.includes(ext));
  openModal("previewModal");

  if (IMAGE_EXTS.includes(ext)) {
    const img = el("img");
    img.src = inlineUrl(item.rel_path);
    img.alt = item.name;
    img.draggable = false;
    img.addEventListener("dragstart", (e) => e.preventDefault());
    img.addEventListener("dblclick", () => {
      resetImgTransform();
    });
    let dragging = false;
    let startX = 0;
    let startY = 0;
    let baseX = 0;
    let baseY = 0;
    img.addEventListener("mousedown", (e) => {
      if (e.button !== 0) return;
      e.preventDefault();
      dragging = true;
      startX = e.clientX;
      startY = e.clientY;
      baseX = ctx.imgX;
      baseY = ctx.imgY;
      img.classList.add("is-dragging");
      const onMove = (ev) => {
        if (!dragging) return;
        ctx.imgX = baseX + (ev.clientX - startX);
        ctx.imgY = baseY + (ev.clientY - startY);
        applyImgTransform();
      };
      const onUp = () => {
        dragging = false;
        img.classList.remove("is-dragging");
        window.removeEventListener("mousemove", onMove);
        window.removeEventListener("mouseup", onUp);
      };
      window.addEventListener("mousemove", onMove);
      window.addEventListener("mouseup", onUp);
    });
    body.appendChild(img);
    $("#previewImgTools")?.classList.remove("hidden");
    applyImgTransform();
    updateGalleryControls();
    return;
  }
  if (VIDEO_EXTS.includes(ext)) {
    const video = el("video");
    video.controls = true;
    video.autoplay = false;
    video.src = inlineUrl(item.rel_path);
    body.appendChild(video);
    return;
  }
  if (AUDIO_EXTS.includes(ext)) {
    const audio = el("audio");
    audio.controls = true;
    audio.src = inlineUrl(item.rel_path);
    body.appendChild(audio);
    return;
  }
  if (ext === "pdf") {
    const url = inlineUrl(item.rel_path);
    const frame = el("iframe", "preview-pdf");
    frame.src = url;
    frame.title = item.name;
    body.appendChild(frame);
    const openTab = $("#previewOpenTab");
    if (openTab) {
      openTab.href = url;
      openTab.classList.remove("hidden");
    }
    return;
  }
  if (ext === "zip") {
    body.appendChild(el("div", "preview-placeholder", "正在读取压缩包目录…"));
    try {
      const data = await api("/api/zip/list?path=" + encodeURIComponent(item.rel_path));
      if (ctx.item?.rel_path !== item.rel_path) return;
      body.innerHTML = "";
      const wrap = el("div", "zip-list");
      const summary = el(
        "div",
        "zip-summary",
        `共 ${data.total_entries} 个条目 · 解压后约 ${formatSize(data.total_size)}` + (data.truncated ? "（仅展示前 2000 条）" : ""),
      );
      wrap.appendChild(summary);
      if (!data.entries || !data.entries.length) {
        wrap.appendChild(el("div", "preview-placeholder", "压缩包为空"));
      } else {
        for (const entry of data.entries) {
          const row = el("div", "zip-row");
          const nameCell = el("span", "zip-name");
          nameCell.append(icon(entry.is_dir ? "i-folder" : "i-file"), el("span", "", entry.name));
          const right = el("span", "zip-row-right");
          right.appendChild(el("span", "zip-size", entry.is_dir ? "目录" : formatSize(entry.size)));
          if (!entry.is_dir) {
            const dl = el("a", "zip-dl-link", "下载");
            dl.href = rootUrl("/api/zip/entry?path=" + encodeURIComponent(item.rel_path) + "&entry=" + encodeURIComponent(entry.name));
            right.appendChild(dl);
          }
          row.append(nameCell, right);
          wrap.appendChild(row);
        }
      }
      body.appendChild(wrap);
      if (!NB.read_only && ctx.onExtract) {
        $("#previewExtract")?.classList.remove("hidden");
      }
    } catch (err) {
      if (ctx.item?.rel_path !== item.rel_path) return;
      body.innerHTML = "";
      body.appendChild(el("div", "preview-placeholder", err.message || "无法读取压缩包"));
    }
    return;
  }

  body.appendChild(el("div", "preview-placeholder", "正在加载文本预览…"));
  try {
    const response = await fetch(rootUrl("/api/preview?path=" + encodeURIComponent(item.rel_path)), {
      cache: "no-store",
      credentials: "same-origin",
    });
    if (response.status === 401) { location.href = rootUrl("/login"); return; }
    if (response.status === 423) { showLockScreen(); return; }
    const text = await response.text();
    if (!response.ok) {
      let msg = text || "无法预览该文件";
      try {
        const parsed = JSON.parse(text);
        if (parsed && parsed.message) msg = parsed.message;
      } catch (e) {}
      throw new Error(msg);
    }
    if (ctx.item?.rel_path !== item.rel_path) return;
    ctx.truncated = response.headers.get("x-preview-truncated") === "1";
    ctx.originalText = text;
    renderTextContent(body, text);
    if (!ctx.truncated && !NB.read_only) {
      $("#previewEdit")?.classList.remove("hidden");
    }
  } catch (err) {
    if (ctx.item?.rel_path !== item.rel_path) return;
    body.innerHTML = "";
    body.appendChild(el("div", "preview-placeholder", err.message || "无法预览该文件"));
  }
}

function stopPreviewMedia() {
  const body = $("#previewBody");
  if (!body) return;
  ctx.editing = false;
  ctx.dirty = false;
  ctx.item = null;
  $$("audio, video", body).forEach((node) => {
    try { node.pause(); } catch (e) {}
    node.removeAttribute("src");
    try { node.load(); } catch (e) {}
  });
  $$("iframe", body).forEach((node) => node.removeAttribute("src"));
}

function resetImgTransform() {
  ctx.imgScale = 1;
  ctx.imgRotate = 0;
  ctx.imgX = 0;
  ctx.imgY = 0;
  applyImgTransform();
}

function applyImgTransform() {
  const img = $("#previewBody img");
  if (img) {
    img.style.transform = `translate(${ctx.imgX}px, ${ctx.imgY}px) scale(${ctx.imgScale.toFixed(2)}) rotate(${ctx.imgRotate}deg)`;
  }
  const resetBtn = $("#previewZoomReset");
  if (resetBtn) resetBtn.textContent = Math.round(ctx.imgScale * 100) + "%";
}

function adjustImgZoom(delta) {
  ctx.imgScale = Math.min(4, Math.max(0.25, Math.round((ctx.imgScale + delta) * 100) / 100));
  applyImgTransform();
}

export function initPreviewCleanup() {
  const modal = $("#previewModal");
  setModalCloseGuard("previewModal", async () => {
    if (ctx.editing && ctx.dirty) {
      const choice = await confirmDialog({
        title: "放弃修改",
        message: "当前文本有未保存的修改，确定关闭并放弃吗？",
        okText: "放弃修改",
      });
      if (choice !== "ok") return false;
      ctx.editing = false;
      ctx.dirty = false;
    }
    return true;
  });
  new MutationObserver(() => {
    if (!modal.classList.contains("open")) {
      stopPreviewMedia();
      $("#previewBody")?.classList.remove("is-image");
    }
  }).observe(modal, { attributes: true, attributeFilter: ["class"] });

  $("#previewPrev")?.addEventListener("click", () => stepGallery(-1));
  $("#previewNext")?.addEventListener("click", () => stepGallery(1));
  $("#previewZoomIn")?.addEventListener("click", () => adjustImgZoom(0.25));
  $("#previewZoomOut")?.addEventListener("click", () => adjustImgZoom(-0.25));
  $("#previewZoomReset")?.addEventListener("click", resetImgTransform);
  $("#previewRotate")?.addEventListener("click", () => {
    ctx.imgRotate = (ctx.imgRotate + 90) % 360;
    applyImgTransform();
  });
  $("#previewBody")?.addEventListener("wheel", (event) => {
    if (!$("#previewBody img")) return;
    event.preventDefault();
    adjustImgZoom(event.deltaY < 0 ? 0.15 : -0.15);
  }, { passive: false });
  $("#previewCopyLink")?.addEventListener("click", async () => {
    if (!ctx.item) return;
    const fullUrl = location.origin + downloadUrl(ctx.item.rel_path);
    if (await copyText(fullUrl)) toast("下载链接已复制", "success");
    else toast("复制失败，请手动复制");
  });
  $("#previewMdRaw")?.addEventListener("click", () => {
    if (!ctx.item || ctx.editing) return;
    ctx.mdRaw = !ctx.mdRaw;
    renderTextContent($("#previewBody"), ctx.originalText);
  });
  $("#previewEdit")?.addEventListener("click", enterTextEdit);
  $("#previewCancelEdit")?.addEventListener("click", cancelTextEdit);
  $("#previewSave")?.addEventListener("click", saveTextEdit);
  $("#previewExtract")?.addEventListener("click", () => {
    const item = ctx.item;
    const handler = ctx.onExtract;
    if (!item || !handler) return;
    closeModal("previewModal");
    handler(item);
  });

  document.addEventListener("keydown", (event) => {
    if (!modal.classList.contains("open")) return;
    if (ctx.editing) {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopImmediatePropagation();
        cancelTextEdit();
        return;
      }
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "s") {
        event.preventDefault();
        saveTextEdit();
      }
      return;
    }
    if (event.key === "ArrowLeft") stepGallery(-1);
    else if (event.key === "ArrowRight") stepGallery(1);
  }, true);

  // 移动端图片左右滑动手势切换（避免竖向滚动误触发）
  let touchX = 0;
  let touchY = 0;
  const body = $("#previewBody");
  body?.addEventListener("touchstart", (event) => {
    if (event.touches.length === 1) {
      touchX = event.touches[0].clientX;
      touchY = event.touches[0].clientY;
    }
  }, { passive: true });
  body?.addEventListener("touchend", (event) => {
    if (ctx.editing || ctx.imgScale > 1.01 || ctx.gallery.length <= 1 || !event.changedTouches.length) return;
    const dx = event.changedTouches[0].clientX - touchX;
    const dy = event.changedTouches[0].clientY - touchY;
    if (Math.abs(dx) > 48 && Math.abs(dx) > Math.abs(dy) * 1.5) stepGallery(dx < 0 ? 1 : -1);
  }, { passive: true });
}
