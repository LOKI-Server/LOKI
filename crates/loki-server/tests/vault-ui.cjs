const {test} = require('node:test');
const assert = require('node:assert/strict');
const path = require('node:path');
const {pathToFileURL} = require('node:url');

const modules = name => import(pathToFileURL(path.join(__dirname, '../static', name)).href);
const define = (name, value) => Object.defineProperty(globalThis, name, {value, configurable: true, writable: true});

const entry = {id: 'k1', name: '<b>Release</b> keystore', created: 1, updated: 1, files: [{id: 'f1', name: 'app.jks', size: 2048}]};

async function browser(value = 'first\r\nhunter2') {
  const {store} = await modules('lib/core.js');
  const vault = await modules('pages/vault.js');
  const requests = [], body = {innerHTML: ''}, toast = {};
  const dialog = {open: false, showModal() { this.open = true; }};
  define('document', {querySelector: s => ({'#dialog-body': body, '#toast': toast})[s] || dialog});
  define('fetch', async (url, options) => {
    requests.push([options.method, url, options.body]);
    if (url.includes('/files?')) return {ok: false, status: 413, json: async () => ({error: 'Too big.'})};
    return {ok: true, json: async () => url.endsWith('/entries') && options.method === 'GET' ? {entries: [entry]} : {...entry, value}};
  });
  store.session = {csrf: 'csrf'};
  return {vault, requests, body, toast};
}

test('the list shows names and files without values, escaped', async () => {
  const {vault, requests} = await browser();
  const page = String(await vault.vaultPage());
  assert.match(page, /&lt;b&gt;Release/);
  assert.doesNotMatch(page, /<b>Release/);
  assert.match(page, /1 file: app\.jks/);
  assert.doesNotMatch(page, /hunter2/);
  assert.deepEqual(requests.map(r => r[1]), ['/api/vault/entries']);
});

test('saving an opened entry sends only what changed', async () => {
  const {vault, requests, body} = await browser();
  await vault.vaultOpen('k1');
  assert.match(body.innerHTML, /href="\/api\/vault\/entries\/k1\/files\/f1"/);
  requests.length = 0;
  // Line breaks as the text box reports them are not an edit.
  await vault.vaultSave('k1', {name: entry.name, value: 'first\nhunter2'}, []);
  assert.equal(requests.length, 0);
  await vault.vaultSave('k1', {name: entry.name, value: 'new'}, []);
  assert.deepEqual(requests, [['PUT', '/api/vault/entries/k1', '{"value":"new"}']]);
});

test('a file that fails to attach says the entry itself was saved', async () => {
  const {vault, requests, body} = await browser();
  await assert.rejects(vault.vaultSave('', {name: 'New', value: 'v'}, [Object.assign(new Blob(['x']), {name: 'a b.jks'})]), /entry is saved.*Too big/);
  assert.equal(requests[1][1], '/api/vault/entries/k1/files?name=a%20b.jks');
  assert.match(body.innerHTML, /data-id="k1"/);
});

test('copying starts with the click, and falls back to showing the value', async () => {
  const {vault, body, toast} = await browser('token');
  let written;
  define('ClipboardItem', class { constructor(data) { this.data = data; } });
  define('navigator', {clipboard: {write([item]) { written = item.data['text/plain']; return written; }}});
  const copying = vault.vaultCopy('k1');
  assert.ok(written instanceof Promise);
  await copying;
  assert.equal(await (await written).text(), 'token');
  assert.match(toast.innerHTML, /copied/);
  define('navigator', {});
  await vault.vaultCopy('k1');
  assert.match(body.innerHTML, /token<\/textarea>/);
  clearTimeout((await modules('lib/core.js')).toast.timer);
});
