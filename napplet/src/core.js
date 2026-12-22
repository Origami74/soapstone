// Pure logic: keys, server addresses, the note blob format, untrusted text,
// profiles and the rules for changing who has access. No DOM, no shell.

const CHARSET = 'qpzry9x8gf2tvdw0s3jn54khce6mua7l';
const GENERATORS = [0x3b6a57b2, 0x26508e6d, 0x1ea119fa, 0x3d4233dd, 0x2a1462b3];
export const ROLES = ['owner', 'poster', 'reader'];
/** Far above the server's 256 KiB note limit; stops a runaway download. */
export const MAX_BLOB_BYTES = 1024 * 1024;

function polymod(values) {
  let chk = 1;
  for (const v of values) {
    const top = chk >>> 25;
    chk = ((chk & 0x1ffffff) << 5) ^ v;
    for (let i = 0; i < 5; i++) if ((top >>> i) & 1) chk ^= GENERATORS[i];
  }
  return chk;
}

function hrpExpand(hrp) {
  const codes = [...hrp].map((c) => c.charCodeAt(0));
  return [...codes.map((c) => c >> 5), 0, ...codes.map((c) => c & 31)];
}

function convertBits(data, from, to, pad) {
  let acc = 0;
  let bits = 0;
  const out = [];
  const max = (1 << to) - 1;
  for (const value of data) {
    acc = ((acc << from) | value) & 0xffffff;
    bits += from;
    while (bits >= to) {
      bits -= to;
      out.push((acc >> bits) & max);
    }
  }
  if (pad) {
    if (bits) out.push((acc << (to - bits)) & max);
  } else if (bits >= from || ((acc << (to - bits)) & max)) {
    throw new Error('bad bech32 padding');
  }
  return out;
}

export function bech32Encode(hrp, bytes) {
  const words = convertBits(bytes, 8, 5, true);
  const mod = polymod([...hrpExpand(hrp), ...words, 0, 0, 0, 0, 0, 0]) ^ 1;
  const check = [0, 1, 2, 3, 4, 5].map((i) => (mod >> (5 * (5 - i))) & 31);
  return hrp + '1' + [...words, ...check].map((w) => CHARSET[w]).join('');
}

export function bech32Decode(text) {
  if (typeof text !== 'string' || text.length > 2000) throw new Error('not bech32');
  const lower = text.toLowerCase();
  if (text !== lower && text !== text.toUpperCase()) throw new Error('mixed-case bech32');
  const sep = lower.lastIndexOf('1');
  if (sep < 1 || sep + 7 > lower.length) throw new Error('not bech32');
  const hrp = lower.slice(0, sep);
  const words = [...lower.slice(sep + 1)].map((c) => CHARSET.indexOf(c));
  if (words.includes(-1) || polymod([...hrpExpand(hrp), ...words]) !== 1) {
    throw new Error('bad checksum: check for a typo');
  }
  return { hrp, bytes: Uint8Array.from(convertBits(words.slice(0, -6), 5, 8, false)) };
}

export function bytesToHex(bytes) {
  return [...bytes].map((b) => b.toString(16).padStart(2, '0')).join('');
}

export function hexToBytes(hex) {
  if (typeof hex !== 'string' || !/^([0-9a-fA-F]{2})*$/.test(hex)) throw new Error('not hex');
  return Uint8Array.from({ length: hex.length / 2 }, (_, i) => parseInt(hex.substr(2 * i, 2), 16));
}

export const isHex64 = (s) => typeof s === 'string' && /^[0-9a-f]{64}$/.test(s);
export const npubEncode = (hex) => bech32Encode('npub', hexToBytes(hex));

export function shortNpub(hex) {
  const npub = npubEncode(hex);
  return `${npub.slice(0, 12)}…${npub.slice(-6)}`;
}

/** `npub1…`, `nprofile1…` or 64 hex, with or without `nostr:`. */
export function parsePubkey(input) {
  const text = String(input ?? '').trim().replace(/^nostr:/i, '');
  if (/^[0-9a-fA-F]{64}$/.test(text)) return { pubkey: text.toLowerCase(), relays: [] };
  const { hrp, bytes } = bech32Decode(text);
  if (hrp === 'npub' && bytes.length === 32) return { pubkey: bytesToHex(bytes), relays: [] };
  if (hrp !== 'nprofile') throw new Error(hrp === 'nsec' ? 'that is a SECRET key: never paste it' : 'expected an npub or nprofile');
  let pubkey = null;
  const relays = [];
  for (let i = 0; i + 2 <= bytes.length; ) {
    const type = bytes[i];
    const value = bytes.subarray(i + 2, i + 2 + bytes[i + 1]);
    if (value.length !== bytes[i + 1]) throw new Error('broken nprofile');
    i += 2 + value.length;
    if (type === 0 && value.length === 32) pubkey = bytesToHex(value);
    if (type === 1) relays.push(new TextDecoder().decode(value));
  }
  if (!pubkey) throw new Error('nprofile without a key');
  return { pubkey, relays };
}

export function parseRelays(text) {
  const out = [];
  for (const line of String(text ?? '').split(/[\s,]+/).filter(Boolean)) {
    let url;
    try {
      url = new URL(line);
    } catch {
      throw new Error(`not a relay URL: ${line}`);
    }
    if (url.protocol !== 'wss:' && url.protocol !== 'ws:') throw new Error(`a relay URL starts with wss://: ${line}`);
    if (!out.includes(line)) out.push(line);
  }
  return out;
}

export function serverRef(address, relayText) {
  const { pubkey, relays } = parsePubkey(address);
  return { pubkey, relays: [...new Set([...relays, ...parseRelays(relayText)])].slice(0, 8) };
}

/** The shell's `xs=` hint takes an https host, without a path. */
export function parseBlossomServers(text) {
  const out = [];
  for (const item of String(text ?? '').split(/[\s,]+/).filter(Boolean)) {
    const url = new URL(item.includes('://') ? item : `https://${item}`);
    if (url.protocol !== 'https:') throw new Error(`the phone only fetches from https:// Blossom servers: ${item}`);
    if (url.pathname !== '/' || url.search || url.username) throw new Error(`give just the host, without a path: ${item}`);
    if (!out.includes(url.host)) out.push(url.host);
  }
  return out.slice(0, 4);
}

/** The servers a Soapstone server names, as hints. Unusable ones are skipped. */
export function advertisedBlossom(urls) {
  const out = [];
  for (const url of Array.isArray(urls) ? urls : []) {
    if (typeof url !== 'string') continue;
    try {
      for (const host of parseBlossomServers(url)) if (!out.includes(host)) out.push(host);
    } catch {
      // Not an https host: the phone cannot fetch from it.
    }
  }
  return out.slice(0, 4);
}

export function blossomUrl(sha, servers) {
  if (!isHex64(sha)) throw new Error('the note names no valid blob');
  const hints = servers.map((s) => `xs=${encodeURIComponent(s)}`).join('&');
  return `blossom:sha256:${sha}${hints ? `?${hints}` : ''}`;
}

const MAX_NOTE_BYTES = 256 * 1024;

export async function sha256Hex(bytes) {
  return bytesToHex(new Uint8Array(await globalThis.crypto.subtle.digest('SHA-256', bytes)));
}

/** Format: `0x01 | nonce(12) | AES-256-GCM ciphertext and tag`. */
export async function decryptBlob(blob, sha, keyHex) {
  if (blob.length > MAX_BLOB_BYTES) throw new Error('the blob is too large');
  if ((await sha256Hex(blob)) !== sha) throw new Error('the downloaded file is not the blob the note names');
  if (blob.length < 29 || blob[0] !== 1) throw new Error('unknown note format');
  const raw = hexToBytes(keyHex);
  if (raw.length !== 32) throw new Error('bad note key');
  const { subtle } = globalThis.crypto;
  let plain;
  try {
    const key = await subtle.importKey('raw', raw, 'AES-GCM', false, ['decrypt']);
    plain = await subtle.decrypt({ name: 'AES-GCM', iv: blob.subarray(1, 13) }, key, blob.subarray(13));
  } catch {
    throw new Error('the note could not be decrypted');
  } finally {
    raw.fill(0);
  }
  return new TextDecoder('utf-8', { fatal: true }).decode(plain);
}

/** The other direction of [decryptBlob]: a new key for every blob. */
export async function encryptNote(text) {
  const plain = new TextEncoder().encode(text);
  if (plain.length > MAX_NOTE_BYTES) throw new Error('the note is too long (256 KiB at most)');
  const { subtle } = globalThis.crypto;
  const raw = globalThis.crypto.getRandomValues(new Uint8Array(32));
  const nonce = globalThis.crypto.getRandomValues(new Uint8Array(12));
  const key = await subtle.importKey('raw', raw, 'AES-GCM', false, ['encrypt']);
  const sealed = new Uint8Array(await subtle.encrypt({ name: 'AES-GCM', iv: nonce }, key, plain));
  const blob = new Uint8Array(13 + sealed.length);
  blob[0] = 1;
  blob.set(nonce, 1);
  blob.set(sealed, 13);
  const hex = bytesToHex(raw);
  raw.fill(0);
  return { blob, sha256: await sha256Hex(blob), key: hex };
}

/** A note and its tags as typed, ready to send. */
export function checkDraft(text, tagText) {
  const body = String(text ?? '').replace(/\r\n?/g, '\n').normalize('NFC');
  if (!body.trim()) throw new Error('the note is empty');
  const tags = [...new Set(String(tagText ?? '').toLowerCase().split(/[\s,#]+/).filter(Boolean))];
  for (const tag of tags) {
    if (!/^[a-z0-9-]{1,32}$/.test(tag)) throw new Error(`a tag is up to 32 of a-z, 0-9 and "-": ${tag.slice(0, 40)}`);
  }
  if (tags.length > 10) throw new Error('10 tags at most');
  return { body, tags };
}

/** The host of an https URL, or ''. */
export function httpsHost(url) {
  try {
    const parsed = new URL(url);
    return parsed.protocol === 'https:' ? parsed.host : '';
  } catch {
    return '';
  }
}

// Controls, bidirectional overrides, invisible separators and Unicode tags.
const HIDDEN = /[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f\u061c\u200b\u200e\u200f\u2028-\u202e\u2060-\u2069\ufeff]|\udb40[\udc00-\udc7f]/g;

/** Shows hidden characters as `⟨U+202E⟩`, for note text. */
export function revealHidden(text) {
  return String(text)
    .replace(/\r\n?/g, '\n')
    .replace(HIDDEN, (c) => `⟨U+${c.codePointAt(0).toString(16).toUpperCase().padStart(4, '0')}⟩`);
}

/** One line of someone else's text, for names, tags and labels. */
export function cleanLine(value, max = 80) {
  if (typeof value !== 'string') return '';
  const line = value.slice(0, max * 4).replace(HIDDEN, '').replace(/\s+/g, ' ').trim();
  return line.length > max ? `${line.slice(0, max - 1)}…` : line;
}

export function pictureUrl(value) {
  if (typeof value !== 'string' || value.length > 2048) return '';
  return /^(https:\/\/|blossom:)/i.test(value) ? value : '';
}

export function parseProfile(event) {
  let data;
  try {
    data = JSON.parse(event.content);
  } catch {
    return null;
  }
  if (!data || typeof data !== 'object') return null;
  const handle = cleanLine(data.name);
  const name = cleanLine(data.display_name) || cleanLine(data.displayName) || handle;
  return { name, handle, nip05: cleanLine(data.nip05), picture: pictureUrl(data.picture), at: event.created_at };
}

export function matchProfile(profile, query) {
  const q = query.toLowerCase();
  return [profile.name, profile.handle, profile.nip05].some((v) => v.toLowerCase().includes(q));
}

/** Lists from `acl_get` or `acl_set`, as hex keys. */
export function parseAcl(result) {
  const list = (items) => {
    if (!Array.isArray(items)) throw new Error('the server sent no access lists');
    return items.map((item) => parsePubkey(item).pubkey);
  };
  return { owner: list(result.owners), poster: list(result.posters), reader: list(result.readers) };
}

/**
 * What removing `role` from `pubkey` means. `me` is the signed-in user.
 * The server also keeps the last owner; this says why before asking.
 */
export function planRemoval(acl, me, pubkey, role) {
  if (!ROLES.includes(role) || !acl[role].includes(pubkey)) return { allowed: false, reason: 'They do not have that role any more.' };
  if (role === 'owner' && acl.owner.filter((k) => k !== pubkey).length === 0) {
    return { allowed: false, reason: 'This is the last owner. Add another owner first.' };
  }
  const self = pubkey === me;
  const lastRole = ROLES.every((r) => r === role || !acl[r].includes(pubkey));
  const effects = [];
  if (self && role === 'owner') effects.push('You will no longer be able to manage this box.');
  if (self && lastRole) effects.push('You will lose all access to this box.');
  return { allowed: true, self, lastRole, effects, change: { remove: [{ pubkey: npubEncode(pubkey), role }] } };
}

export function planAdd(acl, me, pubkey, role) {
  if (!ROLES.includes(role) || !isHex64(pubkey)) return { allowed: false, reason: 'Pick a person and a role.' };
  if (acl[role].includes(pubkey)) return { allowed: false, reason: `Already a ${role}.` };
  return { allowed: true, confirm: role === 'owner', change: { add: [{ pubkey: npubEncode(pubkey), role }] } };
}

export class ToolError extends Error {}

/** The JSON a Soapstone tool returned, from an MCP `tools/call` result. */
export function toolResult(result) {
  const text = result?.content?.find?.((c) => c?.type === 'text')?.text;
  if (typeof text !== 'string') throw new ToolError('the server sent an empty answer');
  if (result.isError) throw new ToolError(cleanLine(text, 200));
  try {
    return JSON.parse(text);
  } catch {
    throw new ToolError('the server sent an unreadable answer');
  }
}
