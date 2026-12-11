// Test the actual Whisper model picker in Chromium with isolated Tauri fixtures.
const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { pathToFileURL } = require("node:url");

function seed(preview) {
  const dir = { display: "Downloads", path: "C:/Fixtures", isDefault: true };
  const models = [
    ["base", "轻量版", 147951465, "ggml-base.bin"],
    ["small", "均衡版", 487601967, "ggml-small.bin"],
    ["turbo", "旗舰版", 574041195, "ggml-large-v3-turbo-q5_0.bin"],
  ].map(([id, label, bytes, file]) => ({ id, label, bytes, installed: preview && id !== "turbo",
    downloadUrl: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/" + file }));
  const state = { active: preview ? "base" : null, toolReady: preview, models,
    toolDownloadUrl: "https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-bin-x64.zip" };
  window.whisperFixture = { pending: [], calls: [], urls: [], change(model) {
    state.active = model;
    state.toolReady = true;
    models.find(item => item.id === model).installed = true;
  }};
  window.__TAURI__ = {
    core: { invoke: async (command, args) => {
      switch (command) {
        case "get_settings": return {movie:dir,video:dir,other:dir,settings:{}};
        case "tools_status":
        case "list_tasks":
        case "list_trash": return [];
        case "subtitle_ai_settings":
          return {selected: "ollama", providers: [{id:"ollama",name:"本机 Ollama",models:[]}], accounts:{}};
        case "subtitle_ai_status":
          return {id:"ollama", available:true, message:"本机模型可用"};
        case "whisper_models": return JSON.parse(JSON.stringify({...state, selected:state.active || "base"}));
        case "install_whisper":
        case "import_whisper_model":
          whisperFixture.calls.push([command,args.model]);
          return new Promise((resolve,reject) => whisperFixture.pending.push({resolve,reject}));
        case "open_url": whisperFixture.urls.push(args.url); return null;
        default: return null;
      }
    }},
    event: { listen: async (name, cb) => {
      if (name === "tool-progress") whisperFixture.progress = payload => cb({payload:{key:"whisper", ...payload}});
      return () => {};
    }},
  };
}
async function check({ theme, preview }) {
  const ok = (pass, reason) => { if (!pass) throw Error(reason); };
  const until = async (cond, reason) => {
    for (let i = 0; i < 65; i++) {
      if (cond()) return;
      await new Promise(resolve => setTimeout(resolve, 16));
    }
    throw Error(reason);
  };
  const fixture = whisperFixture;
  const panel = $("whisper-model-panel");
  const toggle = $("whisper-install");
  const apply = $("whisper-apply");
  const status = $("whisper-state");
  const card = id => panel.querySelector('[data-whisper-model="' + id + '"]');
  const mark = id => card(id).querySelector("[data-model-mark]").textContent;
  $("nav-settings").click();
  await until(() => ["idle","ready"].includes(status.dataset.state) && $("subtitle-ai-connection").dataset.state === "ready", "settings did not load");
  const purpose = $("whisper-purpose");
  purpose.focus({preventScroll:true});
  ok(document.activeElement === purpose && getComputedStyle(purpose,"::before").content === '"!"'
    && !$("tip").hidden && $("tip").textContent.includes("离线转写"), "keyboard exposes the standard purpose tooltip");
  purpose.blur();
  purpose.dispatchEvent(new MouseEvent("mouseover",{bubbles:true}));
  ok(!$("tip").hidden && $("tip").textContent === purpose.dataset.tip, "purpose tooltip appears on hover");
  purpose.dispatchEvent(new MouseEvent("mouseout",{bubbles:true}));
  ok($("tip").hidden, "purpose tooltip leaves with focus/cursor");
  const polish = $("polish-row").querySelector("svg");
  ok(!$("polish-row").hidden && polish.querySelector("use").getAttribute("href") === "#i-subtitle-polish"
    && polish.getBBox().width > 0, "the visible polish row uses its own subtitle icon");
  document.documentElement.dataset.theme = theme;
  ok(panel.hidden && toggle.getAttribute("aria-expanded") === "false", "closed model picker must not use page height");
  ok(status.textContent.includes(preview ? "轻量版" : "未安装"), "correct collapsed state");
  toggle.click();
  ok(!panel.hidden && toggle.getAttribute("aria-expanded") === "true", "open state");
  ok(card("base").getAttribute("aria-pressed") === "true" && mark("base") === (preview ? "当前使用" : "默认"), "default and installed states");
  ok(panel.querySelectorAll("[data-whisper-model]").length === 3, "three model cards");
  const rects = ["base","small","turbo"].map(id => card(id).getBoundingClientRect());
  ok(rects.every(r => r.width > 140 && Math.abs(r.width - rects[0].width) < 1
    && r.left >= panel.getBoundingClientRect().left && r.right <= panel.getBoundingClientRect().right + 1),
    "equal-width cards fit the settings panel");
  for (const id of ["base","small","turbo"]) {
    const all = card(id).getBoundingClientRect();
    const bottom = card(id).querySelector("[data-model-mark]").getBoundingClientRect().bottom;
    ok(all.height >= 72 && bottom < all.bottom - 4, "model details stay inside the card");
  }
  card("small").click();
  ok(card("small").getAttribute("aria-pressed") === "true" && fixture.calls.length === 0, "selecting a card does not download");
  if (preview) {
    const settingsCard = $("subtitle-tools-heading").closest(".set-card");
    settingsCard.scrollIntoView({block:"start"});
    panel.scrollIntoView({block:"center"});
    await new Promise(resolve => setTimeout(resolve, 160));
    document.body.dataset.whisperModels = "passed";
    return;
  }
  apply.click();
  ok(apply.disabled && card("turbo").disabled && status.textContent.includes("正在准备")
    && fixture.calls.at(-1).join("/") === "install_whisper/small", "immediate feedback and one selected model request");
  fixture.progress({message:"正在下载 语音模型", received:25, total:100});
  ok($("whisper-percent").textContent.trim() === "25%" && !$("whisper-progress").hidden
    && $("whisper-state-icon").classList.contains("spin"), "download percent and pending indication");
  fixture.change("small");
  fixture.pending.shift().resolve();
  await until(() => !card("turbo").disabled && mark("small") === "当前使用", "success must activate downloaded model");
  ok(status.textContent.includes("均衡版") && $("whisper-progress").hidden, "summary must show selected installed model");
  const connection = $("subtitle-ai-connection");
  const properties = ["fontFamily","fontSize","fontWeight","color","lineHeight","gap"];
  ok(properties.every(key => getComputedStyle(connection)[key] === getComputedStyle(status)[key]),
    "both ready statuses use the same font, weight, color and gap");
  const dots = ["whisper-state-icon","subtitle-ai-connection-icon"].map(id => $(id));
  ok(dots.every(dot => dot.matches(".cloud-status-dot.ready") && dot.getBoundingClientRect().width === 7)
    && Math.abs(dots[0].getBoundingClientRect().left - dots[1].getBoundingClientRect().left) < 1,
    "both ready statuses have aligned green dots");
  card("turbo").click();
  apply.click();
  fixture.pending.shift().reject("语音模型下载连接中断");
  await until(() => !$("whisper-official").hidden && !$("whisper-import").hidden, "failure shows official source and import");
  ok(mark("small") === "当前使用" && status.dataset.state === "error" && $("whisper-state-icon").matches(".cloud-status-dot.error"), "failed replacement must preserve active model");
  $("whisper-official").click();
  ok(fixture.urls.at(-1).endsWith("ggml-large-v3-turbo-q5_0.bin"), "official source matches selected model");
  $("whisper-import").click();
  ok(fixture.calls.at(-1).join("/") === "import_whisper_model/turbo", "pass selected preset to native file dialog");
  fixture.pending.shift().resolve(false);
  await until(() => !$("whisper-import").hidden, "cancelling import preserves the fallback");
  $("whisper-import").click();
  fixture.change("turbo");
  fixture.pending.shift().resolve(true);
  await until(() => mark("turbo") === "当前使用" && mark("small") === "已下载", "import switches active model and preserves prior file");
  ok(status.dataset.state === "ready" && $("whisper-official").hidden, "clear failures after verified install");
  card("small").click();
  ok(apply.textContent === "使用此模型", "existing download has reuse action");
  toggle.click();
  ok(panel.hidden, "panel can be collapsed");
  document.body.dataset.whisperModels = "passed";
}
const ui = path.join(__dirname, "../ui");
const browser = [process.env.INSTALLER_TEST_BROWSER, path.join(process.env["ProgramFiles(x86)"] || "", "Microsoft/Edge/Application/msedge.exe")]
  .find(candidate => candidate && fs.existsSync(candidate));
assert.ok(browser, "Edge or INSTALLER_TEST_BROWSER required");
const tempRoot = fs.realpathSync(os.tmpdir());
const tmp = fs.mkdtempSync(path.join(tempRoot, "shandian-whisper-models-"));
try {
  let previewPath = process.argv[2];
  const cases = [880,1120].flatMap(width => ["light","dark"].map(theme => ({width,theme,preview:false})));
  if (previewPath) cases.push({width:1120,theme:"light",preview:true});
  for (const item of cases) {
    const {width,theme,preview} = item;
    const id = [width,theme,preview].join("-");
    const file = path.join(tmp,id + ".html");
    const html = fs.readFileSync(path.join(ui,"index.html"),"utf8")
      .replace(/<head>/i, '<head><base href="'+pathToFileURL(ui+path.sep).href+'">')
      .replace('<script src="app.js"></script>', () => '<script>('+seed.toString()+')('+preview+');</script><script src="app.js"></script>')
      .replace(/<\/body>/i, () => '<script>('+check.toString()+')('+JSON.stringify(item)+').catch(error=>document.body.dataset.whisperModels=error.stack);</script></body>');
    fs.writeFileSync(file,html);
    const run = spawnSync(browser,["--headless","--disable-gpu","--disable-background-networking","--no-first-run",
      "--window-size="+width+",900","--allow-file-access-from-files","--virtual-time-budget=4500","--dump-dom",
      ...(preview ? ["--screenshot="+path.resolve(previewPath)] : []), "--user-data-dir="+path.join(tmp,"profile-"+id),pathToFileURL(file).href],
      {encoding:"utf8",windowsHide:true,timeout:25000,maxBuffer:4*1024*1024});
    assert.ifError(run.error);
    assert.equal(run.status,0,run.stderr);
    const result = run.stdout.match(/data-whisper-models="([^"]*)"/)?.[1] || "";
    assert.equal(result,"passed",id);
  }
  console.log("Whisper: 3 presets, pending and error states, official fallback, import, reuse; light/dark at 880 and 1120 px.");
} finally {
  const target = fs.realpathSync(tmp);
  if (path.dirname(target) === tempRoot && path.basename(target).startsWith("shandian-whisper-models-")) {
    fs.rmSync(target,{recursive:true,force:true,maxRetries:3,retryDelay:100});
  }
}
