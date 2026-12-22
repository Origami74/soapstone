// Puts src/ into one self-contained index.html: a napplet is a single file.
// Sources are ES modules; imports and `export` are stripped and the files are
// joined in dependency order inside one function.
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { Script } from 'node:vm';

const read = (name) => readFileSync(new URL(`src/${name}`, import.meta.url), 'utf8');

export function build() {
  const script = ['core.js', 'markdown.js', 'client.js', 'app.js', 'main.js']
    .map((name) => read(name)
      .replace(/^import .*;\n/gm, '')
      .replace(/^export (?=(async |)(function|const|class) )/gm, ''))
    .join('\n');
  const wrapped = `(() => {\n'use strict';\n${script}})();`;
  new Script(wrapped); // fails here, not on the phone
  if (/<\/script|<!--/i.test(wrapped)) throw new Error('the script would end the script element');
  return read('index.template.html')
    .replace('/*STYLE*/', () => read('app.css').trim())
    .replace('/*SCRIPT*/', () => wrapped);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  writeFileSync(new URL('index.html', import.meta.url), build());
  // What `napplet deploy` publishes: the page and nothing else.
  mkdirSync(new URL('dist/', import.meta.url), { recursive: true });
  writeFileSync(new URL('dist/index.html', import.meta.url), build());
  console.log('wrote index.html');
}
