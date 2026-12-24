import {
  NB, $, api, copyText, el, openModal, toast,
} from "./core.js";

function extractUrl(text) {
  const match = String(text || "").match(/https?:\/\/[^\s<>"'）】》]+/i);
  return match ? match[0] : null;
}

async function loadNotes({ silent = false } = {}) {
  const list = $("#notesList");
  if (!list) return;
  if (!silent && !list.children.length) {
    list.innerHTML = '<div class="tree-empty">加载中…</div>';
  }
  try {
    const data = await api("/api/notes");
    renderNotes(data.items || []);
  } catch (err) {
    if (!silent) {
      list.innerHTML = "";
      list.appendChild(el("div", "tree-empty", err.message || "读取失败"));
    }
  }
}

function renderNotes(items) {
  const list = $("#notesList");
  list.innerHTML = "";
  if (!items.length) {
    list.appendChild(el("div", "tree-empty", "暂无互传文本，可在上方粘贴文字或链接发送"));
    return;
  }
  const readOnly = !!NB.read_only;
  for (const item of items) {
    const card = el("div", "note-card");
    const content = el("pre", "note-text", item.text);
    const foot = el("div", "note-foot");
    foot.appendChild(el("span", "muted", `${item.time} · ${item.ip}`));
    const actions = el("div", "note-actions");
    const url = extractUrl(item.text);
    if (url) {
      const link = el("a", "btn btn-secondary btn-sm", "打开链接");
      link.href = url;
      link.target = "_blank";
      link.rel = "noopener noreferrer";
      actions.appendChild(link);
    }
    const copyBtn = el("button", "btn btn-secondary btn-sm", "复制");
    copyBtn.type = "button";
    copyBtn.addEventListener("click", async () => {
      if (await copyText(item.text)) toast("已复制到剪贴板", "success");
      else toast("复制失败，请手动选择");
    });
    actions.appendChild(copyBtn);
    if (!readOnly) {
      const delBtn = el("button", "btn btn-ghost btn-sm", "删除");
      delBtn.type = "button";
      delBtn.addEventListener("click", async () => {
        try {
          await api("/api/notes/delete", { method: "POST", body: { id: item.id } });
          loadNotes({ silent: true });
        } catch (err) {
          toast(err.message);
        }
      });
      actions.appendChild(delBtn);
    }
    foot.appendChild(actions);
    card.append(content, foot);
    list.appendChild(card);
  }
}

async function submitNote() {
  const input = $("#noteInput");
  const text = (input.value || "").trim();
  if (!text) {
    toast("请输入要发送的文本", "warning");
    return;
  }
  const btn = $("#btnSendNote");
  btn.disabled = true;
  try {
    await api("/api/notes", { method: "POST", body: { text } });
    input.value = "";
    toast("已发送", "success");
    loadNotes({ silent: true });
  } catch (err) {
    toast(err.message);
  } finally {
    btn.disabled = false;
  }
}

export function initNotes() {
  const btn = $("#btnNotes");
  if (!btn) return;
  const syncReadOnly = () => {
    $("#notesForm")?.classList.toggle("hidden", !!NB.read_only);
  };
  syncReadOnly();
  window.addEventListener("nb:readonly-change", () => {
    syncReadOnly();
    if ($("#notesModal")?.classList.contains("open")) loadNotes({ silent: true });
  });
  btn.addEventListener("click", () => {
    syncReadOnly();
    openModal("notesModal");
    loadNotes();
  });
  $("#btnRefreshNotes")?.addEventListener("click", loadNotes);
  $("#btnSendNote")?.addEventListener("click", submitNote);
  $("#noteInput")?.addEventListener("keydown", (event) => {
    if ((event.ctrlKey || event.metaKey) && event.key === "Enter") {
      event.preventDefault();
      submitNote();
    }
  });
}
