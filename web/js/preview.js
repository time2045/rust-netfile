import {
  NB, $, $$, api, closeModal, el, extensionOf, formatSize, openModal, rootUrl, showLockScreen,
  toast,
} from "./core.js";

const IMAGE_EXTS = ["jpg", "jpeg", "png", "gif", "webp", "bmp", "avif", "ico"];
const VIDEO_EXTS = ["mp4", "webm", "ogv", "mov", "m4v"];
const AUDIO_EXTS = ["mp3", "wav", "ogg", "m4a", "flac", "aac"];
const TEXT_EXTS = [
  "txt", "md", "log", "json", "xml", "csv", "yml", "yaml", "toml", "ini", "conf", "cfg",
  "rs", "go", "py", "js", "ts", "css", "html", "htm", "sh", "bat", "ps1", "sql",
  "c", "cpp", "h", "java", "php", "vue",
];

const ctx = {
  item: null,
  gallery: [],
  galleryIndex: -1,
  editing: false,
  originalText: "",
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
  $("#previewNav")?.classList.add("hidden");
  $("#previewOpenTab")?.classList.add("hidden");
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
  const body = $("#previewBody");
  body.innerHTML = "";
  const area = el("textarea", "preview-editor");
  area.id = "previewEditor";
  area.value = ctx.originalText;
  area.spellcheck = false;
  body.appendChild(area);
  $("#previewEdit").classList.add("hidden");
  $("#previewSave").classList.remove("hidden");
  $("#previewCancelEdit").classList.remove("hidden");
  area.focus();
}

function exitTextEdit(text) {
  ctx.editing = false;
  const body = $("#previewBody");
  body.innerHTML = "";
  body.appendChild(el("pre", "", text));
  $("#previewSave").classList.add("hidden");
  $("#previewCancelEdit").classList.add("hidden");
  if (!NB.read_only) $("#previewEdit").classList.remove("hidden");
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
  openModal("previewModal");

  if (IMAGE_EXTS.includes(ext)) {
    const img = el("img");
    img.src = inlineUrl(item.rel_path);
    img.alt = item.name;
    body.appendChild(img);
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
          row.append(
            el("span", "zip-name", (entry.is_dir ? "📁 " : "📄 ") + entry.name),
            el("span", "zip-size", entry.is_dir ? "目录" : formatSize(entry.size)),
          );
          wrap.appendChild(row);
        }
      }
      body.appendChild(wrap);
      if (!NB.read_only && ctx.onExtract) {
        $("#previewExtract")?.classList.remove("hidden");
      }
    } catch (err) {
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
    const truncated = response.headers.get("x-preview-truncated") === "1";
    ctx.originalText = text;
    body.innerHTML = "";
    body.appendChild(el("pre", "", text));
    if (truncated) {
      body.appendChild(el("p", "preview-note", "文件超过 512 KB，仅预览前 512 KB（大文件不支持在线编辑）"));
    } else if (!NB.read_only) {
      $("#previewEdit")?.classList.remove("hidden");
    }
  } catch (err) {
    body.innerHTML = "";
    body.appendChild(el("div", "preview-placeholder", err.message || "无法预览该文件"));
  }
}

function stopPreviewMedia() {
  const body = $("#previewBody");
  if (!body) return;
  ctx.editing = false;
  $$("audio, video", body).forEach((node) => {
    try { node.pause(); } catch (e) {}
    node.removeAttribute("src");
  });
  $$("iframe", body).forEach((node) => node.removeAttribute("src"));
}

export function initPreviewCleanup() {
  const modal = $("#previewModal");
  new MutationObserver(() => {
    if (!modal.classList.contains("open")) stopPreviewMedia();
  }).observe(modal, { attributes: true, attributeFilter: ["class"] });

  $("#previewPrev")?.addEventListener("click", () => stepGallery(-1));
  $("#previewNext")?.addEventListener("click", () => stepGallery(1));
  $("#previewEdit")?.addEventListener("click", enterTextEdit);
  $("#previewCancelEdit")?.addEventListener("click", () => exitTextEdit(ctx.originalText));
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
        exitTextEdit(ctx.originalText);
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

  // 移动端图片左右滑动手势切换
  let touchX = 0;
  const body = $("#previewBody");
  body?.addEventListener("touchstart", (event) => {
    if (event.touches.length === 1) touchX = event.touches[0].clientX;
  }, { passive: true });
  body?.addEventListener("touchend", (event) => {
    if (ctx.editing || ctx.gallery.length <= 1 || !event.changedTouches.length) return;
    const dx = event.changedTouches[0].clientX - touchX;
    if (Math.abs(dx) > 48) stepGallery(dx < 0 ? 1 : -1);
  }, { passive: true });
}
