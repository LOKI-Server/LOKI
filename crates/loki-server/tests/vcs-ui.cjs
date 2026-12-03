const {test} = require('node:test');
const assert = require('node:assert/strict');
const path = require('node:path');
const {pathToFileURL} = require('node:url');

const modules = name => import(pathToFileURL(path.join(__dirname, '../static', name)).href);
const define = (name, value) => Object.defineProperty(globalThis, name, {value, configurable: true, writable: true});

/** The repository settings tab, rendered against a stubbed server. */
async function settings({secrets, role = 'manage'}) {
  const {store} = await modules('lib/core.js');
  const vcs = await modules('pages/vcs.js');
  define('location', {pathname: '/repositories/game', search: '?tab=settings', href: 'http://loki.test/repositories/game?tab=settings'});
  define('document', {querySelector: () => ({innerHTML: '', open: false, showModal() {}, addEventListener() {}})});
  const repo = {
    id: 'game', name: 'game', role, can_delete: true, can_transfer: true, can_fork: false,
    remote_url: 'https://loki.test/skald/v1/repos/game', default_branch: 'main', branches: ['main'],
    protect_default: false, tags: {}, tree: [], commits: [], revision: null, next_offset: null,
    upstream: null, transfer: null, owner: {kind: 'user', id: 'alice', name: 'alice'},
    secrets: {access: true, can_manage: secrets.can_manage, paths: secrets.paths},
  };
  define('fetch', async url => {
    const answer = url.startsWith('/api/repos/game/items') ? {items: [], next: null}
      : url.startsWith('/api/repos/game/permissions')
        ? {users: [['alice', 'alice'], ['bob', 'bob'], ['carol', 'carol']], groups: [], grants: [['user', 'bob', 'read'], ['user', 'carol', 'write']], secrets}
        : repo;
    return {ok: true, status: 200, json: async () => answer};
  });
  store.session = {user: {id: 'alice', owner: false}, csrf: 'csrf'};
  store.state = {users: [], groups: [], resources: []};
  const page = String(await vcs.vcsRepo('game'));
  // Only the Secrets block, so a failure points at it instead of the whole page.
  const start = page.indexOf('<h2>Secrets</h2>');
  const block = start === -1 ? '' : page.slice(start, page.indexOf('<h2>Maintenance</h2>', start));
  return {page: page.replace(block, ''), block};
}

test('the owner sees the protected paths and who may receive them', async () => {
  const {block} = await settings({secrets: {can_manage: true, paths: ['.env', 'Config/Secrets'], access: [['bob', 'bob']]}});
  assert.match(block, /Secret Access lets someone receive and change them/);
  assert.match(block, /row-title">\.env</);
  assert.match(block, /row-title">Config\/Secrets</);
  assert.match(block, /Can receive secrets/);
  assert.match(block, /data-action="vcs-remove-secret-access"[^>]*data-subject="bob"/);
  assert.match(block, /data-form="vcs-secret-access"/);
  // Only people who do not have it yet are offered, and never the owner.
  assert.match(block, /<option value="carol"/);
  assert.doesNotMatch(block, /<option value="bob"/);
  assert.doesNotMatch(block, /<option value="alice"/);
});

test('a repository with no protected paths says how to add one', async () => {
  const {block} = await settings({secrets: {can_manage: true, paths: [], access: []}});
  assert.match(block, /skald secrets protect/);
  assert.match(block, /Only you and the server owner can receive these secrets/);
});

test('a manager who does not own the repository cannot change secret access', async () => {
  const {page, block} = await settings({secrets: {can_manage: false, paths: ['.env'], access: [['bob', 'bob']]}});
  assert.equal(block, '');
  assert.doesNotMatch(page, /vcs-secret-access/);
  // The rest of the settings tab is still there.
  assert.match(page, /<h2>Access<\/h2>/);
});
