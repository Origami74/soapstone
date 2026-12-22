import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

export const noteBlobScript = fileURLToPath(new URL('../../skills/soapstone-contextvm/note-blob.mjs', import.meta.url));

/** A blob made by the reference script. */
export function noteBlob(text) {
  const dir = mkdtempSync(join(tmpdir(), 'soapstone-blob-'));
  writeFileSync(join(dir, 'note.md'), text);
  const ref = JSON.parse(execFileSync('node', [noteBlobScript, 'encrypt', join(dir, 'note.md'), join(dir, 'note.blob')]));
  return { ...ref, blob: new Uint8Array(readFileSync(join(dir, 'note.blob'))) };
}
