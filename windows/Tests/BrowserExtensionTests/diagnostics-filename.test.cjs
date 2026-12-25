const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

test('diagnostics export uses a readable local timestamp, and only names its own download', async () => {
  const src = fs.readFileSync(path.join(__dirname, '../../browser-extension/diagnostics.js'), 'utf8');
  const now = new Date(2026, 11, 25, 22, 38, 9).getTime();
  class FixedDate extends Date { static now() { return now; } }
  let determine, options, ownSuggestion, unrelatedSuggestion, foreignSuggestion;
  const fake = { event: 'worker_start', at: now, url: 'https://private.invalid/', cookie: 'secret', count: 3 };
  const data = { shandianDiagnosticsWorkerV1: [fake] };
  const chrome = {
    runtime: { id: 'own-extension', getManifest: () => ({version: '1.15.140', version_name: '0.2.55'}), onConnect: {addListener() {}} },
    storage: { local: { get: async () => data, set: async values => Object.assign(data, values) } },
    alarms: { create() {}, onAlarm: {addListener() {}} },
    downloads: { onDeterminingFilename: {addListener(fn) { determine = fn; }}, async download(opts) {
      options = opts;
      determine({url:'https://unrelated.invalid/file', byExtensionId:chrome.runtime.id}, v=>{unrelatedSuggestion=v;});
      determine({url:opts.url, byExtensionId:'other-extension'}, v=>{foreignSuggestion=v;});
      determine({url:opts.url, byExtensionId:chrome.runtime.id}, v=>{ownSuggestion=v;});
      return 1;
    } }
  };
  const ctx = vm.createContext({chrome, Date:FixedDate, navigator:{userAgent:'Edg/130.0'}, encodeURIComponent, console});
  vm.runInContext(src,ctx);
  ctx.ShDiagnostics.startWorker();
  await ctx.ShDiagnostics.exportLog();
  assert.equal(options.filename, '闪电扩展诊断日志-20261225-223809.json');
  assert.equal(options.saveAs, true);
  assert.equal(ownSuggestion.filename, options.filename);
  assert.equal(ownSuggestion.conflictAction, 'uniquify');
  assert.equal(unrelatedSuggestion, undefined);
  assert.equal(foreignSuggestion, undefined);
  const body = JSON.parse(decodeURIComponent(options.url.split(',')[1]));
  assert.equal(body.worker[0].count, 3);
  assert.doesNotMatch(JSON.stringify(body), /private\.invalid|secret|cookie/);
});
