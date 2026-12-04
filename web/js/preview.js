import {
  $, $$, apiText, el, extensionOf, openModal, rootUrl,
} from "./core.js";

const IMAGE_EXTS = ["jpg", "jpeg", "png", "gif", "webp", "bmp", "avif", "ico"];
const VIDEO_EXTS = ["mp4", "webm", "ogv", "mov", "m4v"];
const AUDIO_EXTS = ["mp3", "wav", "ogg", "m4a", "flac", "aac"];
const TEXT_EXTS = [
  "txt", "md", "log", "json", "xml", "csv", "yml", "yaml", "toml", "ini", "conf", "cfg",
  "rs", "go", "py", "js", "ts", "css", "html", "htm", "sh", "bat", "ps1", "sql",
  "c", "cpp", "h", "java", "php", "vue",
];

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
    || TEXT_EXTS.includes(ext);
}

export async function openPreview(item) {
  const ext = extensionOf(item.name);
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
  const loading = el("div", "preview-placeholder", "正在加载文本预览…");
  body.appendChild(loading);
  try {
    const text = await apiText("/api/preview?path=" + encodeURIComponent(item.rel_path));
    body.innerHTML = "";
    body.appendChild(el("pre", "", text));
  } catch (err) {
    body.innerHTML = "";
    body.appendChild(el("div", "preview-placeholder", err.message || "无法预览该文件"));
  }
}

function stopPreviewMedia() {
  const body = $("#previewBody");
  if (!body) return;
  $$("audio, video", body).forEach((node) => {
    try { node.pause(); } catch (e) {}
    node.removeAttribute("src");
  });
}

export function initPreviewCleanup() {
  const modal = $("#previewModal");
  new MutationObserver(() => {
    if (!modal.classList.contains("open")) stopPreviewMedia();
  }).observe(modal, { attributes: true, attributeFilter: ["class"] });
}
