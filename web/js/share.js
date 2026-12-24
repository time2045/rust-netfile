(function () {
  const root = (window.NB_APP && window.NB_APP.root) || "";
  const version = (window.NB_APP && window.NB_APP.version) || "";
  const shareId = location.pathname.replace(/\/+$/, "").split("/").pop() || "";

  const loading = document.getElementById("shareLoading");
  const errorBox = document.getElementById("shareErrorBox");
  const ready = document.getElementById("shareReady");
  const nameEl = document.getElementById("shareName");
  const metaEl = document.getElementById("shareMeta");
  const noteEl = document.getElementById("shareNote");
  const codeForm = document.getElementById("codeForm");
  const codeInput = document.getElementById("codeInput");
  const verifyBtn = document.getElementById("btnVerify");
  const downloadArea = document.getElementById("downloadArea");
  const downloadBtn = document.getElementById("btnDownload");
  const quotaEl = document.getElementById("shareQuota");

  const saved = localStorage.getItem("nb_theme");
  const preferDark = window.matchMedia && window.matchMedia("(prefers-color-scheme: dark)").matches;
  document.documentElement.dataset.theme = saved === "light" || saved === "dark" ? saved : (preferDark ? "dark" : "light");
  document.getElementById("themeToggle").addEventListener("click", () => {
    const next = document.documentElement.dataset.theme === "dark" ? "light" : "dark";
    document.documentElement.dataset.theme = next;
    localStorage.setItem("nb_theme", next);
  });
  if (version) document.getElementById("version").textContent = "NB 文件管理器 v" + version;

  let activeCode = "";

  function showError(msg) {
    errorBox.textContent = msg;
    errorBox.classList.remove("hidden");
  }

  function hideError() {
    errorBox.classList.add("hidden");
  }

  function renderInfo(data) {
    loading.classList.add("hidden");
    ready.classList.remove("hidden");
    nameEl.textContent = data.name || "未知文件";
    document.title = (data.name || "文件分享") + " · NB 文件管理器";
    const parts = [data.is_dir ? "文件夹（打包为 ZIP 下载）" : "文件"];
    if (data.size) parts.push(data.size);
    if (data.mtime) parts.push("更新于 " + data.mtime);
    metaEl.textContent = parts.join(" · ");

    if (data.note) {
      noteEl.textContent = "备注：" + data.note;
      noteEl.classList.remove("hidden");
    } else {
      noteEl.classList.add("hidden");
    }

    if (data.expired) {
      codeForm.classList.add("hidden");
      downloadArea.classList.add("hidden");
      showError("该分享链接已过期。");
      return;
    }
    if (data.exhausted) {
      codeForm.classList.add("hidden");
      downloadArea.classList.add("hidden");
      showError("该分享链接已达到下载次数上限。");
      return;
    }

    if (data.has_code && !data.verified) {
      codeForm.classList.remove("hidden");
      downloadArea.classList.add("hidden");
      codeInput.focus();
      return;
    }

    hideError();
    codeForm.classList.add("hidden");
    downloadArea.classList.remove("hidden");
    const q = new URLSearchParams({ id: shareId });
    if (activeCode) q.set("code", activeCode);
    downloadBtn.href = root + "/api/share/download?" + q.toString();
    downloadBtn.textContent = data.is_dir ? "打包下载 ZIP" : "下载文件";

    const tips = [];
    if (data.expires_time) tips.push("有效期至 " + data.expires_time);
    else tips.push("长期有效");
    if (data.max_downloads) tips.push(`已下载 ${data.downloads} / ${data.max_downloads} 次`);
    else tips.push(`已下载 ${data.downloads} 次`);
    quotaEl.textContent = tips.join(" · ");
  }

  async function loadInfo(code = "") {
    const q = new URLSearchParams({ id: shareId });
    if (code) q.set("code", code);
    const resp = await fetch(root + "/api/share/info?" + q.toString(), { cache: "no-store" });
    let data = {};
    try { data = await resp.json(); } catch (e) {}
    if (!resp.ok || !data.success) {
      throw new Error(data.message || "无法读取分享信息（" + resp.status + "）");
    }
    renderInfo(data);
  }

  codeForm.addEventListener("submit", async (event) => {
    event.preventDefault();
    const code = (codeInput.value || "").trim();
    if (!code) {
      showError("请输入提取码");
      codeInput.focus();
      return;
    }
    hideError();
    verifyBtn.disabled = true;
    verifyBtn.textContent = "验证中…";
    try {
      activeCode = code;
      await loadInfo(code);
    } catch (err) {
      activeCode = "";
      showError(err.message || "提取码验证失败");
      codeInput.select();
    } finally {
      verifyBtn.disabled = false;
      verifyBtn.textContent = "验证并获取下载";
    }
  });

  if (!shareId) {
    loading.classList.add("hidden");
    showError("分享链接无效。");
    return;
  }

  loadInfo().catch((err) => {
    loading.classList.add("hidden");
    showError(err.message || "分享链接不存在或已失效");
  });
})();
