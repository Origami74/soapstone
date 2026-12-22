import { test } from 'node:test';
import assert from 'node:assert/strict';
import { parseMarkdown, renderMarkdown } from '../src/markdown.js';
import { noteBlob } from './helpers.mjs';
import { decryptBlob } from '../src/core.js';

/** Just enough DOM, and it has no innerHTML to misuse. */
class Node {
  constructor(tag, text) {
    this.tag = tag;
    this.text = text;
    this.children = [];
    this.attributes = {};
    this.listeners = {};
  }
  set textContent(value) { this.children = [new Node('#text', String(value))]; }
  appendChild(child) { this.children.push(child); return child; }
  setAttribute(name, value) { this.attributes[name] = value; }
  addEventListener(name, fn) { this.listeners[name] = fn; }
}
const doc = { createElement: (t) => new Node(t), createTextNode: (t) => new Node('#text', t) };

const ALLOWED = new Set(['#text', 'a', 'div', 'p', 'h1', 'h2', 'h3', 'h4', 'h5', 'h6', 'pre', 'code', 'hr', 'br', 'blockquote', 'em', 'strong', 'del', 'span', 'button', 'ol', 'ul', 'li', 'table', 'tr', 'th', 'td']);

function render(source, links = []) {
  const root = renderMarkdown(parseMarkdown(source), doc, (url) => links.push(url));
  (function check(node) {
    assert.ok(ALLOWED.has(node.tag), `unexpected element ${node.tag}`);
    assert.ok(Object.keys(node.attributes).every((a) => a === 'start'), 'unexpected attribute');
    assert.ok(Object.keys(node.listeners).every((e) => e === 'click'));
    node.children.forEach(check);
  })(root);
  return root;
}
const text = (n) => (n.tag === '#text' ? n.text : n.children.map(text).join(''));
const find = (n, tag) => [...(n.tag === tag ? [n] : []), ...n.children.flatMap((c) => find(c, tag))];

test('ordinary markdown', () => {
  const root = render('# Title\n\nSome **bold**, *soft*, ~~gone~~ and `co*de`.\n\n- one\n- two\n  - nested\n- [x] done\n\n3. c\n4. d\n\n> quoted\n> more\n\n```js\nlet a = "<b>";\n```\n\n| a | b |\n|---|---|\n| 1 | **2** |\n\n---\n\nline one  \nline two\n');
  assert.equal(text(find(root, 'h1')[0]), 'Title');
  assert.equal(text(find(root, 'strong')[0]), 'bold');
  assert.equal(text(find(root, 'em')[0]), 'soft');
  assert.equal(text(find(root, 'del')[0]), 'gone');
  assert.equal(text(find(root, 'code')[0]), 'co*de');
  assert.equal(find(root, 'ul').length, 2);
  assert.equal(find(root, 'ol')[0].attributes.start, '3');
  assert.equal(text(find(root, 'blockquote')[0]), 'quoted more');
  assert.equal(text(find(root, 'pre')[0]), 'let a = "<b>";');
  assert.equal(find(root, 'td').length, 2);
  assert.equal(find(root, 'hr').length, 1);
  assert.equal(find(root, 'br').length, 1);
});

test('emphasis leaves underscores in words and stray markers alone', () => {
  assert.equal(text(render('snake_case_name and 2 * 3 * 4 and ** open')), 'snake_case_name and 2 * 3 * 4 and ** open');
  assert.equal(find(render('snake_case_name and 2 * 3 * 4'), 'em').length, 0);
});

test('raw HTML is text', () => {
  const hostile = '<script>alert(1)</script>\n\n<img src=x onerror="alert(1)">\n\n<a href="javascript:alert(1)">x</a>\n\n<iframe srcdoc="<script>">\n\n# <svg/onload=alert(1)>\n\n| <b> |\n|---|\n| </td><script> |';
  const root = render(hostile);
  for (const piece of ['<script>alert(1)</script>', '<img src=x onerror="alert(1)">', '<svg/onload=alert(1)>', '</td><script>']) {
    assert.ok(text(root).includes(piece), piece);
  }
});

test('links and images load nothing and only answer a tap', () => {
  const links = [];
  const root = render('[click](javascript:alert(1)) ![pic](https://track.example/p.png) <https://a.example> see https://b.example/x. [y](data:text/html,<script>) [**bold**](https://c.example "title")', links);
  assert.equal(find(root, 'a').length + find(root, 'img').length, 0);
  assert.equal(links.length, 0);
  for (const b of find(root, 'button')) b.listeners.click();
  assert.deepEqual(links, ['javascript:alert(1)', 'https://track.example/p.png', 'https://a.example', 'https://b.example/x', 'data:text/html,<script>', 'https://c.example']);
  // The destination is in the text, not only behind the label.
  assert.ok(text(root).includes('click (javascript:alert(1))'));
});

test('entities decode to text, never to control characters', () => {
  assert.equal(text(render('&lt;script&gt; &amp; &#x41; &#0; &#x202e; &nope; &constructor;')), '<script> & A &#0; &#x202e; &nope; &constructor;');
});

test('hostile nesting and repetition finish quickly and keep the text', () => {
  const big = 250_000;
  for (const source of ['>'.repeat(big), '- '.repeat(5000) + 'x', '['.repeat(big), '[a]('.repeat(big / 4), '*a '.repeat(big / 3), '**'.repeat(big / 2), '`'.repeat(big),
    '` a `` '.repeat(big / 7), '_a'.repeat(big / 2), '~~a'.repeat(big / 3), '&'.repeat(big), '<'.repeat(big), 'http://'.repeat(big / 7), '*[_**'.repeat(big / 5),
    '# ' + '#'.repeat(big) + 'x', '|'.repeat(5000) + '\n' + '|-'.repeat(5000) + '\n' + '|\n'.repeat(5000), '  '.repeat(big / 2) + 'x', '\n'.repeat(big)]) {
    const start = Date.now();
    render(source);
    assert.ok(Date.now() - start < 3000, `slow on ${source.slice(0, 20)}: ${Date.now() - start} ms`);
  }
});

test('random input never throws and only makes allowed nodes', () => {
  const pieces = ['#', ' ', '\n', '*', '_', '`', '~', '[', ']', '(', ')', '!', '<', '>', '|', '-', '+', '1.', '\\', '&', ';', 'a', 'http://', '```', '    ', '\t'];
  let seed = 7;
  const rand = (n) => (seed = (seed * 48271) % 2147483647) % n;
  for (let i = 0; i < 3000; i++) render(Array.from({ length: rand(60) }, () => pieces[rand(pieces.length)]).join(''));
});

test('a note from note-blob.mjs renders', async () => {
  const { blob, sha256, key } = noteBlob('# From a blob\n\n<img src=x onerror=alert(1)>\n');
  const root = render(await decryptBlob(blob, sha256, key));
  assert.equal(text(find(root, 'h1')[0]), 'From a blob');
  assert.ok(text(root).includes('<img src=x onerror=alert(1)>'));
});
