// The app against a real Soapstone server, a local relay and Blossom
// (`nak serve --blossom`), with real tool results and note blobs. The shell is
// the harness: its `cvm.request` calls the server with the user's own key
// through the ContextVM SDK, so CEP-75 authorization is not covered here.
//
//   MYCO_DIR=… SOAPSTONE_BIN=… SDK_DIR=/path/to/node_modules node test/e2e.mjs
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { createRequire } from 'node:module';
import { mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { npubEncode } from '../src/core.js';
import { openNapplet, sleep } from './harness.mjs';
import { noteBlobScript } from './helpers.mjs';

const { SDK_DIR, SOAPSTONE_BIN = 'soapstone' } = process.env;
if (!SDK_DIR) throw new Error('set SDK_DIR to a node_modules with @contextvm/sdk');
const load = (path) => import(pathToFileURL(join(SDK_DIR, path)).href);
const { NostrClientTransport, ApplesauceRelayPool, PrivateKeySigner, EncryptionMode } = await load('@contextvm/sdk/dist/esm/index.js');
const { Client } = await load('@modelcontextprotocol/sdk/dist/esm/client/index.js');

const dir = mkdtempSync(join(tmpdir(), 'soapstone-e2e-'));
const port = 20000 + Math.floor(Math.random() * 20000);
const relay = `ws://127.0.0.1:${port}`;
const blossom = `http://127.0.0.1:${port}`;
const nak = (...args) => execFileSync('nak', args, { stdio: ['ignore', 'pipe', 'pipe'] }).toString().trim();
const userSecret = nak('key', 'generate');
const user = nak('key', 'public', userSecret);
const friend = nak('key', 'public', nak('key', 'generate'));

const config = join(dir, 'config.yaml');
writeFileSync(config, `database: ${dir}/soapstone.db
master_key_file: ${dir}/master.key
server_key_file: ${dir}/server.key
relays: ["${relay}"]
blossom_servers: ["${blossom}"]
announce: false
`);
execFileSync(SOAPSTONE_BIN, ['admin', '--config', config, 'init', '--keys-dir', dir]);
execFileSync(SOAPSTONE_BIN, ['admin', '--config', config, 'create-box', 'demo', '--owner', user]);
const server = nak('key', 'public', readFileSync(join(dir, 'server.key'), 'utf8').trim());

const processes = [spawn('nak', ['serve', '--blossom', '--port', String(port)], { stdio: 'ignore' })];
let app;
let client;
try {
  await sleep(1500);
  processes.push(spawn(SOAPSTONE_BIN, ['serve', '--config', config], { stdio: 'ignore' }));
  await sleep(2500);

  client = new Client({ name: 'napplet-e2e', version: `1.0.${Date.now()}` });
  await client.connect(new NostrClientTransport({ signer: new PrivateKeySigner(userSecret), relayHandler: new ApplesauceRelayPool([relay]), serverPubkey: server, encryptionMode: EncryptionMode.REQUIRED }));
  const tool = async (name, args) => {
    const result = await client.callTool({ name, arguments: args });
    assert.ok(!result.isError, `${name}: ${result.content[0].text}`);
    return JSON.parse(result.content[0].text);
  };

  let count = 0;
  const upload = (text) => {
    const source = join(dir, `${++count}.md`);
    writeFileSync(source, text);
    const ref = JSON.parse(execFileSync('node', [noteBlobScript, 'encrypt', source, `${source}.blob`]));
    nak('blossom', '--server', blossom, '--sec', userSecret, 'upload', `${source}.blob`);
    return ref;
  };
  const first = await tool('note_post', { box: 'demo', tags: ['design'], blob: upload('# First note\n\nWith **bold** and a [link](https://example.com).'), attachments: [upload('## Attached')] });
  for (let i = 2; i <= 22; i++) await tool('note_post', { box: 'demo', tags: ['human'], blob: upload(`# Note ${i}`), ...(i === 2 ? { reply_to: first.id } : {}) });
  await tool('tag_describe', { box: 'demo', tag: 'design', description: 'Decisions about design' });

  app = await openNapplet(async (msg, deliver) => {
    const reply = (fields) => deliver({ type: `${msg.type}.result`, id: msg.id, ...fields });
    switch (msg.type) {
      case 'identity.getPublicKey': return reply({ pubkey: user });
      case 'identity.getFollows': return reply({ pubkeys: [] });
      case 'theme.get': case 'relay.close': return;
      case 'relay.query': return reply({ events: [] });
      case 'relay.subscribe': return deliver({ type: 'relay.eose', subId: msg.subId });
      case 'local.publish': return reply({ ok: true, event: msg.event });
      case 'resource.bytes': {
        const sha = /^blossom:sha256:([0-9a-f]{64})/.exec(msg.url)[1];
        const bytes = Buffer.from(await (await fetch(`${blossom}/${sha}`)).arrayBuffer());
        return reply({ blobBase64: bytes.toString('base64'), mime: 'application/octet-stream' });
      }
      case 'cvm.request': {
        assert.equal(msg.server.pubkey, server);
        const result = await client.callTool(msg.message.params);
        return reply({ server: msg.server, message: { jsonrpc: '2.0', id: msg.message.id, result } });
      }
      default: throw new Error(`not expected: ${msg.type}`);
    }
  });
  const step = (name) => console.log(`ok - ${name}`);

  await app.type('input[type=text]', npubEncode(server));
  await app.type('textarea', relay.replace('ws:', 'wss:'));
  await app.click('Save and connect');
  await app.click('demo');
  await app.sees('Load newer notes');
  await app.click('Load newer notes');
  await app.until("document.querySelectorAll('.row.note').length === 22");
  await app.type('select[aria-label=Tag]', 'design');
  await app.until("document.querySelectorAll('.row.note').length === 1");
  step('boxes, paging and the tag filter');

  await app.evaluate("document.querySelector('.row.note').click()");
  await app.sees('First note');
  await app.click('Attachment 1');
  await app.sees('Attached');
  await app.escape();
  await app.escape();
  step('a note and its attachment are fetched from Blossom, checked and decrypted');

  await app.click('Tags');
  await app.sees('Decisions about design');
  step('tags with descriptions');

  await app.click('People');
  await app.sees('Owners (1)');
  await app.click('Remove');
  await app.sees('last owner');
  await app.click('Add person');
  await app.type('input[aria-label="Find a person"]', npubEncode(friend));
  await app.click('Add as owner');
  await app.click('Add owner');
  await app.sees('Owners (2)');
  assert.deepEqual((await tool('acl_get', { box: 'demo' })).owners.sort(), [npubEncode(user), npubEncode(friend)].sort());
  await app.click('Add person');
  await app.type('input[aria-label="Find a person"]', npubEncode(friend));
  await app.click('Add as reader');
  await app.sees('Readers (1)');
  await app.evaluate("[...document.querySelectorAll('section')][2].querySelector('button.danger').click()");
  await app.sees('Remove reader?');
  await app.click('Remove');
  await app.sees('Readers (0)');
  step('access is added and removed on the server');

  const refused = await client.callTool({ name: 'acl_set', arguments: { box: 'demo', remove: [{ pubkey: user, role: 'owner' }, { pubkey: friend, role: 'owner' }] } });
  assert.match(refused.content[0].text, /at least one owner/);
  step('the server itself keeps the last owner');

  assert.deepEqual(app.errors, []);
} finally {
  app?.close();
  await client?.close().catch(() => {});
  for (const p of processes) p.kill();
}
process.exit(0);
