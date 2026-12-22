// Everything that goes through the shell: the Soapstone server over NAP-CVM,
// note blobs, profiles and remembered settings. `napplet` is window.napplet.
import { advertisedBlossom, blossomUrl, decryptBlob, encryptNote, httpsHost, isHex64, matchProfile, MAX_BLOB_BYTES, parseProfile, toolResult, ToolError } from './core.js';

/**
 * Encrypts, uploads and posts. The shell uploads to the user's own Blossom
 * servers, so one of them must be a server Soapstone fetches from.
 */
export async function postNote(napplet, client, { box, body, tags, replyTo }) {
  if (!napplet.upload) throw new Error('this shell cannot upload, so notes cannot be written here');
  const readable = advertisedBlossom((await client.call('server_info'))?.blossom_servers);
  const { blob, sha256, key } = await encryptNote(body);
  const type = 'application/octet-stream';
  const sent = await napplet.upload.upload({ data: new Blob([blob], { type }), mimeType: type, rail: 'blossom' });
  if (!sent?.ok) throw new Error(`the upload failed: ${String(sent?.error ?? 'no reason given').slice(0, 120)}`);
  if (sent.sha256 !== sha256) throw new Error('the Blossom server stored something else');
  const hosts = [sent.url, ...(sent.fallbackUrls ?? [])].map(httpsHost).filter(Boolean);
  if (!hosts.some((h) => readable.includes(h))) {
    throw new Error(`uploaded to ${hosts.join(', ') || 'nowhere'}, but the Soapstone server reads only from ${readable.join(', ')}: add one of these to your Blossom servers`);
  }
  const args = { box, blob: { sha256, key }, tags };
  if (replyTo) args.reply_to = replyTo;
  return client.call('note_post', args);
}

export const SETTINGS_KIND = 30078;
export const SETTINGS_D = 'soapstone-napplet';
/** A large page does not fit in one Nostr event, and the shell has no oversized transfer. */
export const PAGE_SIZE = 20;
const UNAUTHORIZED = -32044;

export function soapstoneClient(napplet, server) {
  let authorizing = null;
  let requestId = 0;
  // Myco refuses an id it has seen in this window, also from before a reload.
  const run = Array.from(globalThis.crypto.getRandomValues(new Uint8Array(6)), (b) => b.toString(16).padStart(2, '0')).join('');

  const authorize = () => {
    authorizing ??= napplet.cvm.authorize(server).finally(() => { authorizing = null; });
    return authorizing;
  };

  const send = (name, args) => napplet.cvm.request(
    server,
    { jsonrpc: '2.0', id: `soapstone-${run}-${++requestId}`, method: 'tools/call', params: { name, arguments: args } },
    { timeoutMs: 45000 },
  );

  async function call(name, args = {}) {
    let reply = await send(name, args);
    if (reply?.error?.code === UNAUTHORIZED) {
      // Refused before it ran, so sending it again is safe.
      await authorize();
      reply = await send(name, args);
    }
    if (!reply) throw new ToolError('no answer from the server');
    if (reply.error) throw new ToolError(String(reply.error.message ?? 'the server refused the request').slice(0, 200));
    return toolResult(reply.result);
  }

  return { call };
}

/** Fetches, checks and decrypts one blob. The key is not kept. */
export async function readBlob(napplet, ref, servers) {
  const file = await napplet.resource.bytes(blossomUrl(ref.sha256, servers));
  if (file.size > MAX_BLOB_BYTES) throw new Error('the blob is too large');
  return decryptBlob(new Uint8Array(await file.arrayBuffer()), ref.sha256, ref.key);
}

export async function loadSettings(napplet, me) {
  if (!me || !napplet.relay) return null;
  const found = await napplet.relay.query({ kinds: [SETTINGS_KIND], authors: [me], '#d': [SETTINGS_D], limit: 1 });
  const events = found.map((item) => item.event ?? item)
    .filter((e) => e.pubkey === me && e.kind === SETTINGS_KIND)
    .sort((a, b) => b.created_at - a.created_at);
  try {
    const data = JSON.parse(events[0].content);
    return typeof data?.address === 'string' ? data : null;
  } catch {
    return null;
  }
}

/** Kept on this phone only (NAP-LOCAL): nothing is published. */
export async function saveSettings(napplet, settings) {
  if (!napplet.local) throw new Error('this shell cannot keep settings');
  const result = await napplet.local.publish({
    kind: SETTINGS_KIND,
    created_at: Math.floor(Date.now() / 1000),
    tags: [['d', SETTINGS_D]],
    content: JSON.stringify(settings),
  });
  if (!result.ok) throw new Error(result.error || 'the settings were not saved');
}

/**
 * Kind 0 lookups. The local relay and the user's relays are asked first, then
 * the search relays, through subscriptions so late answers still arrive.
 */
export function profileStore(napplet, searchRelays, onChange) {
  const known = new Map();
  const asked = new Set();
  let stopSearch = () => {};

  function take(item) {
    const event = item?.event ?? item;
    if (event?.kind !== 0 || !isHex64(event.pubkey)) return null;
    const profile = parseProfile(event);
    if (!profile) return null;
    const old = known.get(event.pubkey);
    if (old && old.at >= profile.at) return event.pubkey;
    known.set(event.pubkey, profile);
    onChange(event.pubkey);
    return event.pubkey;
  }

  /**
   * Listens on the pool and each search relay for a few seconds. `stop` ends it
   * early: the shell allows only 16 open streams.
   */
  function listen(filter, onEvent, ms) {
    if (!napplet.relay?.subscribe) return { done: Promise.resolve(), stop() {} };
    const subs = [undefined, ...searchRelays].map((relay) =>
      napplet.relay.subscribe(filter, onEvent, () => {}, relay ? { relay } : undefined));
    let finish;
    let timer;
    const done = new Promise((resolve) => { finish = resolve; });
    const stop = () => {
      clearTimeout(timer);
      subs.splice(0).forEach((s) => s.close());
      finish();
    };
    timer = setTimeout(stop, ms);
    return { done, stop };
  }

  async function local(filter) {
    try {
      return await napplet.relay.query(filter);
    } catch {
      return [];
    }
  }

  return {
    get: (pubkey) => known.get(pubkey),

    async need(pubkeys) {
      const authors = [...new Set(pubkeys)].filter((k) => isHex64(k) && !asked.has(k)).slice(0, 200);
      if (!authors.length || !napplet.relay) return;
      authors.forEach((k) => asked.add(k));
      (await local({ kinds: [0], authors })).forEach(take);
      const missing = authors.filter((k) => !known.has(k));
      if (missing.length) listen({ kinds: [0], authors: missing }, take, 6000);
    },

    /** Calls `onResults` with the matches so far, more than once. */
    async search(query, onResults, ms = 5000) {
      const hits = new Set();
      const report = () => onResults([...hits].filter((k) => matchProfile(known.get(k), query)));
      const add = (item) => {
        const pubkey = take(item);
        if (pubkey && !hits.has(pubkey)) {
          hits.add(pubkey);
          report();
        }
      };
      for (const [pubkey, profile] of known) if (matchProfile(profile, query)) hits.add(pubkey);
      report();
      const filter = { kinds: [0], search: query, limit: 20 };
      stopSearch();
      const listening = listen(filter, add, ms);
      stopSearch = listening.stop;
      (await local(filter)).forEach(add);
      await listening.done;
      report();
    },
  };
}
