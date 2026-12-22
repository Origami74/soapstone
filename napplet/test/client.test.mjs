import { test } from 'node:test';
import assert from 'node:assert/strict';
import { forgetSettings, profileStore, readBlob, soapstoneClient } from '../src/client.js';
import { noteBlob } from './helpers.mjs';

const ok = (value) => ({ result: { content: [{ type: 'text', text: JSON.stringify(value) }] } });
const unauthorized = { error: { code: -32044, message: 'Authorization Required' } };

test('authorizes once when the server asks, then sends again', async () => {
  let authorized = false;
  let asks = 0;
  let sent = 0;
  const client = soapstoneClient({ cvm: {
    request: async (_server, message, options) => {
      sent++;
      assert.equal(message.method, 'tools/call');
      assert.ok(options.timeoutMs);
      return authorized ? ok([message.params.name]) : unauthorized;
    },
    authorize: async () => { asks++; await new Promise((r) => setTimeout(r, 5)); authorized = true; },
  } }, {});
  assert.deepEqual(await Promise.all([client.call('box_list'), client.call('tag_list')]), [['box_list'], ['tag_list']]);
  assert.equal(asks, 1);
  assert.equal(sent, 4);
});

test('a refusal is not retried for ever, and a timeout is not resent', async () => {
  let sent = 0;
  const refused = soapstoneClient({ cvm: { request: async () => { sent++; return unauthorized; }, authorize: async () => {} } }, {});
  await assert.rejects(refused.call('box_list'), /Authorization Required/);
  assert.equal(sent, 2);
  sent = 0;
  const slow = soapstoneClient({ cvm: { request: async () => { sent++; throw new Error('relay timeout'); }, authorize: async () => {} } }, {});
  await assert.rejects(slow.call('acl_set', {}), /relay timeout/);
  assert.equal(sent, 1);
});

test('asks the shell for the blob the note names, and checks it', async () => {
  const { blob, sha256, key } = noteBlob('hi');
  const urls = [];
  const napplet = { resource: { bytes: async (url) => { urls.push(url); return new Blob([blob]); } } };
  assert.equal(await readBlob(napplet, { sha256, key }, ['b.example']), 'hi');
  assert.equal(urls[0], `blossom:sha256:${sha256}?xs=b.example`);
  await assert.rejects(readBlob(napplet, { sha256: 'f'.repeat(64), key }, []), /not the blob/);
});

test('settings an earlier version kept are emptied', async () => {
  const me = 'a'.repeat(64);
  const kept = [];
  const napplet = {
    local: { publish: async (e) => { kept.unshift({ ...e, pubkey: me }); return { ok: true }; } },
    relay: { query: async () => kept.slice(0, 1).map((event) => ({ event })), publish: () => assert.fail('published') },
  };
  await forgetSettings(napplet, me);
  assert.equal(kept.length, 0, 'wrote with nothing to remove');
  kept.push({ kind: 30078, pubkey: me, created_at: 4e9, content: '{"address":"npub1x"}' });
  await forgetSettings(napplet, me);
  assert.deepEqual([kept[0].content, kept[0].created_at], ['', 4e9 + 1]);
  await forgetSettings(napplet, me);
  assert.equal(kept.length, 2);
});

test('search takes local and search-relay answers and filters them', async () => {
  const profile = (c, name) => ({ event: { kind: 0, pubkey: c.repeat(64), created_at: 1, content: JSON.stringify({ name }) } });
  const relays = [];
  const napplet = { relay: {
    query: async () => [profile('a', 'joanna')],
    subscribe: (_filter, onEvent, _eose, options) => {
      relays.push(options?.relay);
      if (options?.relay) setTimeout(() => { onEvent(profile('b', 'Joe')); onEvent(profile('c', 'mallory')); }, 5);
      return { close() {} };
    },
  } };
  const store = profileStore(napplet, ['wss://search.example'], () => {});
  let results = [];
  await store.search('jo', (keys) => { results = keys; }, 30);
  assert.deepEqual(results.sort(), ['a'.repeat(64), 'b'.repeat(64)]);
  assert.deepEqual(relays, [undefined, 'wss://search.example']);
});
