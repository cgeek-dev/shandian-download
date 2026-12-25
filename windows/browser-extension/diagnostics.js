// 只保存固定诊断事件和有界数值，不读取或保存页面地址、文件名、账户、错误原文等。
(() => {
  const STORAGE = "shandianDiagnosticsWorkerV1";
  const PREFIX = "shandianDiagnosticsPopupV1_";
  const SLOTS = 256, LIMIT = 240, TTL = 48 * 60 * 60 * 1000;
  const KEYS = Array.from({ length: SLOTS }, (_, i) => PREFIX + i);
  const workerTypes = new Set(["worker_start", "worker_error", "worker_rejection", "popup_disconnect", "capture_start", "capture_stop", "capture_restore", "capture_update", "capture_error"]);
  const popupTypes = new Set(["start", "dom_ready", "frame_callback", "main_ready", "main_error", "error", "rejection", "media_panel", "first_render", "capture_render", "slow_render", "capture_status", "capture_status_error", "close"]);
  const sampleFields = ["count", "durationMs", "writes", "merged", "failures", "renderCount", "maxRenderMs"];
  const bounded = (value, max = 86400000) => typeof value === "number" && Number.isFinite(value) ? Math.max(0, Math.min(max, Math.round(value))) : undefined;
  const date = (value, now) => Number.isInteger(value) && value <= now && value >= now - TTL ? value : null;
  function details(value) {
    const out = {};
    for (const key of sampleFields) {
      const n = bounded(value?.[key], key === "count" ? 100 : 86400000);
      if (n !== undefined) out[key] = n;
    }
    if (typeof value?.active === "boolean") out.active = value.active;
    return out;
  }
  function workerEntry(value, now) {
    const at = date(value?.at, now);
    return at !== null && workerTypes.has(value?.event) ? { at, event: value.event, ...details(value) } : null;
  }
  function popupEntry(value, now) {
    const at = date(value?.at, now);
    if (at === null || !Array.isArray(value?.steps)) return null;
    const steps = value.steps.slice(0, 20).flatMap(step => {
      const elapsedMs = bounded(step?.elapsedMs);
      return popupTypes.has(step?.event) && elapsedMs !== undefined ? [{ event: step.event, elapsedMs, ...details(step) }] : [];
    });
    return steps.length ? { at, steps } : null;
  }
  function cleanWorkers(value, now) {
    return Array.isArray(value) ? value.slice(-LIMIT).map(entry => workerEntry(entry, now)).filter(Boolean) : [];
  }
  // 弹窗单独写入固定数量的槽，后台没有响应时也能留下启动痕迹。
  // 不与高频侦测状态共用存储键、不等待后台消息、不保存任何页面标识。
  let popup = null, slot = null, popupStarted = 0, renderCount = 0, maxRenderMs = 0;
  function writePopup() {
    if (!popup) return;
    const entry = popupEntry(popup, Date.now());
    if (entry) chrome.storage.local.set({ [slot]: entry }).catch(() => {});
  }
  function popupMark(event, value) {
    if (!popup || !popupTypes.has(event) || popup.steps.length >= 20) return;
    // 每种阶段只记一次，防止异常风暴覆盖正常阶段。
    if (popup.steps.some(step => step.event === event)) return;
    popup.steps.push({ event, elapsedMs: bounded(performance.now() - popupStarted), ...details(value) });
    writePopup();
  }
  function popupRender(count, durationMs, active) {
    if (!popup) return;
    renderCount = Math.min(1000000, renderCount + 1);
    maxRenderMs = Math.max(maxRenderMs, bounded(durationMs) || 0);
    const value = { count, durationMs, active, renderCount, maxRenderMs };
    popupMark("first_render", value);
    if (active) popupMark("capture_render", value);
    if (durationMs >= 100) popupMark("slow_render", value);
  }
  function startPopup() {
    if (popup) return;
    popupStarted = performance.now();
    popup = { at: Date.now(), steps: [] };
    slot = PREFIX + (crypto.getRandomValues(new Uint32Array(1))[0] % SLOTS);
    popupMark("start");
    // 原生弹窗销毁时 pagehide 可能没有完成。通过一次性端口断连补充记录，
    // 不发送页面标识、不发心跳，也不把断连绝对等同于用户关闭。
    try {
      const port = chrome.runtime.connect({ name: "shandian-diagnostics-popup" });
      port.onDisconnect.addListener(() => { void chrome.runtime.lastError; });
    } catch (_) {}
    document.addEventListener("DOMContentLoaded", () => {
      popupMark("dom_ready");
      requestAnimationFrame(() => requestAnimationFrame(() => popupMark("frame_callback")));
    }, { once: true });
    globalThis.addEventListener("error", () => popupMark("error"));
    globalThis.addEventListener("unhandledrejection", () => popupMark("rejection"));
    globalThis.addEventListener("pagehide", () => popupMark("close", { renderCount, maxRenderMs }), { once: true });
  }
  let writes = Promise.resolve(), batch = { writes: 0, merged: 0, failures: 0, durationMs: 0, count: 0 }, lastSample = 0;
  function recordWorker(event, value) {
    const entry = workerEntry({ ...details(value), at: Date.now(), event }, Date.now());
    if (!entry) return;
    writes = writes.catch(() => {}).then(async () => {
      const now = Date.now(), data = await chrome.storage.local.get(STORAGE);
      const events = cleanWorkers(data[STORAGE], now);
      events.push(entry);
      await chrome.storage.local.set({ [STORAGE]: events.slice(-LIMIT) });
    }).catch(() => {});
  }
  function captureMerged() { batch.merged = Math.min(1000000, batch.merged + 1); }
  function sampleCapture(force = false) {
    if (!(batch.writes || batch.merged || batch.failures)) return;
    const now = Date.now();
    if (!force && now - lastSample < 2000) return;
    recordWorker("capture_update", batch);
    lastSample = now;
    batch = { writes: 0, merged: 0, failures: 0, durationMs: 0, count: 0 };
  }
  function captureWrite(count, elapsed, failed) {
    batch.writes++;
    if (failed) batch.failures++;
    batch.count = count;
    batch.durationMs = Math.max(batch.durationMs, bounded(elapsed) || 0);
    sampleCapture();
  }
  async function prune() {
    await writes;
    const now = Date.now(), data = await chrome.storage.local.get([STORAGE, ...KEYS]);
    const expired = KEYS.filter(key => Object.hasOwn(data, key) && !popupEntry(data[key], now));
    if (expired.length) await chrome.storage.local.remove(expired);
    // 后台历史只在后台写入队列里更新，避免与在途日志相互覆盖。
    writes = writes.catch(() => {}).then(async () => {
      const cur = await chrome.storage.local.get(STORAGE);
      const clean = cleanWorkers(cur[STORAGE], Date.now());
      if (Array.isArray(cur[STORAGE]) && clean.length !== cur[STORAGE].length) await chrome.storage.local.set({ [STORAGE]: clean });
    }).catch(() => {});
    await writes;
  }
  function safeVersion(value) { return typeof value === "string" && /^\d{1,5}(?:\.\d{1,5}){1,3}$/.test(value) ? value : "unknown"; }
  // 只为本次诊断导出建议名称，不干预网页或其他扩展的下载。
  const exportNames = new Map();
  function diagnosticFilename(now) {
    const d = new Date(now), pad = n => String(n).padStart(2, "0");
    const day = `${d.getFullYear()}${pad(d.getMonth() + 1)}${pad(d.getDate())}`;
    const time = `${pad(d.getHours())}${pad(d.getMinutes())}${pad(d.getSeconds())}`;
    return `闪电扩展诊断日志-${day}-${time}.json`;
  }
  function suggestExportFilename(item, suggest) {
    const name = exportNames.get(item.url);
    if (!name || (item.byExtensionId && item.byExtensionId !== chrome.runtime.id)) return;
    exportNames.delete(item.url);
    suggest({ filename: name, conflictAction: "uniquify" });
  }
  async function exportLog() {
    sampleCapture(true);
    await writes;
    const now = Date.now(), data = await chrome.storage.local.get([STORAGE, ...KEYS]);
    const manifest = chrome.runtime.getManifest();
    const edge = /Edg(?:A|iOS)?\/(\d{1,5})/.exec(navigator.userAgent || "");
    const chromium = /Chrome\/(\d{1,5})/.exec(navigator.userAgent || "");
    const result = {
      schema: 1, exportedAt: now,
      extensionVersion: safeVersion(manifest.version),
      appVersion: safeVersion(manifest.version_name),
      browser: edge ? "Edge" : chromium ? "Chromium" : "other",
      browserMajor: Number((edge || chromium)?.[1]) || 0,
      worker: cleanWorkers(data[STORAGE], now),
      popups: KEYS.map(key => popupEntry(data[key], now)).filter(Boolean).sort((a, b) => a.at - b.at).slice(-SLOTS)
    };
    // 只导出重新通过白名单的对象，绝不导出整个扩展存储。下载由浏览器自己完成。
    const url = "data:application/json;charset=utf-8," + encodeURIComponent(JSON.stringify(result, null, 2));
    const filename = diagnosticFilename(now);
    // Edge 的保存对话框有时使用 data: URL 的默认名称，再通过文件名事件明确建议。
    exportNames.set(url, filename);
    if (exportNames.size > 8) exportNames.delete(exportNames.keys().next().value);
    try {
      await chrome.downloads.download({ url, filename, saveAs: true });
    } catch (error) {
      exportNames.delete(url);
      throw error;
    }
  }
  function startWorker() {
    chrome.downloads.onDeterminingFilename?.addListener(suggestExportFilename);
    recordWorker("worker_start");
    globalThis.addEventListener?.("error", () => recordWorker("worker_error"));
    globalThis.addEventListener?.("unhandledrejection", () => recordWorker("worker_rejection"));
    chrome.runtime.onConnect?.addListener(port => {
      if (port.name !== "shandian-diagnostics-popup" || port.sender?.id !== chrome.runtime.id ||
          port.sender?.url !== chrome.runtime.getURL("popup.html")) return;
      const connectedAt = Date.now();
      port.onDisconnect.addListener(() => recordWorker("popup_disconnect", { durationMs: Date.now() - connectedAt }));
    });
    chrome.alarms.create("shandian-diagnostics-prune", { periodInMinutes: 60 });
    chrome.alarms.onAlarm.addListener(alarm => {
      if (alarm.name === "shandian-diagnostics-prune") prune().catch(() => {});
    });
  }
  globalThis.ShDiagnostics = { startPopup, popupMark, popupRender, startWorker, recordWorker, captureMerged, captureWrite, sampleCapture, exportLog };
  if (typeof document !== "undefined") startPopup();
})();
