// The screens. Every string from the server or from Nostr goes in through
// textContent (`h` makes text nodes), never as HTML.
import { advertisedBlossom, checkDraft, cleanLine, isHex64, npubEncode, parseAcl, parseBlossomServers, parsePubkey, parseRelays, planAdd, planRemoval, revealHidden, ROLES, serverRef, shortNpub } from './core.js';
import { loadSettings, PAGE_SIZE, profileStore, readBlob, saveSettings, soapstoneClient, postNote } from './client.js';
import { parseMarkdown, renderMarkdown } from './markdown.js';

const DEFAULT_SEARCH_RELAYS = 'wss://relay.nostr.band\nwss://search.nos.today';

export function startApp(napplet, doc, win) {
  const header = doc.getElementById('header');
  const main = doc.getElementById('main');
  const stack = [];
  let me = '';
  let follows = new Set();
  let settings = null;
  let client = null;
  let profiles = null;

  function h(tag, props, ...children) {
    const node = doc.createElement(tag);
    for (const [key, value] of Object.entries(props ?? {})) {
      if (value === undefined || value === false) continue;
      if (key.startsWith('on')) node.addEventListener(key.slice(2), value);
      else if (key === 'class') node.className = value;
      else if (key === 'value') node.value = value;
      else node.setAttribute(key, value === true ? '' : String(value));
    }
    for (const child of children.flat(Infinity)) {
      if (child === null || child === undefined || child === false) continue;
      node.appendChild(typeof child === 'object' ? child : doc.createTextNode(String(child)));
    }
    return node;
  }
  const button = (label, onclick, className = '') => h('button', { type: 'button', class: className, onclick }, label);
  const clear = (node, ...children) => {
    node.textContent = '';
    for (const c of children.flat(Infinity)) if (c) node.appendChild(c);
  };
  const errorBox = (error, retry) => h('div', { class: 'error', role: 'alert' },
    cleanLine(String(error?.message ?? error), 300), retry ? button('Try again', retry) : null);
  /** The same tag has the same color everywhere. */
  const tagClass = (name) => {
    if (name === 'human') return 'chip tag tag-human';
    let sum = 0;
    for (const c of String(name)) sum = (sum * 31 + c.codePointAt(0)) >>> 0;
    return `chip tag tag-${sum % 8}`;
  };
  const date = (seconds) => new Date(seconds * 1000).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' });

  /** Fills `target` from `work`, with a waiting line and a retry on failure. */
  async function load(target, work) {
    clear(target, h('p', { class: 'muted' }, 'Loading…'));
    try {
      const content = await work();
      clear(target, content);
    } catch (error) {
      clear(target, errorBox(error, () => load(target, work)));
    }
  }

  // --- navigation -----------------------------------------------------------

  function show() {
    const top = stack[stack.length - 1];
    clear(header,
      stack.length > 1 ? button('‹ Back', back, 'back') : null,
      h('h1', {}, top.title),
      top.settings ? null : button('⚙', openSettings, 'gear'));
    header.querySelector('.gear')?.setAttribute('aria-label', 'Settings');
    clear(main, top.node);
    win.scrollTo(0, top.scroll ?? 0);
  }
  function push(title, node, extra = {}) {
    if (stack.length) stack[stack.length - 1].scroll = win.scrollY;
    stack.push({ title, node, ...extra });
    show();
  }
  function back() {
    if (stack.length < 2) return;
    stack.pop();
    show();
  }
  function reset(title, node, extra) {
    stack.length = 0;
    push(title, node, extra);
  }
  // Myco sends the back gesture as Escape; unhandled means "leave the app".
  doc.addEventListener('keydown', (event) => {
    if (event.key !== 'Escape' || doc.querySelector('dialog[open]') || stack.length < 2) return;
    event.preventDefault();
    back();
  });

  // --- people ---------------------------------------------------------------

  const avatars = new Map();
  const avatarQueue = [];
  let avatarsRunning = 0;
  let avatarsStarted = 0;

  function avatarUrl(url) {
    let pending = avatars.get(url);
    if (!pending) {
      // The shell allows 60 https fetches a minute; leave room for notes.
      if (avatarsStarted >= 100 || !napplet.resource) return Promise.resolve('');
      avatarsStarted++;
      pending = new Promise((done) => {
        avatarQueue.push(async () => {
          try {
            const blob = await napplet.resource.bytes(url);
            done(/^image\/(png|jpeg|gif|webp)$/.test(blob.type) && blob.size < 4e6 ? URL.createObjectURL(blob) : '');
          } catch {
            done('');
          }
        });
        pumpAvatars();
      });
      avatars.set(url, pending);
    }
    return pending;
  }
  function pumpAvatars() {
    while (avatarsRunning < 3 && avatarQueue.length) {
      avatarsRunning++;
      avatarQueue.shift()().finally(() => {
        avatarsRunning--;
        pumpAvatars();
      });
    }
  }

  function fillPerson(node, pubkey) {
    const profile = profiles?.get(pubkey);
    const name = profile?.name || 'Unnamed';
    const face = h('span', { class: 'avatar', 'aria-hidden': 'true' }, [...name][0].toUpperCase());
    if (profile?.picture) {
      avatarUrl(profile.picture).then((src) => {
        if (src) clear(face, h('img', { src, alt: '' }));
      });
    }
    const tags = [pubkey === me ? 'you' : null, follows.has(pubkey) ? 'you follow' : null].filter(Boolean);
    // The key is always shown: anyone can take anyone's name.
    clear(node, face, h('span', { class: 'who' },
      h('span', { class: 'name' }, name, tags.map((t) => h('span', { class: 'chip' }, t))),
      h('span', { class: 'key' }, profile?.nip05 ? `${profile.nip05} · ` : '', shortNpub(pubkey))));
  }
  // Profiles arrive late, also for screens that are not attached right now.
  const chips = new Map();
  function person(pubkey) {
    const node = h('span', { class: 'person', 'data-pubkey': pubkey });
    fillPerson(node, pubkey);
    if (!chips.has(pubkey)) chips.set(pubkey, new Set());
    chips.get(pubkey).add(new WeakRef(node));
    return node;
  }
  function refreshPerson(pubkey) {
    for (const ref of chips.get(pubkey) ?? []) {
      const node = ref.deref();
      if (node) fillPerson(node, pubkey);
      else chips.get(pubkey).delete(ref);
    }
  }
  const hexOf = (npub) => {
    try {
      return parsePubkey(npub).pubkey;
    } catch {
      return '';
    }
  };

  // --- dialogs (the sandbox has no confirm() and no form submission) --------

  function dialog(build) {
    return new Promise((resolve) => {
      let result = false;
      const node = h('dialog', {});
      const close = (value) => {
        result = value;
        node.close();
      };
      node.addEventListener('close', () => {
        node.remove();
        resolve(result);
      });
      clear(node, build(close));
      doc.body.appendChild(node);
      node.showModal();
    });
  }

  function confirmAction({ title, lines, confirmLabel, danger, acknowledge }) {
    return dialog((close) => {
      const ok = button(confirmLabel, () => close(true), danger ? 'danger' : 'primary');
      let check = null;
      if (acknowledge) {
        const box = h('input', { type: 'checkbox', onchange: () => { ok.disabled = !box.checked; } });
        ok.disabled = true;
        check = h('label', { class: 'check' }, box, acknowledge);
      }
      return [h('h2', {}, title), lines.map((l) => h('p', { class: 'wrap' }, l)), check,
        h('div', { class: 'actions' }, button('Cancel', () => close(false)), ok)];
    });
  }

  function openLink(url) {
    const clean = cleanLine(url, 2000);
    const web = /^https?:\/\//i.test(clean);
    confirmAction({
      title: web ? 'Open this link?' : 'Link',
      lines: ['Someone else wrote this link. It goes to:', clean],
      confirmLabel: web ? 'Open in browser' : 'Copy',
    }).then(async (yes) => {
      if (!yes) return;
      if (web && napplet.link) await napplet.link.open(clean);
      else await win.navigator.clipboard?.writeText(clean);
    }).catch(() => {});
  }

  // --- settings -------------------------------------------------------------

  function openSettings() {
    const field = (label, help, control) => h('label', { class: 'field' }, h('span', {}, label), control, h('small', {}, help));
    const address = h('input', { type: 'text', autocomplete: 'off', autocapitalize: 'none', spellcheck: 'false', placeholder: 'nprofile1… or npub1…', value: settings?.address ?? '' });
    const relays = h('textarea', { rows: 2, autocapitalize: 'none', spellcheck: 'false', placeholder: 'wss://relay.example.com', value: settings?.relays ?? '' });
    const blossom = h('textarea', { rows: 2, autocapitalize: 'none', spellcheck: 'false', placeholder: 'blossom.example.com', value: settings?.blossom ?? '' });
    const search = h('textarea', { rows: 3, autocapitalize: 'none', spellcheck: 'false', value: settings?.search ?? DEFAULT_SEARCH_RELAYS });
    const status = h('div', {});
    const save = button('Save and connect', async () => {
      const next = { address: address.value.trim(), relays: relays.value.trim(), blossom: blossom.value.trim(), search: search.value.trim() };
      try {
        check(next);
      } catch (error) {
        clear(status, errorBox(error));
        return;
      }
      save.disabled = true;
      clear(status, h('p', { class: 'muted' }, 'Saving…'));
      try {
        await saveSettings(napplet, next);
      } catch (error) {
        await confirmAction({ title: 'Not remembered', lines: [`These settings work until you close the app: ${cleanLine(error.message, 200)}`], confirmLabel: 'Continue' });
      }
      connect(next);
    }, 'primary');
    const node = h('div', { class: 'page' },
      field('Server address', 'Ask whoever runs your Soapstone server.', address),
      field('Server relays', 'One per line. Not needed with an nprofile.', relays),
      field('Blossom servers', 'Optional: the server says which it uses. https only.', blossom),
      field('Search relays', 'For finding people by name (NIP-50). What you type, and the keys of people shown, are sent to them.', search),
      save, status);
    if (stack.length) push('Settings', node, { settings: true });
    else reset('Settings', node, { settings: true });
  }

  function check(values) {
    const server = serverRef(values.address, values.relays);
    const blossom = parseBlossomServers(values.blossom);
    const search = parseRelays(values.search).slice(0, 3);
    return { server, blossom, search };
  }

  let advertised = null;

  /** The Blossom servers to read from: the typed ones, else the server's. */
  function blossomServers() {
    if (settings.parsed.blossom.length) return Promise.resolve(settings.parsed.blossom);
    advertised ??= client.call('server_info').then((info) => {
      const hosts = advertisedBlossom(info?.blossom_servers);
      if (!hosts.length) throw new Error('the server names no https Blossom server: add one in Settings');
      return hosts;
    }).catch((error) => {
      advertised = null;
      throw error;
    });
    return advertised;
  }

  function connect(values) {
    const parsed = check(values);
    settings = { ...values, parsed };
    advertised = null;
    client = soapstoneClient(napplet, parsed.server);
    profiles = profileStore(napplet, parsed.search, refreshPerson);
    openBoxes();
  }

  // --- boxes ----------------------------------------------------------------

  function openBoxes() {
    const list = h('div', {});
    const node = h('div', { class: 'page' }, list);
    reset('Boxes', node);
    const work = async () => {
      const boxes = await client.call('box_list');
      const rows = boxes.map((box) => {
        const roles = (box.roles ?? []).filter((r) => ROLES.includes(r));
        const name = cleanLine(box.name, 64);
        const count = Number.isSafeInteger(box.notes) && box.notes >= 0 ? box.notes : null;
        return h('button', { type: 'button', class: 'row box', onclick: () => openBox(box.name, roles) },
          h('span', { class: `boxicon ${tagClass(name).split(' ').pop()}`, 'aria-hidden': 'true' }, name.slice(0, 1).toUpperCase()),
          h('span', { class: 'boxtext' }, h('span', { class: 'title' }, name),
            h('span', {}, roles.map((r) => h('span', { class: `chip role-${r}` }, r)))),
          count === null ? null : h('span', { class: count ? 'count' : 'count empty', 'aria-label': `${count} notes` }, String(count)));
      });
      return h('div', {}, rows.length ? rows : h('p', { class: 'muted' }, 'You have no role in any box on this server. Give an owner your npub:'),
        rows.length ? null : h('p', { class: 'wrap key' }, me ? npubEncode(me) : '(not signed in)'),
        button('Reload', () => load(list, work), 'quiet'));
    };
    load(list, work);
  }

  // --- one box --------------------------------------------------------------

  function openBox(box, roles) {
    const canRead = roles.includes('owner') || roles.includes('reader');
    const body = h('div', {});
    const tabs = h('div', { class: 'tabs', role: 'tablist' });
    const canPost = roles.includes('owner') || roles.includes('poster');
    const write = (replyTo) => openCompose(box, { replyTo, tagList, posted: () => panes.Notes?.reload?.() });
    const node = h('div', { class: 'page' },
      canPost ? button('✎ New note', () => write(), 'primary wide') : null, tabs, body);
    let tagsPromise = null;
    const tagList = () => {
      tagsPromise ??= client.call('tag_list', { box }).then((r) => r.untrusted_data.tags).catch((e) => {
        tagsPromise = null;
        throw e;
      });
      return tagsPromise;
    };
    const panes = {};
    const filter = { tag: '', days: 0 };

    function select(name) {
      for (const b of tabs.children) b.setAttribute('aria-selected', String(b.textContent === name));
      if (!panes[name]) {
        panes[name] = h('div', {});
        if (name === 'Notes') notesPane(panes[name]);
        if (name === 'Tags') tagsPane(panes[name]);
        if (name === 'People') peoplePane(panes[name]);
      }
      clear(body, panes[name]);
    }
    for (const name of ['Notes', 'Tags', 'People']) {
      tabs.appendChild(h('button', { type: 'button', role: 'tab', onclick: () => select(name) }, name));
    }

    function notesPane(pane) {
      if (!canRead) {
        clear(pane, h('p', { class: 'muted' }, 'You can post to this box, but only owners and readers can read it.'));
        return;
      }
      const tagSelect = h('select', { 'aria-label': 'Tag', onchange: () => { filter.tag = tagSelect.value; reload(); } },
        h('option', { value: '' }, 'All tags'));
      const timeSelect = h('select', { 'aria-label': 'Time', onchange: () => { filter.days = Number(timeSelect.value); reload(); } },
        [[0, 'All time'], [1, 'Last day'], [7, 'Last week'], [30, 'Last month']].map(([v, l]) => h('option', { value: v }, l)));
      tagList().then((tags) => {
        for (const t of tags) tagSelect.appendChild(h('option', { value: t.name }, cleanLine(t.name, 40)));
        tagSelect.value = filter.tag;
      }, () => {});
      const results = h('div', {});
      let generation = 0;

      async function page(list, after, mine) {
        const status = h('div', {}, h('p', { class: 'muted' }, 'Loading…'));
        list.appendChild(status);
        const args = { box, limit: PAGE_SIZE };
        if (filter.tag) args.tag = filter.tag;
        if (filter.days) args.since = Math.floor(Date.now() / 1000) - filter.days * 86400;
        if (after !== undefined) args.after = after;
        let result;
        try {
          result = await client.call('note_list', args);
        } catch (error) {
          clear(status, errorBox(error, () => { status.remove(); page(list, after, mine); }));
          return;
        }
        if (mine !== generation) return;
        status.remove();
        const notes = result.notes.map((n) => n.untrusted_data);
        for (const item of notes) list.appendChild(noteRow(box, item, canPost ? write : null));
        profiles.need(notes.map((n) => hexOf(n.author)));
        if (!notes.length && after === undefined) list.appendChild(h('p', { class: 'muted' }, 'No notes here.'));
        if (result.next !== null && result.next !== undefined) {
          const more = button('Load newer notes', () => { more.remove(); page(list, result.next, mine); }, 'quiet');
          list.appendChild(more);
        }
      }
      function reload() {
        const list = h('div', {});
        clear(results, list);
        page(list, undefined, ++generation);
      }
      clear(pane, h('div', { class: 'filters' }, tagSelect, timeSelect, button('Reload', reload)),
        h('p', { class: 'muted small' }, 'Oldest first.'), results);
      pane.reload = reload;
      pane.showTag = (tag) => {
        filter.tag = tag;
        tagSelect.value = tag;
        reload();
      };
      reload();
    }

    function tagsPane(pane) {
      load(pane, async () => {
        tagsPromise = null;
        const tags = await tagList();
        profiles.need(tags.map((t) => hexOf(t.described_by)).filter(Boolean));
        if (!tags.length) return h('p', { class: 'muted' }, 'No tags yet.');
        return h('div', {}, tags.map((t) => {
          const by = hexOf(t.described_by);
          return h('div', { class: 'card' },
            h('div', {}, h('span', { class: tagClass(t.name) }, cleanLine(t.name, 40)), t.locked ? h('span', { class: 'chip' }, 'locked by owner') : null),
            h('p', { class: 'wrap' }, t.description ? revealHidden(t.description).slice(0, 2000) : 'No description.'),
            by ? h('div', { class: 'small' }, 'Described by', person(by)) : null,
            canRead ? button('Show notes', () => {
              filter.tag = t.name;
              const notes = panes.Notes;
              select('Notes');
              notes?.showTag(t.name);
            }, 'quiet') : null);
        }));
      });
    }

    function peoplePane(pane) {
      if (!canRead) {
        clear(pane, h('p', { class: 'muted' }, 'Only owners and readers can see who has access.'));
        return;
      }
      const isOwner = roles.includes('owner');
      const getAcl = async () => parseAcl(await client.call('acl_get', { box }));

      function draw(acl, notice) {
        const sections = ROLES.map((role) => h('section', {},
          h('h2', {}, `${role[0].toUpperCase()}${role.slice(1)}s (${acl[role].length})`),
          acl[role].map((pubkey) => h('div', { class: 'member' }, person(pubkey),
            h('span', { class: 'actions' },
              button('Copy', () => win.navigator.clipboard?.writeText(npubEncode(pubkey))),
              isOwner ? button('Remove', () => remove(pubkey, role), 'danger') : null)))));
        clear(pane, notice ?? null, isOwner ? button('Add person', () => add(), 'primary') : null, sections);
        profiles.need([...acl.owner, ...acl.poster, ...acl.reader]);
      }
      async function reload(notice) {
        clear(pane, notice, h('p', { class: 'muted' }, 'Loading…'));
        try {
          draw(await getAcl(), notice);
        } catch (error) {
          clear(pane, notice, errorBox(error, () => reload()));
        }
      }

      async function change(args) {
        clear(pane, h('p', { class: 'muted' }, 'Saving…'));
        try {
          draw(parseAcl(await client.call('acl_set', { box, ...args })));
          return true;
        } catch (error) {
          // It may have been applied: show what the server has now, do not resend.
          reload(errorBox(error));
          return false;
        }
      }

      // One removal at a time: a second tap while the list is fetched does nothing.
      let removing = false;
      async function remove(pubkey, role) {
        if (removing) return;
        removing = true;
        try {
          await confirmRemoval(pubkey, role);
        } finally {
          removing = false;
        }
      }
      async function confirmRemoval(pubkey, role) {
        let acl;
        try {
          acl = await getAcl();
        } catch (error) {
          reload(errorBox(error));
          return;
        }
        const plan = planRemoval(acl, me, pubkey, role);
        if (!plan.allowed) {
          draw(acl, errorBox(plan.reason));
          return;
        }
        const name = profiles.get(pubkey)?.name || 'Unnamed';
        const yes = await confirmAction({
          title: plan.self ? `Remove YOURSELF as ${role}?` : `Remove ${role}?`,
          lines: [`${name} will no longer be ${role === 'owner' ? 'an' : 'a'} ${role} of ${cleanLine(box, 64)}.`, npubEncode(pubkey), ...plan.effects],
          confirmLabel: plan.self ? 'Remove myself' : 'Remove',
          danger: true,
          acknowledge: plan.self ? 'I understand this is my own access.' : null,
        });
        if (!yes) return draw(acl);
        if ((await change(plan.change)) && plan.self) openBoxes();
      }

      function add() {
        dialog((close) => {
          const results = h('div', { class: 'results' });
          const chosen = h('div', {});
          let timer;
          let latest = '';

          function choose(pubkey) {
            profiles.need([pubkey]);
            clear(results);
            clear(chosen, h('div', { class: 'card' }, person(pubkey), h('p', { class: 'wrap key' }, npubEncode(pubkey)),
              h('div', { class: 'actions' }, ROLES.slice().reverse().map((role) =>
                button(`Add as ${role}`, () => grant(pubkey, role), role === 'owner' ? 'danger' : 'primary')))));
          }
          async function grant(pubkey, role) {
            let acl;
            try {
              acl = await getAcl();
            } catch (error) {
              clear(chosen, errorBox(error));
              return;
            }
            const plan = planAdd(acl, me, pubkey, role);
            if (!plan.allowed) {
              chosen.appendChild(errorBox(plan.reason));
              return;
            }
            if (plan.confirm && !(await confirmAction({
              title: 'Add an owner?',
              lines: [`${profiles.get(pubkey)?.name || 'Unnamed'}`, npubEncode(pubkey), 'Owners can read everything, add and remove people (including you) and delete notes.'],
              confirmLabel: 'Add owner',
              danger: true,
            }))) return;
            close(true);
            await change(plan.change);
          }
          function typed() {
            clearTimeout(timer);
            const text = input.value.trim();
            latest = text;
            clear(chosen);
            clear(results);
            if (/^(nostr:)?(npub1|nprofile1|nsec1)|^[0-9a-f]{64}$/i.test(text)) {
              try {
                choose(parsePubkey(text).pubkey);
              } catch (error) {
                clear(chosen, errorBox(error));
              }
              if (/nsec1/i.test(text)) input.value = '';
              return;
            }
            const query = text.replace(/^@/, '').trim();
            if (query.length < 2) return;
            timer = setTimeout(() => {
              clear(results, h('p', { class: 'muted' }, 'Searching…'));
              let done = false;
              const showResults = (keys) => {
                if (latest !== text) return;
                const sorted = keys.filter(isHex64).sort((a, b) => Number(follows.has(b)) - Number(follows.has(a))).slice(0, 20);
                clear(results, sorted.map((k) => h('button', { type: 'button', class: 'row', onclick: () => choose(k) }, person(k))),
                  sorted.length ? null : h('p', { class: 'muted' }, done ? 'Nobody found. Paste their npub instead.' : 'Searching…'));
              };
              let found = [];
              profiles.search(query, (keys) => showResults(found = keys)).then(() => {
                done = true;
                showResults(found);
              });
            }, 400);
          }
          const input = h('input', { type: 'text', autocomplete: 'off', autocapitalize: 'none', spellcheck: 'false', placeholder: '@name, or paste an npub', 'aria-label': 'Find a person', oninput: typed });
          return [h('h2', {}, `Add to ${cleanLine(box, 64)}`), input,
            h('p', { class: 'muted small' }, 'Names are not unique. Check the key before adding.'),
            results, chosen, h('div', { class: 'actions' }, button('Close', () => close(false)))];
        });
      }

      reload();
    }

    push(cleanLine(box, 64), node);
    select(canRead ? 'Notes' : 'Tags');
  }

  // --- writing --------------------------------------------------------------

  /** Unsent text, by box and note answered, so that "back" loses nothing. */
  const drafts = new Map();

  function openCompose(box, { replyTo, tagList, posted }) {
    const slot = `${box} ${replyTo ?? ''}`;
    const draft = drafts.get(slot) ?? { text: '', tags: 'human' };
    drafts.set(slot, draft);
    const text = h('textarea', { rows: 12, placeholder: 'Markdown', 'aria-label': 'Note', value: draft.text,
      oninput: () => { draft.text = text.value; } });
    const tags = h('input', { type: 'text', autocomplete: 'off', autocapitalize: 'none', spellcheck: 'false', 'aria-label': 'Tags', value: draft.tags,
      oninput: () => { draft.tags = tags.value; } });
    const known = h('div', {});
    tagList().then((list) => {
      for (const t of list) {
        const add = h('button', { type: 'button', class: `${tagClass(t.name)} pick`, onclick: () => {
          const have = tags.value.split(/[\s,]+/).filter(Boolean);
          tags.value = (have.includes(t.name) ? have.filter((n) => n !== t.name) : [...have, t.name]).join(' ');
          draft.tags = tags.value;
        } }, cleanLine(t.name, 40));
        known.appendChild(add);
      }
    }, () => {});
    const status = h('div', {});
    const send = button('Post', async () => {
      send.disabled = true;
      clear(status, h('p', { class: 'muted' }, 'Posting… your signer may ask to sign the upload.'));
      try {
        const checked = checkDraft(text.value, tags.value);
        await postNote(napplet, client, { box, replyTo, ...checked });
      } catch (error) {
        send.disabled = false;
        clear(status, errorBox(error));
        return;
      }
      drafts.delete(slot);
      text.value = '';
      clear(status, h('p', { class: 'muted' }, 'Posted.'));
      posted();
      // Still on this page: return to where the note now is.
      if (stack[stack.length - 1]?.node === node) back();
    }, 'primary wide');
    const node = h('div', { class: 'page' },
      h('label', { class: 'field' }, h('span', {}, replyTo ? 'Your reply' : 'Your note'), text),
      h('label', { class: 'field' }, h('span', {}, 'Tags'), tags), known, send, status);
    push(`${replyTo ? 'Reply in' : 'New note in'} ${cleanLine(box, 64)}`, node);
  }

  // --- one note -------------------------------------------------------------

  function noteRow(box, item, write) {
    const author = hexOf(item.author);
    const { note } = item;
    return h('button', { type: 'button', class: 'row note', onclick: () => openNote(box, note.id, write) },
      author ? person(author) : null,
      h('span', { class: 'small muted' }, date(note.created_at), note.reply_to ? ' · reply' : '',
        ` · ${note.size} bytes`, note.bidi_warning ? ' · ⚠ hidden text direction' : ''),
      h('span', {}, (item.tags ?? []).map((t) => h('span', { class: tagClass(t) }, cleanLine(t, 40)))));
  }

  const noteBody = (text) => renderMarkdown(parseMarkdown(revealHidden(text)), doc, openLink);

  function openNote(box, id, write) {
    const body = h('div', {});
    push('Note', h('div', { class: 'page' }, body));
    load(body, async () => {
      const data = (await client.call('note_get', { box, id })).untrusted_data;
      const author = hexOf(data.author);
      const { note } = data;
      const text = await readBlob(napplet, note.blob, await blossomServers());
      profiles.need([author]);
      const attachments = (note.attachments ?? []).map((_, index) => button(`Attachment ${index + 1}`, () => openAttachment(box, id, index), 'quiet'));
      return h('article', {},
        author ? person(author) : null,
        h('p', { class: 'small muted' }, date(note.created_at)),
        h('p', {}, (data.tags ?? []).map((t) => h('span', { class: tagClass(t) }, cleanLine(t, 40)))),
        note.reply_to ? button('In reply to an earlier note', () => openNote(box, note.reply_to, write), 'quiet') : null,
        note.bidi_warning ? h('div', { class: 'error' }, 'This note has characters that change text direction. They are shown as ⟨U+…⟩.') : null,
        noteBody(text),
        attachments,
        write ? button('Reply', () => write(id), 'quiet') : null);
    });
  }

  function openAttachment(box, id, index) {
    const body = h('div', {});
    push(`Attachment ${index + 1}`, h('div', { class: 'page' }, body));
    load(body, async () => {
      // Asked again, so that no key is kept while the note is open.
      const data = (await client.call('note_get', { box, id })).untrusted_data;
      const ref = data.note.attachments?.[index];
      if (!ref) throw new Error('the attachment is gone');
      return noteBody(await readBlob(napplet, ref, await blossomServers()));
    });
  }

  // --- start ----------------------------------------------------------------

  function applyTheme(theme) {
    const hex = /^#([0-9a-f]{6})$/i.exec(theme?.colors?.background ?? '')?.[1];
    if (!hex) return;
    const [r, g, b] = [0, 2, 4].map((i) => parseInt(hex.slice(i, i + 2), 16));
    doc.documentElement.dataset.theme = 0.299 * r + 0.587 * g + 0.114 * b < 128 ? 'dark' : 'light';
  }

  async function begin() {
    const starting = h('p', { class: 'muted' }, 'Starting…');
    reset('Soapstone', h('div', { class: 'page' }, starting), { settings: true });
    await napplet.shell?.ready;
    napplet.theme?.get().then(applyTheme, () => {});
    napplet.theme?.onChanged?.(applyTheme);
    if (!napplet.cvm || !napplet.identity || !napplet.relay || !napplet.resource) {
      clear(starting.parentNode, errorBox('This app needs a shell with cvm, identity, relay and resource (Myco with ContextVM support).'));
      return;
    }
    me = (await napplet.identity.getPublicKey().catch(() => '')) || '';
    // Another account: nothing on screen or in memory belongs to it.
    napplet.identity.onChanged?.((pubkey) => {
      if (pubkey !== me) win.setTimeout(restart, 0);
    });
    if (!me) {
      clear(starting.parentNode, errorBox('No Nostr account is signed in.', restart));
      return;
    }
    napplet.identity.getFollows?.().then((list) => { follows = new Set(list); }, () => {});
    const saved = await loadSettings(napplet, me).catch(() => null);
    stack.length = 0;
    if (saved) {
      try {
        connect(saved);
        return;
      } catch {
        settings = saved;
      }
    }
    openSettings();
  }

  function restart() {
    for (const node of doc.querySelectorAll('dialog')) node.close();
    stack.length = 0;
    settings = client = profiles = null;
    follows = new Set();
    begin();
  }

  return begin();
}
