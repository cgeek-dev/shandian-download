// Tests the real Settings UI with isolated Chromium and mocked Tauri calls.
const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { pathToFileURL } = require("node:url");

function seed(providerId) {
  const dir = {display:"Downloads", path:"C:/Fixtures", isDefault:true};
  window.modelRequests = [];
  window.llamaSaveCalls = [];
  window.llamaSelectCalls = 0;
  window.initialLlamaModel = "C:\\Fixtures\\models\\existing-model.gguf";
  let llamaAccount = {hasKey:false, endpoint:"http://127.0.0.1:8080/v1", model:""};
  const settings = () => ({
    selected:providerId,
    providers:[{id:providerId,name:providerId === "ollama" ? "Ollama" : providerId === "llamacpp" ? "本机 llama.cpp" : "自定义",
      url:providerId === "llamacpp" ? "http://127.0.0.1:8080/v1" : "", models:[]}],
    accounts:providerId === "ollama" ? {} : {[providerId]:providerId === "llamacpp" ? llamaAccount : {hasKey:true}},
  });
  window.localCheck = {id:"ollama", available:true, models:["model-before"], model:"model-before", message:"Ollama 可用"};
  window.__TAURI__ = {
    core:{invoke: async (command, args) => {
      switch (command) {
        case "get_settings": return {movie:dir,video:dir,other:dir,settings:{}};
        case "tools_status":
        case "list_tasks":
        case "list_trash": return [];
        case "subtitle_ai_settings": return settings();
        case "save_subtitle_ai":
          if (providerId !== "llamacpp") return null;
          llamaSaveCalls.push(args);
          llamaAccount = {hasKey:!!args.key, endpoint:args.endpoint, model:args.model};
          return settings();
        case "select_subtitle_ai":
          if (providerId === "llamacpp") llamaSelectCalls++;
          return settings();
        case "subtitle_ai_status":
          if (!args.force) return providerId === "ollama" ? localCheck
            : providerId === "llamacpp"
              ? {id:providerId,available:true,model:initialLlamaModel,message:"连接成功，" + initialLlamaModel + " 已返回文本。"}
              : {id:providerId,available:false,message:"请先配置字幕服务"};
          break;
        case "subtitle_ai_models":
          if (providerId === "llamacpp" && args.endpoint === "http://127.0.0.1:8080/v1") return [initialLlamaModel];
          break;
        default: return null;
      }
      return new Promise((resolve, reject) => modelRequests.push({resolve,reject}));
    }},
    event:{listen: async () => () => {}},
  };
}

async function check(id) {
  const ok = (condition, message) => { if (!condition) throw Error(message); };
  const until = async (predicate, message) => {
    for (let i = 0; i < 60; i++) {
      if (predicate()) return;
      await new Promise(resolve => setTimeout(resolve, 16));
    }
    throw Error(message);
  };
  $("nav-settings").click();
  const button = $("subtitle-ai-refresh-models");
  const model = id === "ollama" ? $("set-polish-model") : $("subtitle-ai-model-choice");
  const note = $("subtitle-ai-note");
  const connection = $("subtitle-ai-connection");
  const manual = $("subtitle-ai-model-manual-row");
  await until(() => $("subtitle-ai-provider").value === id && !connection.hidden && connection.dataset.state !== "pending",
    "settings did not finish loading");
  const card = $("subtitle-tools-heading").closest(".set-card");
  const next = card.nextElementSibling;
  const bounds = id => $(id).getBoundingClientRect();
  const aligns = (a,b) => Math.abs(a-b)<.5;
  const labelIcons = [
    [card.querySelector("#whisper-state").closest(".set-row").querySelector(".set-label"), "#i-microphone"],
    ...[
      ["subtitle-ai-provider", "#i-subtitle-service"],
      ["subtitle-ai-endpoint", "#i-link"],
      ["subtitle-ai-model-choice", "#i-chip"],
      ["subtitle-ai-model", "#i-chip"],
      ["subtitle-ai-key", "#i-key"],
    ].map(([field, icon]) => [card.querySelector('label[for="'+field+'"]'), icon]),
  ];
  const fixedIconX = labelIcons[0][0].querySelector("svg").getBoundingClientRect().left;
  for (const [label, icon] of labelIcons) {
    const artwork = label.querySelector("svg[aria-hidden='true']");
    ok(artwork?.querySelector("use")?.getAttribute("href") === icon && document.querySelector(icon),
      label.textContent.trim() + " must use its matching settings symbol");
    if (label.getClientRects().length) {
      const rect = artwork.getBoundingClientRect();
      const ink = artwork.getBBox(), row = label.getBoundingClientRect();
      ok(rect.width > 0 && ink.width > 0 && aligns(rect.left, fixedIconX)
        && aligns(rect.top + rect.height / 2, row.top + row.height / 2),
        label.textContent.trim() + " icon must render in the aligned label column");
    }
  }
  const reference = bounds("btn-yt-dlp");
  const sameSize = id => {
    const rect = bounds(id);
    ok(reference.width > 0 && aligns(rect.width, reference.width) && aligns(rect.height, reference.height),
      id + " must match the video-tool action button size (" + rect.width + "x" + rect.height + ")");
    ok(rect.left >= card.getBoundingClientRect().left && rect.right <= card.getBoundingClientRect().right,
      id + " must fit inside the settings card");
  };
  for (const id of ["btn-ffmpeg", "btn-import-cookie", "whisper-install", "subtitle-ai-refresh-models", "subtitle-ai-test", "subtitle-ai-save"]) sameSize(id);
  for (const id of ["btn-ffmpeg", "btn-import-cookie", "whisper-install"]) {
    ok(aligns(bounds(id).left, reference.left) && aligns(bounds(id).right, reference.right),
      id + " must share the same right column");
  }
  const y = () => next.offsetTop;
  if (id === "ollama") {
    const rows = [$("polish-row"), $("polish-mode-row")];
    const positions = () => [y(), ...rows.map(row => row.offsetTop)];
    const before = positions();
    ok(model.value === "model-before" && rows.every(row => !row.hidden), "initial Ollama models and options must be visible");
    ok($("subtitle-ai-test").parentElement.id === "subtitle-ai-local-actions"
      && $("subtitle-ai-api").hidden && $("subtitle-ai-remote-footer").hidden
      && ![...model.options].some(o => o.value === MANUAL_SUBTITLE_MODEL),
      "Ollama retains its header controls and model list without manual ID");
    button.click();
    ok(connection.dataset.state === "pending" && button.disabled, "Ollama refresh must show real pending status");
    ok(model.value === "model-before" && rows.every(row => !row.hidden) && String(positions()) === String(before),
      "Ollama refresh must keep the previous model and lower setting rows in place while pending");
    modelRequests.shift().resolve({...localCheck, models:["model-before","model-after"]});
    await until(() => !button.disabled, "Ollama refresh did not finish");
    ok(model.options.length === 2 && connection.dataset.state === "ready" && String(positions()) === String(before),
      "successful Ollama refresh must update choices without moving rows");
    button.click();
    modelRequests.shift().resolve({...localCheck,available:false,models:[],model:"",message:"Ollama 无法连接"});
    await until(() => !button.disabled, "Ollama failure did not finish");
    ok(connection.dataset.state === "error" && rows.every(row => row.hidden), "an actual unavailable service must still be shown as unavailable");
  } else if (id === "llamacpp") {
    const endpoint = $("subtitle-ai-endpoint"), input = $("subtitle-ai-model");
    const message = $("subtitle-ai-connection-text");
    const form = $("subtitle-ai-api"), footer = $("subtitle-ai-remote-footer");
    const request = async (result, isError = false) => {
      await until(() => modelRequests.length === 1, "expected one request");
      const pending = modelRequests.shift();
      if (isError) pending.reject(result);
      else pending.resolve(result);
    };
    await until(() => !button.disabled, "automatic model refresh did not finish");
    ok(!form.hidden && !footer.hidden && $("polish-model-row").hidden, "llama.cpp uses the API form only");
    ok($("subtitle-ai-test").parentElement.id === "subtitle-ai-remote-actions"
      && bounds("subtitle-ai-key-row").bottom <= bounds("subtitle-ai-remote-footer").top
      && aligns(bounds("subtitle-ai-save").right, reference.right)
      && aligns(bounds("subtitle-ai-refresh-models").right, reference.right),
      "test, save and status are in the aligned footer under the fields");
    ok(model.value === "" && manual.hidden
      && [...model.options].some(o => o.value === initialLlamaModel && o.text === "existing-model.gguf"),
      "automatic mode hides the ID field; path IDs keep their exact value and display the filename");
    ok(message.textContent === "连接成功 · existing-model.gguf" && connection.dataset.tip.includes(initialLlamaModel),
      "connection status uses a short name and preserves the complete model ID in details");
    ok(subtitleModelLabel("custom", "org/model.gguf") === "org/model.gguf"
      && subtitleModelLabel("llamacpp", "org/model") === "org/model"
      && subtitleModelLabel("llamacpp", "/models/example.gguf") === "example.gguf",
      "real aliases are unchanged and Unix paths also display a filename");

    model.value = MANUAL_SUBTITLE_MODEL;
    model.dispatchEvent(new Event("change"));
    ok(!manual.hidden && document.activeElement === input && input.placeholder === "填写服务返回的模型 ID"
      && connection.hidden && note.textContent === "配置未保存",
      "manual mode opens and focuses the ID line, clears the old success");
    ok(bounds("subtitle-ai-api-model-row").bottom <= bounds("subtitle-ai-model-manual-row").top
      && bounds("subtitle-ai-model-manual-row").bottom <= bounds("subtitle-ai-key-row").top
      && aligns(bounds("subtitle-ai-model").left, model.parentElement.getBoundingClientRect().left),
      "manual field is aligned directly below the model chooser");
    renderSubtitleServiceStatus();
    ok(connection.hidden && note.textContent === "配置未保存", "a late saved status cannot reinstate the old green badge");
    $("subtitle-ai-test").click();
    ok(llamaSaveCalls.length === 0 && message.textContent.includes("模型 ID"),
      "empty ID must give visible guidance and not save stale config");

    endpoint.value = "http://127.0.0.1:12345/v1";
    endpoint.dispatchEvent(new Event("input"));
    input.value = "manual-new";
    input.dispatchEvent(new Event("input"));
    input.dispatchEvent(new Event("change"));
    ok(llamaSelectCalls === 0 && connection.hidden, "typing or leaving the field does not auto-save a mismatched address");
    const before = y();
    button.click();
    ok(note.textContent.includes("正在获取") && !manual.hidden && input.value === "manual-new" && y() === before,
      "loading must preserve the form and lower rows");
    await request(["manual-new","another","C:/model-a/shared.gguf","D:/model-b/shared.gguf"]);
    await until(() => !button.disabled, "manual refresh did not finish");
    ok(!manual.hidden && input.value === "manual-new" && model.value === MANUAL_SUBTITLE_MODEL
      && [...model.options].some(o => o.value === "another"), "refresh preserves typed ID and mode");
    ok([...model.options].filter(o => o.value.endsWith("/shared.gguf")).every(o => o.text === o.value),
      "same-named model files stay distinguishable");
    model.value = "D:/model-b/shared.gguf";
    model.dispatchEvent(new Event("change"));
    ok(subtitleModelDraft() === "D:/model-b/shared.gguf", "the selected path is used in the request, not the label");
    model.value = MANUAL_SUBTITLE_MODEL;
    model.dispatchEvent(new Event("change"));

    $("subtitle-ai-test").click();
    await request({id,available:false,message:"无法连接 AI 字幕服务"});
    await until(() => !button.disabled, "failed test did not finish");
    ok(llamaSaveCalls.at(-1).endpoint === "http://127.0.0.1:12345/v1" && llamaSaveCalls.at(-1).model === "manual-new",
      "test uses the visibly entered custom port and model ID");
    ok(connection.dataset.state === "error" && message.textContent.includes("端口")
      && connection.dataset.tip.includes("无法连接 AI 字幕服务")
      && getComputedStyle(message).whiteSpace === "normal", "failed test explains next step without hiding original cause");
    for (const [reason,next] of [
      ["AI 字幕服务响应超时","加载完成"],["AI 字幕服务拒绝授权","API Key"],
      ["AI 字幕服务返回 HTTP 404，","/v1"],["llama.cpp 有多个模型","手动选一个"],
      ["llama.cpp 未加载可用的文本模型","刷新模型"],
      ["模型列表可读，但生成测试失败：AI 字幕服务连接中断","模型列表可读，生成连接中断"],
      ["模型列表可读，但生成测试失败：AI 字幕服务返回 HTTP 404","生成返回 HTTP 404"],
      ["模型列表可读，但当前模型不在列表中。","刷新模型"],
      ["生成测试失败：连接中断；模型列表也读取失败：读取模型列表失败：AI 字幕服务端口拒绝连接","端口正确"],
      ["生成测试失败：连接中断；模型列表也读取失败：读取模型列表失败：AI 字幕服务拒绝授权","API Key"],
      ["生成测试失败：AI 字幕服务返回 HTTP 503","HTTP 503"],
    ]) {
      setSubtitleAiConnection("error", reason);
      ok(message.textContent.includes(next), "provide targeted guidance for " + reason);
    }
    $("subtitle-ai-test").click();
    await request({id,available:true,model:"manual-new",message:"连接成功，manual-new 已返回文本。"});
    await until(() => !button.disabled, "successful test did not finish");
    ok(connection.dataset.state === "ready" && message.textContent === "连接成功 · manual-new",
      "only a successful test for the new config restores the green status");

    const fullId = "D:/model-b/shared.gguf";
    model.value = fullId;
    model.dispatchEvent(new Event("change"));
    $("subtitle-ai-test").click();
    await request({id,available:true,model:fullId,message:"连接成功，" + fullId + " 已返回文本。"});
    await until(() => !button.disabled, "path-ID test did not finish");
    ok(llamaSaveCalls.at(-1).model === fullId
      && connection.dataset.tip.includes(fullId) && message.textContent === "连接成功 · shared.gguf",
      "test sends the full ID and success displays only the filename");
    renderSubtitleAiSettings(false);
    ok(model.value === fullId && subtitleModelDraft() === fullId,
      "reloading saved settings retains the complete selected model ID");
  } else {
    const input = $("subtitle-ai-model");
    const provider = $("subtitle-ai-provider").parentElement.querySelector(".select-btn").getBoundingClientRect();
    const refresh = bounds("subtitle-ai-refresh-models"), clear = bounds("subtitle-ai-forget");
    const check = bounds("subtitle-ai-test"), save = bounds("subtitle-ai-save");
    sameSize("subtitle-ai-forget");
    ok(aligns(refresh.left, reference.left) && aligns(refresh.right, reference.right), "refresh shares the video-tool right column");
    ok(!clear.width || (aligns(refresh.left,clear.left) && aligns(refresh.right,clear.right)), "refresh and clear share the right action column");
    ok(clear.width && aligns(save.left,refresh.left) && aligns(save.right,refresh.right), "save aligns with refresh and clear");
    ok(aligns(check.left,provider.left) && aligns(save.right,provider.right), "button pair and provider selector share their outer edges");
    ok(!manual.hidden && model.value === MANUAL_SUBTITLE_MODEL, "manual model ID row must be active");
    input.value = "manual-model";
    const before = y();
    button.click();
    ok(note.textContent.includes("正在获取") && y() === before && !manual.hidden, "remote loading feedback must stay in place");
    modelRequests.shift().resolve(["manual-model","extra-model"]);
    await until(() => !button.disabled, "remote refresh did not finish");
    ok(!manual.hidden && input.value === "manual-model" && y() === before && model.options.length === 3,
      "refresh must not replace a manual draft or collapse the model ID row when the ID is in the new list");
    button.click();
    const error = "接口连接失败，".repeat(40);
    modelRequests.shift().reject(error);
    await until(() => !button.disabled, "remote failure did not finish");
    ok(note.dataset.tip.includes(error) && note.scrollWidth > note.clientWidth && y() === before && !manual.hidden,
      "keep full remote error in the tooltip without making the row jump");
    ok(input.value === "manual-model" && model.options.length === 3, "failed refresh must retain the model and options");
  }
  document.body.dataset.subtitleModelRefresh = "passed";
}

const ui = path.join(__dirname, "../ui");
const browser = [process.env.INSTALLER_TEST_BROWSER, path.join(process.env["ProgramFiles(x86)"] || "", "Microsoft/Edge/Application/msedge.exe")]
  .find(candidate => candidate && fs.existsSync(candidate));
assert.ok(browser, "Edge or INSTALLER_TEST_BROWSER required");
const tempRoot = fs.realpathSync(os.tmpdir());
const tmp = fs.mkdtempSync(path.join(tempRoot, "shandian-subtitle-model-refresh-"));
try {
  for (const width of [880,1120]) for (const id of ["ollama","llamacpp","custom"]) {
    const file = path.join(tmp, id+"-"+width+".html");
    const html = fs.readFileSync(path.join(ui,"index.html"),"utf8")
      .replace(/<head>/i, '<head><base href="'+pathToFileURL(ui+path.sep).href+'">')
      .replace('<script src="app.js"></script>', () => '<script>('+seed.toString()+')('+JSON.stringify(id)+');</script><script src="app.js"></script>')
      .replace(/<\/body>/i, () => '<script>('+check.toString()+')('+JSON.stringify(id)+').catch(error=>document.body.dataset.subtitleModelRefresh=error.stack);</script></body>');
    fs.writeFileSync(file,html);
    const run = spawnSync(browser,["--headless","--disable-gpu","--disable-background-networking","--no-first-run",
      "--window-size="+width+",900","--allow-file-access-from-files","--virtual-time-budget=6000","--dump-dom",
      "--user-data-dir="+path.join(tmp,"profile-"+id+"-"+width),pathToFileURL(file).href],
      {encoding:"utf8",windowsHide:true,timeout:24000,maxBuffer:4*1024*1024});
    assert.ifError(run.error);
    assert.equal(run.status,0,run.stderr);
    const result = run.stdout.match(/data-subtitle-model-refresh="([^"]*)"/)?.[1] || "";
    assert.equal(result,"passed",id+" at "+width+" px");
  }
  console.log("Ollama, llama.cpp, and remote subtitle layout and refresh pass in Edge at 880 and 1120 px.");
} finally {
  const target = fs.realpathSync(tmp);
  if (path.dirname(target) === tempRoot && path.basename(target).startsWith("shandian-subtitle-model-refresh-")) {
    fs.rmSync(target,{recursive:true,force:true,maxRetries:3,retryDelay:100});
  }
}
