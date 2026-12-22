import { test } from 'node:test';
import assert from 'node:assert/strict';
import * as core from '../src/core.js';
import { noteBlob } from './helpers.mjs';


test('decrypts what note-blob.mjs encrypts', async () => {
  for (const text of ['', '# hello\n\nünïcödé 🪨\n', 'x'.repeat(256 * 1024)]) {
    const { blob, sha256, key } = noteBlob(text);
    assert.equal(await core.decryptBlob(blob, sha256, key), text);
  }
});

test('decrypts the fixed vector of src/crypto.rs', async () => {
  const blob = core.hexToBytes('016919500eec098e91e98b39f37753b417523f6e5f1de5e24c3e27595ec8efa1a2a2de72405ce86966');
  assert.equal(await core.decryptBlob(blob, await core.sha256Hex(blob), '07'.repeat(32)), '# soapstone\n');
});

test('refuses a wrong hash, a changed byte, a wrong key, a wrong version, a huge blob', async () => {
  const { blob, sha256, key } = noteBlob('secret');
  await assert.rejects(core.decryptBlob(blob, '0'.repeat(64), key), /not the blob/);
  const changed = blob.slice();
  changed[20] ^= 1;
  await assert.rejects(core.decryptBlob(changed, sha256, key), /not the blob/);
  await assert.rejects(core.decryptBlob(changed, await core.sha256Hex(changed), key), /could not be decrypted/);
  await assert.rejects(core.decryptBlob(blob, sha256, '1'.repeat(64)), /could not be decrypted/);
  const version = blob.slice();
  version[0] = 2;
  await assert.rejects(core.decryptBlob(version, await core.sha256Hex(version), key), /unknown note format/);
  await assert.rejects(core.decryptBlob(new Uint8Array(core.MAX_BLOB_BYTES + 1), sha256, key), /too large/);
});

const KEY = '7e7e9c42a91bfef19fa929e5fda1b72e0ebc1a4c1141673e2794234d86addf4e';
const NPUB = 'npub10elfcs4fr0l0r8af98jlmgdh9c8tcxjvz9qkw038js35mp4dma8qzvjptg';

test('npub and nprofile, with the NIP-19 vectors', () => {
  assert.equal(core.npubEncode(KEY), NPUB);
  assert.equal(core.parsePubkey(NPUB).pubkey, KEY);
  assert.equal(core.parsePubkey(`nostr:${NPUB}`).pubkey, KEY);
  const profile = core.parsePubkey('nprofile1qqsrhuxx8l9ex335q7he0f09aej04zpazpl0ne2cgukyawd24mayt8gpp4mhxue69uhhytnc9e3k7mgpz4mhxue69uhkg6nzv9ejuumpv34kytnrdaksjlyr9p');
  assert.equal(profile.pubkey, '3bf0c63fcb93463407af97a5e5ee64fa883d107ef9e558472c4eb9aaaefa459d');
  assert.deepEqual(profile.relays, ['wss://r.x.com', 'wss://djbas.sadkb.com']);
});

test('refuses typos and secret keys', () => {
  assert.throws(() => core.parsePubkey(NPUB.slice(0, -1) + 'q'), /checksum/);
  assert.throws(() => core.parsePubkey('nsec1vl029mgpspedva04g90vltkh6fvh240zqtv9k0t9af8935ke9laqsnlfe5'), /SECRET/);
  assert.throws(() => core.parsePubkey('alice'));
});

test('server settings', () => {
  assert.deepEqual(core.serverRef(NPUB, 'wss://a.example, wss://b.example'), { pubkey: KEY, relays: ['wss://a.example', 'wss://b.example'] });
  assert.throws(() => core.serverRef(NPUB, 'https://a.example'));
  assert.deepEqual(core.parseBlossomServers('blossom.example.com\nhttps://b.example:8443/'), ['blossom.example.com', 'b.example:8443']);
  assert.throws(() => core.parseBlossomServers('http://b.example'), /https/);
  assert.throws(() => core.parseBlossomServers('https://b.example/blobs'), /path/);
  assert.deepEqual(core.advertisedBlossom(['http://a.example', 'https://b.example/', 7, 'https://c.example/x']), ['b.example']);
  assert.equal(core.blossomUrl('a'.repeat(64), ['b.example:8443']), `blossom:sha256:${'a'.repeat(64)}?xs=b.example%3A8443`);
  assert.throws(() => core.blossomUrl('../x', []));
});

test('writing a note', async () => {
  const sealed = await core.encryptNote('# Hi');
  assert.equal(await core.decryptBlob(sealed.blob, sealed.sha256, sealed.key), '# Hi');
  assert.deepEqual(core.checkDraft('a\r\nb', '#Human, design human'), { body: 'a\nb', tags: ['human', 'design'] });
  assert.throws(() => core.checkDraft('  ', ''), /empty/);
  assert.throws(() => core.checkDraft('a', 'no_underscore'), /a-z/);
  assert.equal(core.httpsHost('https://b.example/x'), 'b.example');
  assert.equal(core.httpsHost('blossom:sha256:ab'), '');
});

test('other people\'s text', () => {
  assert.equal(core.cleanLine('a\u202egnp.exe\nb\u0007\u200b'), 'agnp.exe b');
  assert.equal(core.cleanLine({ toString: () => 'x' }), '');
  assert.equal(core.cleanLine('n'.repeat(200)).length, 80);
  assert.equal(core.revealHidden('a\u202eb\r\n\tc\u{e0041}'), 'a⟨U+202E⟩b\n\tc⟨U+E0041⟩');
  const profile = core.parseProfile({ content: JSON.stringify({ name: 'jo', display_name: 'Jo\u202e', picture: 'javascript:alert(1)' }), created_at: 1 });
  assert.equal(profile.name, 'Jo');
  assert.equal(profile.picture, '');
  assert.ok(core.matchProfile(profile, 'JO'));
  assert.equal(core.parseProfile({ content: 'not json' }), null);
});

const ME = 'a'.repeat(64);
const OTHER = 'b'.repeat(64);

test('the last owner cannot be removed', () => {
  const plan = core.planRemoval({ owner: [ME], poster: [], reader: [] }, ME, ME, 'owner');
  assert.equal(plan.allowed, false);
  assert.match(plan.reason, /last owner/);
});

test('removing yourself says what it costs', () => {
  const acl = { owner: [ME, OTHER], poster: [], reader: [] };
  const plan = core.planRemoval(acl, ME, ME, 'owner');
  assert.equal(plan.self, true);
  assert.equal(plan.effects.length, 2);
  assert.deepEqual(plan.change, { remove: [{ pubkey: core.npubEncode(ME), role: 'owner' }] });
  assert.equal(core.planRemoval(acl, ME, OTHER, 'owner').self, false);
  assert.equal(core.planRemoval(acl, ME, OTHER, 'reader').allowed, false);
});

test('adding an owner is confirmed, a reader is not', () => {
  const acl = { owner: [ME], poster: [], reader: [] };
  assert.equal(core.planAdd(acl, ME, OTHER, 'owner').confirm, true);
  assert.equal(core.planAdd(acl, ME, OTHER, 'reader').confirm, false);
  assert.equal(core.planAdd(acl, ME, ME, 'owner').allowed, false);
  assert.equal(core.planAdd(acl, ME, OTHER, 'admin').allowed, false);
});

test('tool results', () => {
  assert.deepEqual(core.toolResult({ content: [{ type: 'text', text: '[1]' }] }), [1]);
  assert.throws(() => core.toolResult({ isError: true, content: [{ type: 'text', text: 'box not found' }] }), /box not found/);
  assert.throws(() => core.toolResult({ content: [] }), core.ToolError);
  assert.throws(() => core.parseAcl({ owners: ['junk'], posters: [], readers: [] }));
});
