# Soapstone napplet

A phone app for a Soapstone server, run inside the Myco
napplet shell. It lists your boxes and roles, their notes (pages, tag and time
filters) and tags, reads notes as markdown, and lets owners add and remove
people, found by name or npub.

`index.html` is the whole app: one file, no remote scripts. It is built from
`src/`; edit there and run `node build.mjs`.

## What the shell must provide

A Myco build with ContextVM support (`cvm` with `authorize`, CEP-75), plus
`identity`, `relay`, `resource` and `upload`. `local`, `theme` and `link` are
optional.

To write notes, one of your own Blossom servers (the shell uploads there) must
be one the Soapstone server fetches from.

## Using it

On first start enter the server's `nprofile` (or `npub` and relays). The server
says which Blossom servers it uses; you can name others. The settings are kept on the phone only, as a
kind 30078 event through `local.publish`. Other apps you let read your relay can
see it. The server must have your npub in a box.

Limits that come from the shell:

- The server's relays must be public `wss://`, and Blossom servers public
  `https://` without a path.
- Answers must fit one Nostr event (no CEP-22 oversized transfer), so notes are
  listed 20 at a time, and a box with very many tags or people may not load.
- Notes come oldest first, as the server lists them.
- Profiles and name search ask your relays and the search relays (NIP-50), so
  those see what you type and whose profiles you look up.

## What it does not do

Post or delete notes, describe tags, or create boxes.

## Tests

Node 22 or newer. No packages to install.

```sh
npm test                                   # formats, markdown, client logic
MYCO_DIR=/path/to/myco npm run test:browser
MYCO_DIR=/path/to/myco SOAPSTONE_BIN=/path/to/soapstone \
  SDK_DIR=/path/to/node_modules node test/e2e.mjs
```

The browser test runs `index.html` in headless Chrome (set `CHROME` to the
binary) inside the same sandbox, content security policy and `window.napplet`
prelude as the phone, with a mock runtime behind it. `test/e2e.mjs` puts a real
Soapstone server, `nak serve --blossom` and ContextVM SDK behind it; it needs
`SDK_DIR` with `@contextvm/sdk` and `nak` on the path. Neither covers a real
phone.

## Publishing

See the comment in [publish.sh](publish.sh). It makes the app public.
