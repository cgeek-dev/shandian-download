const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const ui = path.resolve(__dirname, "../ui");
const script = file => fs.readFileSync(path.join(ui, file), "utf8");
function region(text, start, end) {
  const a = text.indexOf(start), b = text.indexOf(end, a + start.length);
  assert.ok(a >= 0 && b > a, start);
  return text.slice(a, b);
}
function fixture(prelude, source) {
  const env = vm.createContext({});
  vm.runInContext(prelude + "\n" + source, env);
  return result => vm.runInContext(result, env);
}
const app = script("app.js");
const main = fixture(
  'let handler, state; const window = {__TAURI__: {event: {listen: (_, cb) => handler = cb}}};'
  + 'let availableUpdate = {version:"0.2.52"}, downloadingUpdate = true;'
  + 'const showUpdateState = text => {state = text;};',
  region(app, "function bytes(n)", "/// 大号速度")
  + region(app, '  window.__TAURI__.event.listen("update-progress"', '\n}')
);
const done = fixture(
  'let handler, updateVersion = "0.2.52", updating = true;'
  + 'const nodes = {"name": {}, "open": {}, "update-meter": {}}; const $ = id => nodes[id];'
  + 'const listen = (_, cb) => handler = cb; function showUpdateRetry(text){ $("name").textContent = text; }',
  region(script("done.html"), '  listen?.("update-progress"', '  $("folder").addEventListener')
);
function report(phase, percent, bytesPerSecond = null) {
  const payload = JSON.stringify({phase, percent, bytesPerSecond, version: "0.2.52"});
  main("handler({payload:" + payload + "})");
  done("handler({payload:" + payload + "})");
}
report("downloading", 0);
assert.equal(main("state"), "下载 0%");
assert.equal(done('$("name").textContent'), "下载 0%");
report("downloading", 22, 861184);
assert.match(main("state"), /^下载 22% · 841(?:\.0)? KB\/s$/);
assert.equal(done('$("name").textContent'), "下载 22% · 841 KB/s");
assert.equal(done('$("update-meter").value'), 22);
report("downloading", 22, 0);
assert.equal(main("state"), "下载 22% · 0 KB/s");
assert.equal(done('$("name").textContent'), "下载 22% · 0 KB/s");
report("downloading", 37, 2086666);
assert.match(main("state"), /下载 37% · 1\.99 MB\/s/);
assert.equal(done('$("name").textContent'), "下载 37% · 2.0 MB/s");
report("verifying", 100);
assert.equal(main("state"), "正在校验…");
assert.equal(done('$("name").textContent'), "正在校验安装包…");
report("installing", 100);
assert.equal(main("state"), "正在安装…");
assert.equal(done('$("name").textContent'), "正在安装更新…");
console.log("Update progress: both entry points show live speed, stalled speed, and the correct install phases.");
