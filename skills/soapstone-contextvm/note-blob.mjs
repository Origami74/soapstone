// Soapstone blob format: 0x01 | 12-byte nonce | AES-256-GCM ciphertext and tag.
//   node note-blob.mjs encrypt note.md note.blob    prints {"sha256","key"}
//   NOTE_KEY=<hex> node note-blob.mjs decrypt <sha256> note.blob
import { createCipheriv, createDecipheriv, createHash, randomBytes } from 'node:crypto';
import { readFileSync, writeFileSync } from 'node:fs';

const sha256 = (data) => createHash('sha256').update(data).digest('hex');
const [mode, a, b] = process.argv.slice(2);

if (mode === 'encrypt') {
  const text = readFileSync(a, 'utf8').normalize('NFC');
  const key = randomBytes(32);
  const nonce = randomBytes(12);
  const cipher = createCipheriv('aes-256-gcm', key, nonce);
  const sealed = Buffer.concat([cipher.update(text, 'utf8'), cipher.final()]);
  const blob = Buffer.concat([Buffer.from([1]), nonce, sealed, cipher.getAuthTag()]);
  writeFileSync(b, blob, { flag: 'wx' });
  console.log(JSON.stringify({ sha256: sha256(blob), key: key.toString('hex') }));
} else if (mode === 'decrypt') {
  const blob = readFileSync(b);
  if (sha256(blob) !== a) throw new Error('not the blob the note names');
  if (blob.length < 29 || blob[0] !== 1) throw new Error('unknown format');
  const key = Buffer.from(process.env.NOTE_KEY, 'hex');
  const decipher = createDecipheriv('aes-256-gcm', key, blob.subarray(1, 13));
  decipher.setAuthTag(blob.subarray(-16));
  const plain = Buffer.concat([decipher.update(blob.subarray(13, -16)), decipher.final()]);
  // Someone else wrote this: keep control characters away from the terminal.
  process.stdout.write(plain.toString('utf8').replace(/[\x00-\x08\x0b-\x1f\x7f-\x9f]/g, '\uFFFD'));
} else {
  throw new Error('usage: encrypt <in> <out> | decrypt <sha256> <blob>');
}
