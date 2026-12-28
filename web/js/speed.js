import {
  NB, $, formatSize, formatSpeed, hideLockScreen, openModal, ping, readCookie, rootUrl,
  showLockScreen, toast,
} from "./core.js";

export function initSpeedTest() {
  const chip = $("#netChip");
  const dot = $("#netDot");
  const text = $("#netText");
  let speedRunning = false;
  let chipRunning = false;

  const level = (ms) => {
    if (ms <= 30) return ["ok", "局域网级连接"];
    if (ms <= 80) return ["ok", "连接良好"];
    if (ms <= 200) return ["mid", "网络一般"];
    return ["bad", "弱网状态"];
  };

  async function measurePing(n = 4) {
    const values = [];
    let lastData = null;
    for (let i = 0; i < n; i++) {
      const started = performance.now();
      lastData = await ping();
      values.push(performance.now() - started);
    }
    const avg = Math.round(values.reduce((a, b) => a + b, 0) / values.length);
    const jitter = Math.round(Math.max(...values) - Math.min(...values));
    return { avg, jitter, data: lastData };
  }

  let notifiedReadOnlyChange = false;
  async function refreshChip() {
    if (chipRunning || speedRunning) return;
    chipRunning = true;
    try {
      const { avg, data } = await measurePing(3);
      const [cls, label] = level(avg);
      dot.className = "net-dot " + cls;
      text.textContent = avg + " ms";
      chip.title = label + " · 点击打开网络测速";
      if (data && data.locked) {
        showLockScreen();
      } else if (data && data.locked === false) {
        hideLockScreen();
      }
      if (data && typeof data.read_only === "boolean" && data.read_only !== !!NB.read_only) {
        NB.read_only = data.read_only;
        $("#roBadge")?.classList.toggle("hidden", !data.read_only);
        document.body.classList.toggle("is-readonly", data.read_only);
        window.dispatchEvent(new CustomEvent("nb:readonly-change", { detail: { readOnly: data.read_only } }));
        if (!notifiedReadOnlyChange) {
          notifiedReadOnlyChange = true;
          toast(data.read_only ? "服务已切换为只读模式，已更新界面权限" : "服务已恢复读写模式", "info", 4200);
        }
      }
    } catch (e) {
      dot.className = "net-dot bad";
      text.textContent = "离线";
    } finally {
      chipRunning = false;
    }
  }

  chip.addEventListener("click", () => {
    openModal("speedModal");
    $("#speedPing").textContent = "—";
    $("#speedDown").textContent = "—";
    $("#speedUp").textContent = "—";
    $("#speedPingSub").textContent = "";
    $("#speedDownSub").textContent = "";
    $("#speedUpSub").textContent = "";
    $("#speedVerdict").textContent = "";
    $("#speedBar").style.width = "0%";
  });

  async function measureDown(seconds = 5) {
    const started = performance.now();
    let bytes = 0;
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), (seconds + 3) * 1000);
    try {
      const response = await fetch(rootUrl("/api/speed/down?bytes=" + 64 * 1024 * 1024), {
        signal: controller.signal, cache: "no-store", credentials: "same-origin",
      });
      const reader = response.body.getReader();
      while (true) {
        const { done, value } = await reader.read();
        if (done) break;
        bytes += value.byteLength;
        const elapsed = performance.now() - started;
        if (elapsed > 200) {
          $("#speedDown").textContent = ((bytes * 8 / (elapsed / 1000)) / 1e6).toFixed(1) + " Mbps";
          $("#speedBar").style.width = Math.min(50, elapsed / (seconds * 1000) * 50) + "%";
        }
        if (elapsed >= seconds * 1000) { try { await reader.cancel(); } catch (e) {} break; }
      }
    } catch (e) {
    } finally {
      clearTimeout(timer);
    }
    const elapsed = Math.max(0.1, (performance.now() - started) / 1000);
    return { bytes, bps: bytes / elapsed, mbps: bytes * 8 / elapsed / 1e6 };
  }

  async function measureUp(seconds = 5) {
    const started = performance.now();
    let sent = 0;
    const blob = new Blob([new Uint8Array(8 * 1024 * 1024)]);
    while (performance.now() - started < seconds * 1000) {
      const remain = seconds * 1000 - (performance.now() - started);
      const ok = await new Promise((resolve) => {
        const xhr = new XMLHttpRequest();
        let finished = false;
        const done = (value) => { if (!finished) { finished = true; resolve(value); } };
        const timer = setTimeout(() => { try { xhr.abort(); } catch (e) {} done(false); }, Math.max(500, remain));
        xhr.upload.onprogress = (event) => {
          const elapsed = performance.now() - started;
          if (elapsed > 200) {
            $("#speedUp").textContent = (((sent + event.loaded) * 8 / (elapsed / 1000)) / 1e6).toFixed(1) + " Mbps";
            $("#speedBar").style.width = Math.min(100, 50 + elapsed / (seconds * 1000) * 50) + "%";
          }
        };
        xhr.onload = () => { clearTimeout(timer); done(xhr.status === 200); };
        xhr.onerror = () => { clearTimeout(timer); done(false); };
        xhr.onabort = () => { clearTimeout(timer); done(false); };
        xhr.open("POST", rootUrl("/api/speed/up"));
        xhr.setRequestHeader("X-CSRF-Token", readCookie("netfile_csrf") || "");
        xhr.send(blob);
      });
      if (ok) sent += blob.size;
      else break;
      if (performance.now() - started >= seconds * 1000) break;
    }
    const elapsed = Math.max(0.1, (performance.now() - started) / 1000);
    return { bytes: sent, bps: sent / elapsed, mbps: sent * 8 / elapsed / 1e6 };
  }

  $("#btnRunSpeed").addEventListener("click", async () => {
    if (speedRunning) return;
    speedRunning = true;
    const button = $("#btnRunSpeed");
    const prevHtml = button.innerHTML;
    button.disabled = true;
    button.textContent = "测速中…";
    $("#speedVerdict").textContent = "";
    $("#speedBar").style.width = "0%";
    try {
      $("#speedPing").textContent = "测量中…";
      const pingResult = await measurePing(5);
      $("#speedPing").textContent = pingResult.avg + " ms";
      $("#speedPingSub").textContent = "抖动 ±" + pingResult.jitter + " ms";
      $("#speedDown").textContent = "…";
      const down = await measureDown();
      if (down.bytes > 0) {
        $("#speedDown").textContent = down.mbps.toFixed(1) + " Mbps";
        $("#speedDownSub").textContent = formatSpeed(down.bps) + " · 共 " + formatSize(down.bytes);
      } else {
        $("#speedDown").textContent = "失败";
      }
      $("#speedUp").textContent = "…";
      const up = await measureUp();
      if (up.bytes > 0) {
        $("#speedUp").textContent = up.mbps.toFixed(1) + " Mbps";
        $("#speedUpSub").textContent = formatSpeed(up.bps) + " · 共 " + formatSize(up.bytes);
      } else {
        $("#speedUp").textContent = "失败";
      }
      $("#speedBar").style.width = "100%";
      let verdict;
      if (down.bytes > 0) {
        if (down.mbps >= 50) verdict = "下载速度很快，适合大文件传输";
        else if (down.mbps >= 10) verdict = "下载速度良好，日常使用流畅";
        else if (down.mbps >= 1) verdict = "下载速度一般，大文件传输可能偏慢";
        else verdict = "下载带宽极低，请检查网络";
      } else {
        verdict = level(pingResult.avg)[1];
      }
      if (up.bytes > 0 && up.mbps < 1) verdict += "；上传带宽极低，建议靠近信号源或检查网络";
      $("#speedVerdict").textContent = verdict;
      refreshChip();
    } catch (err) {
      $("#speedVerdict").textContent = "测速失败：" + (err.message || "网络异常");
    } finally {
      speedRunning = false;
      button.disabled = false;
      button.innerHTML = prevHtml;
    }
  });

  refreshChip();
  setInterval(refreshChip, 30000);
}
