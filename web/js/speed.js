import {
  NB, $, $$, copyText, formatSize, hideLockScreen, openModal, ping, readCookie, rootUrl,
  showLockScreen, toast,
} from "./core.js";

const UNIT_KEY = "nb_speed_unit";
const DOWN_CHUNK_BYTES = 32 * 1024 * 1024;
const UP_CHUNK_BYTES = 8 * 1024 * 1024;
const PHASE_SECONDS = 4;

export function initSpeedTest() {
  const chip = $("#netChip");
  const dot = $("#netDot");
  const text = $("#netText");
  const modal = $("#speedModal");

  let speedRunning = false;
  let chipRunning = false;
  let abortRun = null;
  let unit = localStorage.getItem(UNIT_KEY) === "mbps" ? "mbps" : "mbs";
  let threads = 3;
  let clientIp = "—";
  let lastResult = null;
  const history = [];

  // 采样曲线（单位：bytes/sec）
  let downSeries = [];
  let upSeries = [];

  const level = (ms) => {
    if (ms <= 30) return ["ok", "局域网级连接"];
    if (ms <= 80) return ["ok", "连接良好"];
    if (ms <= 200) return ["mid", "网络一般"];
    return ["bad", "弱网状态"];
  };

  function toUnitValue(bps) {
    if (!Number.isFinite(bps) || bps <= 0) return 0;
    return unit === "mbps" ? (bps * 8) / 1e6 : bps / (1024 * 1024);
  }

  function unitLabel() {
    return unit === "mbps" ? "Mbps" : "MB/s";
  }

  function fmtRate(bps) {
    const val = toUnitValue(bps);
    if (val >= 1000) return val.toFixed(0) + " " + unitLabel();
    return val.toFixed(1) + " " + unitLabel();
  }

  function fmtLiveNum(bps) {
    const val = toUnitValue(bps);
    return val >= 1000 ? val.toFixed(0) : val.toFixed(1);
  }

  function setLive(bps, stageText, stageClass = "") {
    $("#speedLiveVal").textContent = fmtLiveNum(bps);
    $("#speedLiveUnit").textContent = unitLabel();
    const st = $("#speedStage");
    if (stageText !== undefined) {
      st.textContent = stageText;
      st.className = "speed-stage" + (stageClass ? " " + stageClass : "");
    }
  }

  function setActiveCard(id) {
    ["cardPing", "cardDown", "cardUp"].forEach((k) => {
      $("#" + k)?.classList.toggle("active", k === id);
    });
  }

  function drawChart() {
    const canvas = $("#speedCanvas");
    if (!canvas) return;
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const width = canvas.clientWidth || 480;
    const height = canvas.clientHeight || 124;
    if (canvas.width !== Math.round(width * dpr) || canvas.height !== Math.round(height * dpr)) {
      canvas.width = Math.round(width * dpr);
      canvas.height = Math.round(height * dpr);
    }
    const ctx = canvas.getContext("2d");
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, width, height);

    const styles = getComputedStyle(document.documentElement);
    const gridColor = styles.getPropertyValue("--border").trim() || "#e2e8f0";
    const textColor = styles.getPropertyValue("--text-2").trim() || "#64748b";
    const padL = 8, padR = 8, padT = 22, padB = 10;
    const plotW = Math.max(10, width - padL - padR);
    const plotH = Math.max(10, height - padT - padB);

    const allVals = [...downSeries, ...upSeries].map(toUnitValue);
    const rawMax = allVals.length ? Math.max(...allVals) : 0;
    const niceMax = rawMax > 0 ? Math.ceil(rawMax * 1.18 * 10) / 10 : (unit === "mbps" ? 100 : 10);

    // 参考线
    ctx.strokeStyle = gridColor;
    ctx.lineWidth = 1;
    ctx.setLineDash([3, 3]);
    for (let i = 0; i <= 2; i++) {
      const y = padT + (plotH * i) / 2;
      ctx.beginPath();
      ctx.moveTo(padL, y);
      ctx.lineTo(width - padR, y);
      ctx.stroke();
    }
    ctx.setLineDash([]);

    // 纵轴峰值刻度
    ctx.fillStyle = textColor;
    ctx.font = "11px Consolas, monospace";
    ctx.textBaseline = "top";
    ctx.fillText(
      (niceMax >= 100 ? niceMax.toFixed(0) : niceMax.toFixed(1)) + " " + unitLabel(),
      padL,
      4,
    );

    const plotLine = (series, stroke, fill) => {
      if (series.length < 2) return;
      const maxPoints = Math.max(20, series.length);
      ctx.beginPath();
      series.forEach((bps, idx) => {
        const x = padL + (idx / (maxPoints - 1)) * plotW;
        const ratio = Math.min(1, toUnitValue(bps) / niceMax);
        const y = padT + plotH - ratio * plotH;
        if (idx === 0) ctx.moveTo(x, y);
        else ctx.lineTo(x, y);
      });
      ctx.strokeStyle = stroke;
      ctx.lineWidth = 2;
      ctx.lineJoin = "round";
      ctx.stroke();

      const lastX = padL + ((series.length - 1) / (maxPoints - 1)) * plotW;
      ctx.lineTo(lastX, padT + plotH);
      ctx.lineTo(padL, padT + plotH);
      ctx.closePath();
      ctx.fillStyle = fill;
      ctx.fill();
    };

    plotLine(downSeries, "#2563eb", "rgba(37, 99, 235, 0.12)");
    plotLine(upSeries, "#0d9488", "rgba(13, 148, 136, 0.12)");
  }

  function renderResults() {
    $("#speedLiveUnit").textContent = unitLabel();
    if (lastResult) {
      const r = lastResult;
      if (r.ping) {
        $("#speedPing").textContent = r.ping.avg + " ms";
        $("#speedPingSub").textContent = `抖动 ±${r.ping.jitter} ms · ${r.ping.min}~${r.ping.max} ms`;
      }
      if (r.down) {
        $("#speedDown").textContent = r.down.bytes > 0 ? fmtRate(r.down.bps) : "失败";
        $("#speedDownSub").textContent = r.down.bytes > 0
          ? `峰值 ${fmtRate(r.down.peak)} · ${formatSize(r.down.bytes)}`
          : "下载中断";
      }
      if (r.up) {
        $("#speedUp").textContent = r.up.bytes > 0 ? fmtRate(r.up.bps) : "失败";
        $("#speedUpSub").textContent = r.up.bytes > 0
          ? `峰值 ${fmtRate(r.up.peak)} · ${formatSize(r.up.bytes)}`
          : "上传中断";
      }
      if (!speedRunning && r.down && r.down.bytes > 0) {
        $("#speedLiveVal").textContent = fmtLiveNum(r.down.bps);
      }
    }
    renderHistory();
    drawChart();
  }

  function renderHistory() {
    const wrap = $("#speedHistoryWrap");
    const list = $("#speedHistoryList");
    if (!wrap || !list) return;
    wrap.classList.toggle("hidden", history.length === 0);
    list.innerHTML = "";
    for (const item of history) {
      const row = document.createElement("div");
      row.className = "speed-hist-row";
      row.innerHTML = `
        <span>${item.time}</span>
        <span>${item.threads > 1 ? item.threads + "线程" : "单线程"}</span>
        <span class="sh-ping">${item.ping.avg} ms</span>
        <span>↓ <b>${item.down.bytes > 0 ? fmtRate(item.down.bps) : "—"}</b></span>
        <span>↑ <b>${item.up.bytes > 0 ? fmtRate(item.up.bps) : "—"}</b></span>
      `;
      list.appendChild(row);
    }
  }

  function updateConnInfo(data) {
    if (data && data.client_ip) clientIp = data.client_ip;
    const ipEl = $("#speedClientIp");
    const hostEl = $("#speedServerHost");
    if (ipEl) ipEl.textContent = clientIp;
    if (hostEl) hostEl.textContent = location.host || "本机";
  }

  async function measurePing(n = 8, signal) {
    const values = [];
    let lastData = null;
    for (let i = 0; i < n; i++) {
      if (signal && signal.aborted) throw new Error("aborted");
      const started = performance.now();
      lastData = await ping();
      values.push(Math.max(1, Math.round(performance.now() - started)));
    }
    const min = Math.min(...values);
    const max = Math.max(...values);
    const avg = Math.round(values.reduce((a, b) => a + b, 0) / values.length);
    const jitter = Math.round(max - min);
    return { avg, min, max, jitter, data: lastData };
  }

  let notifiedReadOnlyChange = false;
  async function refreshChip() {
    if (chipRunning || speedRunning) return;
    chipRunning = true;
    try {
      const { avg, data } = await measurePing(3);
      updateConnInfo(data);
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

  function stopSpeedTest() {
    if (abortRun) {
      abortRun.abort();
      abortRun = null;
    }
  }

  async function measureDown(seconds, concurrency, signal) {
    const started = performance.now();
    const deadline = started + seconds * 1000;
    let totalBytes = 0;
    let lastSampleBytes = 0;
    let lastSampleTime = started;
    let peak = 0;
    downSeries = [];

    const sampler = setInterval(() => {
      const now = performance.now();
      const dt = (now - lastSampleTime) / 1000;
      if (dt >= 0.08) {
        const instBps = (totalBytes - lastSampleBytes) / dt;
        lastSampleBytes = totalBytes;
        lastSampleTime = now;
        if (instBps > peak) peak = instBps;
        downSeries.push(instBps);
        const avgBps = totalBytes / Math.max(0.1, (now - started) / 1000);
        setLive(instBps, `正在测下载（${concurrency} 线程）…`, "is-down");
        $("#speedDown").textContent = fmtRate(avgBps);
        $("#speedDownSub").textContent = `峰值 ${fmtRate(peak)} · ${formatSize(totalBytes)}`;
        const pct = Math.min(50, ((now - started) / (seconds * 1000)) * 50);
        $("#speedBar").style.width = pct.toFixed(1) + "%";
        drawChart();
      }
    }, 150);

    const worker = async (idx) => {
      let seq = 0;
      while (!signal.aborted && performance.now() < deadline) {
        const localCtrl = new AbortController();
        const onAbort = () => localCtrl.abort();
        signal.addEventListener("abort", onAbort, { once: true });
        const remain = Math.max(100, deadline - performance.now());
        const t = setTimeout(() => localCtrl.abort(), remain);
        try {
          const url = rootUrl(`/api/speed/down?bytes=${DOWN_CHUNK_BYTES}&w=${idx}&n=${seq++}`);
          const resp = await fetch(url, {
            signal: localCtrl.signal, cache: "no-store", credentials: "same-origin",
          });
          if (!resp.ok || !resp.body) break;
          const reader = resp.body.getReader();
          while (!signal.aborted && performance.now() < deadline) {
            const { done, value } = await reader.read();
            if (done) break;
            totalBytes += value.byteLength;
          }
          try { await reader.cancel(); } catch (e) {}
        } catch (e) {
          break;
        } finally {
          clearTimeout(t);
          signal.removeEventListener("abort", onAbort);
        }
      }
    };

    try {
      await Promise.all(Array.from({ length: concurrency }, (_, i) => worker(i)));
    } finally {
      clearInterval(sampler);
    }
    const elapsed = Math.max(0.1, (performance.now() - started) / 1000);
    const bps = totalBytes / elapsed;
    if (bps > peak) peak = bps;
    return { bytes: totalBytes, bps, peak, mbps: (bps * 8) / 1e6 };
  }

  async function measureUp(seconds, concurrency, signal) {
    const started = performance.now();
    const deadline = started + seconds * 1000;
    const blob = new Blob([new Uint8Array(UP_CHUNK_BYTES)]);
    const inflight = new Map();
    let completedBytes = 0;
    let lastSampleBytes = 0;
    let lastSampleTime = started;
    let peak = 0;
    upSeries = [];

    const currentTotal = () => {
      let sum = completedBytes;
      for (const v of inflight.values()) sum += v;
      return sum;
    };

    const sampler = setInterval(() => {
      const now = performance.now();
      const dt = (now - lastSampleTime) / 1000;
      if (dt >= 0.08) {
        const cur = currentTotal();
        const instBps = Math.max(0, (cur - lastSampleBytes) / dt);
        lastSampleBytes = cur;
        lastSampleTime = now;
        if (instBps > peak) peak = instBps;
        upSeries.push(instBps);
        const avgBps = cur / Math.max(0.1, (now - started) / 1000);
        setLive(instBps, `正在测上传（${concurrency} 线程）…`, "is-up");
        $("#speedUp").textContent = fmtRate(avgBps);
        $("#speedUpSub").textContent = `峰值 ${fmtRate(peak)} · ${formatSize(cur)}`;
        const pct = Math.min(100, 50 + ((now - started) / (seconds * 1000)) * 50);
        $("#speedBar").style.width = pct.toFixed(1) + "%";
        drawChart();
      }
    }, 150);

    const worker = async (idx) => {
      while (!signal.aborted && performance.now() < deadline) {
        const remain = Math.max(300, deadline - performance.now());
        const ok = await new Promise((resolve) => {
          const xhr = new XMLHttpRequest();
          let finished = false;
          const finish = (val, loaded) => {
            if (finished) return;
            finished = true;
            clearTimeout(timer);
            signal.removeEventListener("abort", onAbort);
            inflight.delete(idx);
            if (loaded > 0) completedBytes += loaded;
            resolve(val);
          };
          let lastLoaded = 0;
          const onAbort = () => { try { xhr.abort(); } catch (e) {} finish(false, lastLoaded); };
          signal.addEventListener("abort", onAbort, { once: true });
          const timer = setTimeout(() => { try { xhr.abort(); } catch (e) {} finish(false, lastLoaded); }, remain);
          xhr.upload.onprogress = (ev) => {
            lastLoaded = ev.loaded;
            inflight.set(idx, ev.loaded);
          };
          xhr.onload = () => finish(xhr.status === 200, xhr.status === 200 ? blob.size : lastLoaded);
          xhr.onerror = () => finish(false, lastLoaded);
          xhr.onabort = () => finish(false, lastLoaded);
          xhr.open("POST", rootUrl("/api/speed/up"));
          xhr.setRequestHeader("X-CSRF-Token", readCookie("netfile_csrf") || "");
          xhr.send(blob);
        });
        if (!ok) break;
      }
    };

    try {
      await Promise.all(Array.from({ length: concurrency }, (_, i) => worker(i)));
    } finally {
      clearInterval(sampler);
    }
    const totalBytes = currentTotal();
    const elapsed = Math.max(0.1, (performance.now() - started) / 1000);
    const bps = totalBytes / elapsed;
    if (bps > peak) peak = bps;
    return { bytes: totalBytes, bps, peak, mbps: (bps * 8) / 1e6 };
  }

  function syncToggleUI() {
    $$("#speedUnitSwitch button").forEach((b) => b.classList.toggle("active", b.dataset.unit === unit));
    $$("#speedModeSwitch button").forEach((b) => b.classList.toggle("active", Number(b.dataset.threads) === threads));
  }

  $$("#speedUnitSwitch button").forEach((btn) => {
    btn.addEventListener("click", () => {
      unit = btn.dataset.unit === "mbps" ? "mbps" : "mbs";
      localStorage.setItem(UNIT_KEY, unit);
      syncToggleUI();
      renderResults();
    });
  });

  $$("#speedModeSwitch button").forEach((btn) => {
    btn.addEventListener("click", () => {
      if (speedRunning) return;
      threads = Number(btn.dataset.threads) === 1 ? 1 : 3;
      syncToggleUI();
    });
  });

  chip.addEventListener("click", () => {
    openModal("speedModal");
    syncToggleUI();
    updateConnInfo();
    if (!speedRunning && !lastResult) {
      setLive(0, "准备就绪");
      $("#speedPing").textContent = "—";
      $("#speedDown").textContent = "—";
      $("#speedUp").textContent = "—";
      $("#speedPingSub").textContent = "等待测量";
      $("#speedDownSub").textContent = "等待测量";
      $("#speedUpSub").textContent = "等待测量";
      $("#speedVerdict").textContent = "";
      $("#speedBar").style.width = "0%";
    }
    requestAnimationFrame(drawChart);
    ping().then(updateConnInfo).catch(() => {});
  });

  // 关闭测速弹窗时自动停止正在运行的测速
  if (modal) {
    const observer = new MutationObserver(() => {
      if (!modal.classList.contains("open") && speedRunning) {
        stopSpeedTest();
      }
    });
    observer.observe(modal, { attributes: true, attributeFilter: ["class"] });
  }

  $("#btnCopySpeed")?.addEventListener("click", async () => {
    if (!lastResult) return;
    const r = lastResult;
    const lines = [
      `NetFile 局域网测速报告（${r.time}）`,
      `本机 IP：${clientIp} → 服务端：${location.host}`,
      `测试模式：${r.threads > 1 ? r.threads + " 线程并发" : "单线程"}`,
      `延迟：${r.ping.avg} ms（抖动 ±${r.ping.jitter} ms，范围 ${r.ping.min}~${r.ping.max} ms）`,
      `下载：平均 ${fmtRate(r.down.bps)}（峰值 ${fmtRate(r.down.peak)}，共 ${formatSize(r.down.bytes)}）`,
      `上传：平均 ${fmtRate(r.up.bps)}（峰值 ${fmtRate(r.up.peak)}，共 ${formatSize(r.up.bytes)}）`,
    ];
    if (await copyText(lines.join("\n"))) toast("测速报告已复制", "success");
    else toast("复制失败");
  });

  $("#btnRunSpeed").addEventListener("click", async () => {
    if (speedRunning) {
      stopSpeedTest();
      return;
    }
    speedRunning = true;
    abortRun = new AbortController();
    const signal = abortRun.signal;
    const button = $("#btnRunSpeed");
    const runThreads = threads;
    button.classList.add("btn-danger");
    button.innerHTML = "<span>停止测速</span>";
    $("#btnCopySpeed")?.classList.add("hidden");
    $("#speedVerdict").textContent = "";
    $("#speedBar").style.width = "0%";
    downSeries = [];
    upSeries = [];
    drawChart();

    try {
      setActiveCard("cardPing");
      setLive(0, "正在测量延迟与抖动…");
      $("#speedPing").textContent = "…";
      $("#speedPingSub").textContent = "8 次采样中";
      $("#speedDown").textContent = "—";
      $("#speedDownSub").textContent = "等待测量";
      $("#speedUp").textContent = "—";
      $("#speedUpSub").textContent = "等待测量";

      const pingResult = await measurePing(8, signal);
      updateConnInfo(pingResult.data);
      $("#speedPing").textContent = pingResult.avg + " ms";
      $("#speedPingSub").textContent = `抖动 ±${pingResult.jitter} ms · ${pingResult.min}~${pingResult.max} ms`;

      setActiveCard("cardDown");
      const down = await measureDown(PHASE_SECONDS, runThreads, signal);
      if (signal.aborted) throw new Error("aborted");

      setActiveCard("cardUp");
      const up = await measureUp(PHASE_SECONDS, runThreads, signal);
      if (signal.aborted) throw new Error("aborted");

      const now = new Date();
      const pad = (v) => String(v).padStart(2, "0");
      const timeStr = `${pad(now.getHours())}:${pad(now.getMinutes())}:${pad(now.getSeconds())}`;
      lastResult = { time: timeStr, threads: runThreads, ping: pingResult, down, up };
      history.unshift(lastResult);
      if (history.length > 3) history.pop();

      $("#speedBar").style.width = "100%";
      setActiveCard("");
      setLive(down.bps, "测速完成");
      renderResults();
      $("#btnCopySpeed")?.classList.remove("hidden");

      let verdict;
      if (down.bytes > 0) {
        if (down.mbps >= 500) verdict = "局域网高速链路，大文件传输无压力";
        else if (down.mbps >= 80) verdict = "连接速度良好，适合日常大文件互传";
        else if (down.mbps >= 20) verdict = "连接速度一般，建议优先使用 5GHz Wi-Fi 或有线网";
        else verdict = "当前带宽偏低，大文件传输可能较慢";
      } else {
        verdict = level(pingResult.avg)[1];
      }
      $("#speedVerdict").textContent = verdict;
    } catch (err) {
      setActiveCard("");
      if (signal.aborted) {
        setLive(0, "已停止");
        $("#speedVerdict").textContent = "测速已手动中止";
      } else {
        setLive(0, "测速中断");
        $("#speedVerdict").textContent = "测速失败，请检查网络连接";
      }
    } finally {
      speedRunning = false;
      abortRun = null;
      button.classList.remove("btn-danger");
      button.innerHTML = `<svg class="icon"><use href="#i-speed"/></svg><span>重新测速</span>`;
    }
  });

  syncToggleUI();
  refreshChip();
  setInterval(() => {
    if (document.visibilityState === "visible") refreshChip();
  }, 30000);
}
