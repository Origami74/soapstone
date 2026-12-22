// The whole app against a mock runtime and server, in the shell's sandbox.
//   MYCO_DIR=/path/to/myco node test/browser.mjs      (SHOTS=dir for screenshots)
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { join } from 'node:path';
import { npubEncode } from '../src/core.js';
import { openNapplet, sleep } from './harness.mjs';
import { noteBlob } from './helpers.mjs';

const [ME, ALICE, BOB, MALLORY, SERVER] = ['1', '2', '3', '4', '5'].map((c) => c.repeat(64));
const HOSTILE = `# Release plan

<img src=x onerror="window.parent.pwned=1">
<script>window.pwned = 1</script>

A [friendly link](javascript:window.pwned=1) and ![tracker](https://track.example/x.png).

| step | who |
|---|---|
| build | **alice** |

\`\`\`sh
echo "<b>not bold</b>"
\`\`\`

hidden \u202e direction
`;
const note = noteBlob(HOSTILE);
const attachment = noteBlob('## The attachment\n\nMore text.');
const blobs = new Map([note, attachment].map((b) => [b.sha256, b.blob]));
const profile = (pubkey, name, extra = {}) => ({ id: pubkey, pubkey, kind: 0, created_at: 1, tags: [], sig: '', content: JSON.stringify({ name, ...extra }) });
const profiles = [
  profile(ME, 'Me Myself'),
  profile(ALICE, 'Alice <img src=x onerror=alert(1)>', { nip05: 'alice@example.com', picture: 'https://pics.example/alice.png' }),
  profile(BOB, 'Bob'),
];
const searchOnly = [profile(MALLORY, 'Alina\u202e')];
const PNG = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==';

export function mockBackend() {
  const state = { uploadHost: 'elsewhere.example', authorized: false, kept: [], calls: [], resources: [], acl: { owners: [ME], posters: [BOB], readers: [ALICE] } };
  const summary = (i) => ({ untrusted_data: { author: npubEncode(i % 2 ? BOB : ALICE), box: 'project', tags: [i % 2 ? 'design' : 'human'],
    note: { id: `n${i}`, reply_to: i === 1 ? 'n0' : null, created_at: 1790000000 + i, sha256: note.sha256, size: note.blob.length, bidi_warning: true } } });
  const npubs = (l) => l.map(npubEncode);
  const acl = () => ({ owners: npubs(state.acl.owners), posters: npubs(state.acl.posters), readers: npubs(state.acl.readers) });
  const hex = new Map([ME, ALICE, BOB, MALLORY].map((k) => [npubEncode(k), k]));
  const tools = {
    note_post: () => ({ id: 'new', created_at: 1, bidi_warning: false }),
    server_info: () => ({ blossom_servers: ['https://blossom.example.com'] }),
    box_list: () => [{ name: 'project', roles: ['owner'], created_at: 1 }, { name: 'inbox', roles: ['poster'], created_at: 1 }],
    tag_list: () => ({ untrusted_data: { box: 'project', tags: [{ name: 'design', description: '<b>Decisions</b> about design', described_by: npubEncode(ALICE), owner: true, locked: true }, { name: 'human', description: null, described_by: null, owner: false, locked: false }] } }),
    note_list: ({ tag, after, limit }) => {
      const all = Array.from({ length: 30 }, (_, i) => summary(i)).filter((n) => !tag || n.untrusted_data.tags.includes(tag));
      const from = after ?? 0;
      return { notes: all.slice(from, from + limit), next: from + limit < all.length ? from + limit : null };
    },
    note_get: ({ id }) => ({ untrusted_data: { author: npubEncode(ALICE), box: 'project', tags: ['design'],
      note: { id, reply_to: null, created_at: 1790000000, bidi_warning: true, blob: { sha256: note.sha256, key: note.key }, attachments: [{ sha256: attachment.sha256, key: attachment.key }] } } }),
    acl_get: acl,
    acl_set: ({ add = [], remove = [] }) => {
      for (const e of remove) state.acl[`${e.role}s`] = state.acl[`${e.role}s`].filter((k) => k !== hex.get(e.pubkey));
      for (const e of add) state.acl[`${e.role}s`].push(hex.get(e.pubkey));
      return acl();
    },
  };

  async function backend(msg, deliver) {
    const reply = (fields) => deliver({ type: `${msg.type}.result`, id: msg.id, ...fields });
    const events = (filters) => {
      const [f] = [filters].flat();
      if (f.kinds?.[0] === 30078) return state.kept;
      if (f.search) return profiles.filter((p) => p.content.toLowerCase().includes(f.search.toLowerCase()));
      return profiles.filter((p) => f.authors?.includes(p.pubkey));
    };
    switch (msg.type) {
      case 'identity.getPublicKey': return reply({ pubkey: ME });
      case 'identity.getFollows': return reply({ pubkeys: [ALICE] });
      case 'theme.get': return;
      case 'relay.query': return reply({ events: events(msg.filters).map((event) => ({ event })) });
      case 'relay.subscribe': {
        const [f] = [msg.filters].flat();
        const found = msg.relay && f.search ? searchOnly : events(msg.filters);
        for (const event of found) await deliver({ type: 'relay.event', subId: msg.subId, result: { event } });
        return deliver({ type: 'relay.eose', subId: msg.subId });
      }
      case 'relay.close': return;
      case 'local.publish': {
        const event = { ...msg.event, id: 'k', pubkey: ME, sig: '' };
        state.kept = [event];
        return reply({ ok: true, event, eventId: 'k' });
      }
      case 'resource.bytes': {
        state.resources.push(msg.url);
        const sha = /^blossom:sha256:([0-9a-f]{64})/.exec(msg.url)?.[1];
        if (sha) return reply({ blobBase64: Buffer.from(blobs.get(sha)).toString('base64'), mime: 'application/octet-stream' });
        return reply({ blobBase64: PNG, mime: 'image/png' });
      }
      case 'upload.upload': {
        const bytes = Buffer.from(msg.request.dataBase64, 'base64');
        const sha256 = createHash('sha256').update(bytes).digest('hex');
        blobs.set(sha256, bytes);
        return reply({ result: { ok: true, status: 'complete', sha256, url: `https://${state.uploadHost}/${sha256}`, fallbackUrls: [] } });
      }
      case 'cvm.authorize':
        state.authorized = true;
        return reply({ expiresAt: 2000000000 });
      case 'cvm.request': {
        const { id, params } = msg.message;
        if (!state.authorized) return reply({ server: msg.server, message: { jsonrpc: '2.0', id, error: { code: -32044, message: 'Authorization Required' } } });
        state.calls.push([params.name, params.arguments]);
        const value = tools[params.name](params.arguments);
        return reply({ server: msg.server, message: { jsonrpc: '2.0', id, result: { content: [{ type: 'text', text: JSON.stringify(value) }] } } });
      }
      case 'link.open': return reply({ status: 'opened' });
      default: throw new Error(`the mock has no ${msg.type}`);
    }
  }
  return { state, backend };
}

async function main() {
  const { state, backend } = mockBackend();
  const app = await openNapplet(backend);
  const shots = process.env.SHOTS;
  const shot = async (name) => shots && app.screenshot(join(shots, `${name}.png`));
  const changes = () => state.calls.filter(([n]) => n === 'acl_set').map(([, a]) => a);
  const step = (name) => console.log(`ok - ${name}`);
  try {
    // Settings, then authorization on the first call.
    await app.sees('Server address');
    await shot('settings');
    await app.type('input[type=text]', 'nsec1vl029mgpspedva04g90vltkh6fvh240zqtv9k0t9af8935ke9laqsnlfe5');
    await app.click('Save and connect');
    await app.sees('SECRET key');
    await app.type('input[type=text]', npubEncode(SERVER));
    await app.type('textarea', 'wss://relay.example.com');
    await app.click('Save and connect');
    await app.sees('project');
    await app.sees('inbox');
    assert.ok(state.authorized);
    assert.equal(JSON.parse(state.kept[0].content).address, npubEncode(SERVER));
    assert.ok(!app.sent.some((m) => m.type === 'relay.publish'), 'published something');
    step('settings are checked and kept, the session is authorized, boxes are listed');
    await shot('boxes');

    await app.click('inbox');
    await app.sees('No description');
    await app.click('Notes');
    await app.sees('only owners and readers can read');
    await app.escape();
    await app.click('project');
    await app.sees('Load newer notes');
    assert.equal(await app.evaluate("document.querySelectorAll('.row.note').length"), 20);
    await shot('notes');
    await app.click('Load newer notes');
    await app.until("document.querySelectorAll('.row.note').length === 30");
    await app.type('select[aria-label=Tag]', 'design');
    await app.until("document.querySelectorAll('.row.note').length === 15");
    assert.ok(state.calls.some(([n, a]) => n === 'note_list' && a.tag === 'design' && a.limit === 20));
    step('notes page and filter by tag');

    await app.click('Tags');
    await app.sees('<b>Decisions</b> about design');
    await shot('tags');
    step('tag descriptions are plain text');

    await app.click('Notes');
    await app.evaluate("document.querySelector('.row.note').click()");
    await app.sees('Release plan');
    await app.sees('<script>window.pwned = 1</script>');
    await app.sees('⟨U+202E⟩');
    await sleep(300);
    assert.equal(await app.evaluate("document.querySelectorAll('main img:not(.avatar img), main script, main iframe, main a').length"), 0);
    assert.equal(await app.evaluate('window.pwned ?? null'), null);
    assert.equal(await app.evaluate("fetch('https://example.com').then(() => 'loaded', () => 'blocked')"), 'blocked');
    assert.ok(!state.resources.some((u) => u.includes('track.example')), 'loaded an image from a note');
    assert.ok(state.resources.some((u) => u.startsWith(`blossom:sha256:${note.sha256}`)));
    assert.ok(!(await app.evaluate(`document.body.innerHTML.includes('${note.key}')`)));
    await shot('note');
    await app.click('friendly link');
    await app.sees('javascript:window.pwned=1');
    await app.click('Cancel');
    await app.click('Attachment 1');
    await app.sees('The attachment');
    await app.escape();
    await app.escape();
    await app.sees('Load newer notes').catch(() => app.sees('All tags'));
    step('a hostile note renders as text, is decrypted, and loads nothing');

    await app.click('✎ New note');
    await app.type('textarea[aria-label=Note]', 'Written on the phone');
    await app.click('Post');
    await app.sees('add one of these to your Blossom servers');
    assert.ok(!state.calls.some(([n]) => n === 'note_post'), 'posted a note the server cannot read');
    state.uploadHost = 'blossom.example.com';
    await app.click('design');
    await shot('compose');
    await app.click('Post');
    await app.sees('All tags');
    const [, posted] = state.calls.find(([n]) => n === 'note_post');
    assert.deepEqual([posted.box, posted.tags], ['project', ['human', 'design']]);
    assert.equal(posted.blob.key.length, 64);
    assert.ok(!(await app.evaluate(`document.body.innerHTML.includes('${posted.blob.key}')`)));
    step('a note is encrypted, uploaded and posted');

    await app.click('People');
    await app.sees('Owners (1)');
    await app.sees('alice@example.com');
    await app.until("!!document.querySelector('.avatar img[src^=\"blob:\"]')");
    await shot('people');

    await app.click('Remove', 0);
    await app.sees('last owner');
    assert.equal(changes().length, 0);
    step('the last owner cannot be removed');

    await app.click('Add person');
    await app.type('input[aria-label="Find a person"]', '@ali');
    await app.sees('Alina');
    await app.sees('Alice');
    await shot('search');
    assert.ok(app.sent.some((m) => m.type === 'relay.subscribe' && m.relay === 'wss://relay.nostr.band'));
    await app.click('Alina');
    await app.sees(npubEncode(MALLORY));
    await app.click('Add as owner');
    await app.sees('Add an owner?');
    await app.click('Cancel');
    assert.equal(changes().length, 0);
    await app.click('Add as owner');
    await shot('confirm-owner');
    await app.click('Add owner');
    await app.sees('Owners (2)');
    assert.deepEqual(changes()[0], { box: 'project', add: [{ pubkey: npubEncode(MALLORY), role: 'owner' }] });
    step('search by @name, and adding an owner asks first');

    await app.click('Add person');
    await app.type('input[aria-label="Find a person"]', npubEncode(BOB));
    await app.click('Add as reader');
    await app.sees('Readers (2)');
    step('a pasted npub is added');

    // Removing someone else: cancel, then confirm.
    await app.evaluate("[...document.querySelectorAll('section')][1].querySelector('button.danger').click()");
    await app.sees('Remove poster?');
    await app.click('Cancel');
    assert.equal(changes().length, 2);
    await app.evaluate("[...document.querySelectorAll('section')][1].querySelector('button.danger').click()");
    await app.sees(npubEncode(BOB));
    await app.click('Remove');
    await app.sees('Posters (0)');
    step('removal asks first');

    // Removing myself needs the box ticked.
    await app.evaluate("document.querySelector('section button.danger').click()");
    await app.sees('Remove YOURSELF');
    assert.ok(await app.evaluate("document.querySelector('dialog .actions button.danger').disabled"));
    await shot('remove-self');
    await app.evaluate("document.querySelector('dialog input[type=checkbox]').click()");
    await app.click('Remove myself');
    await app.sees('inbox');
    assert.deepEqual(changes().at(-1), { box: 'project', remove: [{ pubkey: npubEncode(ME), role: 'owner' }] });
    step('removing yourself takes a separate, explicit yes');

    await app.click('project');
    await app.click('People');
    await app.sees('Owners');
    await app.deliver({ type: 'theme.changed', theme: { colors: { background: '#000000' } } });
    await app.until("document.documentElement.dataset.theme === 'dark'");
    await shot('people-dark');
    await app.click('⚙');
    await app.sees('Server address');
    await app.escape();
    await app.sees('Owners');
    step('dark theme, settings and back');

    // Sandboxed frames report a refused fetch in the log: that one is the test's.
    const unexpected = app.errors.filter((e) => !/Content Security Policy|example\.com/.test(e));
    assert.deepEqual(unexpected, []);
    step('no script errors');
  } finally {
    app.close();
  }
}

main().catch((error) => {
  console.error(error);
  process.exit(1);
});
