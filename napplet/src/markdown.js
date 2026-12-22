// Markdown to DOM for text somebody else wrote.
//
// The parser makes a tree of plain objects; the renderer turns it into nodes
// with createElement and textContent only. There is no HTML string anywhere,
// so raw HTML in a note is shown as the text it is. Links and images never
// load or navigate by themselves.

const MAX_DEPTH = 8;
const ENTITIES = { amp: '&', lt: '<', gt: '>', quot: '"', apos: "'", nbsp: '\u00a0' };

const FENCE = /^ {0,3}(`{3,}|~{3,})[ \t]*([^`]*)$/;
const HEADING = /^ {0,3}(#{1,6})(?:[ \t]+(.*))?$/;
const RULE = /^ {0,3}([-*_])(?:[ \t]*\1){2,}[ \t]*$/;
const QUOTE = /^ {0,3}>[ \t]?/;
const ITEM = /^( {0,3})([-*+]|\d{1,9}[.)])([ \t]+|$)/;
const DIVIDER = /^ {0,3}\|?[ \t]*:?-+:?[ \t]*(\|[ \t]*:?-+:?[ \t]*)*\|?[ \t]*$/;

export function parseMarkdown(text) {
  return blocks(String(text).replace(/\r\n?/g, '\n').split('\n'), 0);
}

const startsBlock = (line) => FENCE.test(line) || HEADING.test(line) || RULE.test(line) || QUOTE.test(line) || ITEM.test(line);

function blocks(lines, depth) {
  if (depth > MAX_DEPTH) return [{ type: 'paragraph', children: [{ type: 'text', text: lines.join('\n') }] }];
  const out = [];
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    let m;
    if (!line.trim()) {
      i++;
    } else if ((m = FENCE.exec(line))) {
      const fence = m[1];
      const body = [];
      for (i++; i < lines.length; i++) {
        const close = lines[i].trim();
        if (close.startsWith(fence) && close === fence[0].repeat(close.length)) break;
        body.push(lines[i]);
      }
      i++;
      out.push({ type: 'code', text: body.join('\n') });
    } else if (line.startsWith('    ')) {
      const body = [];
      while (i < lines.length && (lines[i].startsWith('    ') || !lines[i].trim())) body.push(lines[i++].slice(4));
      while (body.length && !body[body.length - 1].trim()) body.pop();
      out.push({ type: 'code', text: body.join('\n') });
    } else if ((m = HEADING.exec(line))) {
      out.push({ type: 'heading', level: m[1].length, children: inline(trimHashes(m[2] ?? ''), 0) });
      i++;
    } else if (RULE.test(line)) {
      out.push({ type: 'rule' });
      i++;
    } else if (QUOTE.test(line)) {
      const body = [];
      while (i < lines.length && lines[i].trim() && (QUOTE.test(lines[i]) || !startsBlock(lines[i]))) body.push(lines[i++].replace(QUOTE, ''));
      out.push({ type: 'quote', children: blocks(body, depth + 1) });
    } else if ((m = ITEM.exec(line))) {
      const ordered = /\d/.test(m[2]);
      const list = { type: 'list', ordered, start: ordered ? parseInt(m[2], 10) : 1, items: [] };
      while (i < lines.length && (m = ITEM.exec(lines[i])) && /\d/.test(m[2]) === ordered && !RULE.test(lines[i])) {
        const indent = m[3].length > 4 || !m[3] ? m[1].length + m[2].length + 1 : m[0].length;
        const body = [lines[i].slice(indent)];
        for (i++; i < lines.length; i++) {
          const next = lines[i];
          const spaces = next.length - next.trimStart().length;
          if (!next.trim()) {
            // A blank line stays in the item only if indented text follows.
            const after = lines[i + 1];
            if (after === undefined || (after.trim() && after.length - after.trimStart().length < indent)) break;
            body.push('');
          } else if (spaces >= indent) body.push(next.slice(indent));
          else if (!startsBlock(next) && body[body.length - 1]) body.push(next.trimStart());
          else break;
        }
        let checked = null;
        const task = /^\[([ xX])\][ \t]+/.exec(body[0]);
        if (task) {
          checked = task[1] !== ' ';
          body[0] = body[0].slice(task[0].length);
        }
        list.items.push({ checked, children: blocks(body, depth + 1) });
        while (i < lines.length && !lines[i].trim() && lines[i + 1] !== undefined && ITEM.test(lines[i + 1])) i++;
      }
      out.push(list);
    } else if (line.includes('|') && lines[i + 1]?.includes('-') && DIVIDER.test(lines[i + 1])) {
      const header = cells(line);
      const rows = [];
      for (i += 2; i < lines.length && lines[i].trim() && lines[i].includes('|'); i++) rows.push(cells(lines[i]));
      // Rows are cut or padded to the header, so a table cannot grow without bound.
      const fit = (row) => header.map((_, c) => inline(row[c] ?? '', 0));
      out.push({ type: 'table', header: header.map((c) => inline(c, 0)), rows: rows.map(fit) });
    } else {
      const body = [line];
      for (i++; i < lines.length && lines[i].trim() && !startsBlock(lines[i]); i++) body.push(lines[i]);
      out.push({ type: 'paragraph', children: inline(body.map((l) => l.trimStart()).join('\n'), 0) });
    }
  }
  return out;
}

function trimHashes(text) {
  let end = text.trimEnd().length;
  let hashes = end;
  while (hashes > 0 && text[hashes - 1] === '#') hashes--;
  if (hashes === 0 || text[hashes - 1] === ' ') end = hashes;
  return text.slice(0, end).trim();
}

function cells(line) {
  let text = line.trim();
  if (text.startsWith('|')) text = text.slice(1);
  if (text.endsWith('|') && !text.endsWith('\\|')) text = text.slice(0, -1);
  return text.split(/(?<!\\)\|/).slice(0, 32).map((c) => c.trim().replaceAll('\\|', '|'));
}

/** Matching `[`/`]` and `(`/`)` positions, found in one pass. */
function pairs(text) {
  const out = new Map();
  const open = { '[': [], '(': [] };
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (c === '\\') i++;
    else if (c === '[' || c === '(') open[c].push(i);
    else if (c === ']' && open['['].length) out.set(open['['].pop(), i);
    else if (c === ')' && open['('].length) out.set(open['('].pop(), i);
  }
  return out;
}

function inline(text, depth) {
  const out = [];
  let plain = '';
  const flush = () => {
    if (plain) out.push({ type: 'text', text: plain });
    plain = '';
  };
  const push = (node) => {
    flush();
    out.push(node);
  };
  if (depth > MAX_DEPTH) return text ? [{ type: 'text', text }] : [];
  const match = pairs(text);
  // A delimiter with no closer is not searched for again: keeps this linear.
  const missing = new Set();
  const find = (delimiter, from) => {
    if (missing.has(delimiter)) return -1;
    let at = from;
    for (;;) {
      at = text.indexOf(delimiter, at);
      if (at < 0) {
        missing.add(delimiter);
        return -1;
      }
      const c = delimiter[0];
      if (c === '`') {
        // A code span closes with a run of exactly the same length.
        let end = at;
        while (text[end] === '`') end++;
        if (end - at === delimiter.length) return at;
        at = end;
      } else if (!/\s/.test(text[at - 1]) && text[at - 1] !== '\\' && !(c === '_' && /\w/.test(text[at + delimiter.length] ?? '')) &&
                 !(delimiter.length === 1 && (text[at + 1] === c || text[at - 1] === c))) {
        return at;
      } else at += 1;
    }
  };

  for (let i = 0; i < text.length; ) {
    const c = text[i];
    let m;
    if (c === '\\' && i + 1 < text.length && /[!-/:-@[-`{-~\n]/.test(text[i + 1])) {
      if (text[i + 1] === '\n') push({ type: 'break' });
      else plain += text[i + 1];
      i += 2;
    } else if (c === '\n') {
      if (plain.endsWith('  ')) {
        plain = plain.trimEnd();
        push({ type: 'break' });
      } else plain += ' ';
      i++;
    } else if (c === '`') {
      let end = i;
      while (text[end] === '`') end++;
      const ticks = text.slice(i, end);
      const close = find(ticks, end);
      if (close < 0) plain += ticks;
      else {
        let code = text.slice(end, close).replaceAll('\n', ' ');
        if (code.startsWith(' ') && code.endsWith(' ') && code.trim()) code = code.slice(1, -1);
        push({ type: 'codespan', text: code });
      }
      i = close < 0 ? end : close + ticks.length;
    } else if ((c === '[' || (c === '!' && text[i + 1] === '[')) && linkAt(text, match, c === '!' ? i + 1 : i)) {
      const link = linkAt(text, match, c === '!' ? i + 1 : i);
      if (c === '!') push({ type: 'image', url: link.url, alt: link.label });
      else push({ type: 'link', url: link.url, children: inline(link.label, depth + 1) });
      i = link.end;
    } else if (c === '<' && (m = /^<((?:https?|mailto|nostr):[^\s<>]{1,2000})>/i.exec(text.slice(i, i + 2010)))) {
      push({ type: 'link', url: m[1], children: [{ type: 'text', text: m[1] }] });
      i += m[0].length;
    } else if ((c === 'h' || c === 'H') && !/\w/.test(text[i - 1] ?? '') && (m = /^https?:\/\/[^\s<>"`]{1,2000}/i.exec(text.slice(i, i + 2010)))) {
      let url = m[0];
      while (/[.,:;!?'*_~)\]]$/.test(url)) url = url.slice(0, -1);
      push({ type: 'link', url, children: [{ type: 'text', text: url }] });
      i += url.length;
    } else if (c === '&' && (m = /^&(#x[0-9a-f]{1,6}|#\d{1,7}|[a-z]{2,6});/i.exec(text.slice(i, i + 12))) && entity(m[1]) !== null) {
      plain += entity(m[1]);
      i += m[0].length;
    } else if (c === '*' || c === '_' || c === '~') {
      let run = 1;
      while (text[i + run] === c) run++;
      const size = c === '~' ? 2 : Math.min(run, 2);
      const delimiter = c.repeat(size);
      const opens = run >= size && !/\s/.test(text[i + size] ?? ' ') && !(c === '_' && /\w/.test(text[i - 1] ?? ''));
      const close = opens ? find(delimiter, i + size + 1) : -1;
      if (close < 0) {
        plain += text.slice(i, i + run);
        i += run;
      } else {
        const type = c === '~' ? 'strike' : size === 2 ? 'strong' : 'emphasis';
        push({ type, children: inline(text.slice(i + size, close), depth + 1) });
        i = close + size;
      }
    } else {
      plain += c;
      i++;
    }
  }
  flush();
  return out;
}

function linkAt(text, match, open) {
  const close = match.get(open);
  if (close === undefined || text[close + 1] !== '(') return null;
  const end = match.get(close + 1);
  if (end === undefined || end - close > 2100) return null;
  const inside = text.slice(close + 2, end).trim();
  let url = inside.split(/\s+/)[0];
  if (url.startsWith('<') && url.endsWith('>')) url = url.slice(1, -1);
  return { label: text.slice(open + 1, close), url, end: end + 1 };
}

function entity(name) {
  if (name[0] !== '#') return Object.prototype.hasOwnProperty.call(ENTITIES, name) ? ENTITIES[name] : null;
  const code = name[1].toLowerCase() === 'x' ? parseInt(name.slice(2), 16) : parseInt(name.slice(1), 10);
  return code >= 32 && code <= 0x10ffff && !(code >= 0x7f && code < 0xa0) && !(code >= 0x200b && code <= 0x206f) && !(code >= 0xd800 && code < 0xe000)
    ? String.fromCodePoint(code) : null;
}

/**
 * Builds the nodes. `onLink(url)` is called only when the user taps a link or
 * an image placeholder.
 */
export function renderMarkdown(tree, doc, onLink) {
  const el = (tag, text, className) => {
    const node = doc.createElement(tag);
    if (text !== undefined) node.textContent = text;
    if (className) node.className = className;
    return node;
  };
  const fill = (node, children) => {
    for (const child of children) node.appendChild(build(child));
    return node;
  };
  const link = (url, content, className) => {
    const button = el('button', undefined, className);
    button.type = 'button';
    button.title = url;
    button.addEventListener('click', () => onLink(url));
    return fill(button, content);
  };
  function build(node) {
    switch (node.type) {
      case 'text': return doc.createTextNode(node.text);
      case 'paragraph': return fill(el('p'), node.children);
      case 'heading': return fill(el(`h${node.level}`), node.children);
      case 'code': {
        const pre = el('pre');
        pre.appendChild(el('code', node.text));
        return pre;
      }
      case 'codespan': return el('code', node.text);
      case 'rule': return el('hr');
      case 'break': return el('br');
      case 'quote': return fill(el('blockquote'), node.children);
      case 'emphasis': return fill(el('em'), node.children);
      case 'strong': return fill(el('strong'), node.children);
      case 'strike': return fill(el('del'), node.children);
      case 'link': {
        const shown = node.children.map((c) => c.text ?? '').join('');
        const wrap = fill(el('span'), [{ type: 'anchor', url: node.url, children: node.children }]);
        // Say where it goes when the label says something else.
        if (shown !== node.url && node.url) wrap.appendChild(el('span', ` (${node.url})`, 'url'));
        return wrap;
      }
      case 'anchor': return link(node.url, node.children.length ? node.children : [{ type: 'text', text: node.url }], 'mdlink');
      case 'image': return link(node.url, [{ type: 'text', text: `[image not loaded: ${node.alt || 'no description'}] ${node.url}` }], 'mdlink image');
      case 'list': {
        const list = el(node.ordered ? 'ol' : 'ul');
        if (node.ordered && node.start !== 1) list.setAttribute('start', String(node.start));
        for (const item of node.items) {
          const li = el('li');
          if (item.checked !== null) li.appendChild(doc.createTextNode(item.checked ? '☑ ' : '☐ '));
          const only = item.children.length === 1 && item.children[0].type === 'paragraph';
          list.appendChild(fill(li, only ? item.children[0].children : item.children));
        }
        return list;
      }
      case 'table': {
        const wrap = el('div', undefined, 'table');
        const table = el('table');
        const row = (cellsOf, tag) => {
          const tr = el('tr');
          for (const cell of cellsOf) tr.appendChild(fill(el(tag), cell));
          table.appendChild(tr);
        };
        row(node.header, 'th');
        for (const r of node.rows) row(r, 'td');
        wrap.appendChild(table);
        return wrap;
      }
      default: return doc.createTextNode('');
    }
  }
  return fill(el('div', undefined, 'markdown'), tree);
}
