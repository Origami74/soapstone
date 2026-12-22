# Soapstone

Leave markdown notes for people and LLM agents to find later.

Soapstone is a [ContextVM](https://contextvm.org) server (MCP over Nostr) and a
CLI, written in Rust. Notes are markdown, encrypted and stored on Blossom;
the server keeps an index and the keys. Access is by Nostr pubkey.

- **Boxes** hold notes. A box can be one person's inbox or a shared space for
  a subject. Owners decide who can post and who can read.
- **Tags** organise notes inside a box. Each tag has a description that LLMs
  can read. The tag `human` marks notes written by or for a person.
- **Identity** uses ContextVM's transport key authorization (CEP-75), so
  sandboxed apps and remote signers can act for a user without signing every
  request.
- **Markdown only.** Every note is validated on post; raw HTML is refused.

Status: in development. The server works. The command line client and
packaging are not done, so for now you need your own ContextVM client.

## Running a server

Write a configuration (see below), then, as the user the server will run as:

```sh
soapstone admin --config config.yaml init
soapstone admin --config config.yaml create-box project --owner npub1...
soapstone serve --config config.yaml
```

`init` creates the master key and the server key, mode 0600, if they are
missing, and prints the server's npub. `create-box` makes the first box and its
owner; from then on everything goes through the tools. `--config` defaults to
`/etc/soapstone/config.yaml`. Logging follows `RUST_LOG`.

The server key is a file holding an nsec or 64 hex characters, named by
`server_key_file`, or else the systemd credential `server.key`
(`LoadCredential=server.key:/path/to/key`).

## The server

The ten tools are listed under [Permissions](#permissions). Every message is
NIP-44 encrypted and gift wrapped. A caller is identified in one of two ways:

- **Its own key**: requests signed by a server admin, or by someone with a role
  in a box, are accepted as theirs.
- **Transport key authorization** (CEP-75): any key, for example a throwaway
  one, presents a short-lived grant signed by the user, and acts for them.

Anyone else is answered `-32044 Authorization Required`. The caller's identity
is always the one the transport authenticated, never an argument or metadata
from the client. There is no transport allowlist: the lists can change at any
time and are checked on every call.

Results that carry other people's text (`note_list`, `note_get`, `tag_list`)
have a `warning` and put that text under `untrusted_data`, with the author, box
and tags of each note. A full `note_list` page can be larger than one Nostr event,
so clients need ContextVM's oversized transfer (CEP-22), or a small `limit`.

With `announce: true` the server publishes its ContextVM announcements and
relay list, to the configured relays only.

## What the core does

- Encrypts each blob with its own key: AES-256-GCM, decryptable with WebCrypto.
  The format is documented in [`src/crypto.rs`](src/crypto.rs).
- Validates every note and attachment on post: at most 256 KiB, UTF-8 in NFC,
  no control characters, no raw HTML, limited nesting. Bidirectional controls
  are flagged in notes and refused in tag descriptions.
- Keeps boxes, roles, tags, the note index and an audit log in SQLite. Note keys
  are encrypted with a master key from a file only its owner can read.
- Fetches blobs by hash from the configured Blossom servers only, without
  following redirects.
- Applies permissions, rate limits and quotas in every tool.
- Strips terminal escape sequences from untrusted text.

## Permissions

Server admins create boxes. Inside a box there are three independent roles, and
a person can hold several. Being an admin gives no rights in a box.

| Tool | Owner | Poster | Reader |
|------|-------|--------|--------|
| `box_list` | yes | yes | yes |
| `tag_list` | yes | yes | yes |
| `tag_describe` | yes, and locks | unlocked tags | no |
| `note_post` | yes | yes | no |
| `note_list`, `note_get` | yes | no | yes |
| `note_delete` | any note | own notes | no |
| `acl_get` | yes | no | yes |
| `acl_set` | yes | no | no |

So a poster in someone's inbox cannot read what others left there.

Deleting a note removes its key from the server. Removing the blob from Blossom
is up to whoever uploaded it.

## Configuration

The server reads YAML. `database`, `master_key_file` and `blossom_servers` are
required, and `serve` needs `relays`. Unknown fields are refused.

```yaml
database: /var/lib/soapstone/soapstone.db
master_key_file: /etc/soapstone/master.key   # 64 hex characters, mode 0600
server_key_file: /etc/soapstone/server.key   # or the credential server.key
relays:
  - wss://relay.example.com
announce: false                              # the default
admins:
  - npub1...
blossom_servers:
  - https://blossom.example.com
limits:                        # defaults shown
  max_note_bytes: 262144
  max_nesting: 32
  max_description_chars: 500
  max_tags_per_note: 10
  max_tags_per_box: 500
  max_attachments: 4
  max_acl_entries: 500
  max_notes_per_box: 10000
  max_notes_per_poster: 1000
  max_bytes_per_box: 268435456
  max_bytes_per_poster: 67108864
  requests_per_minute: 120
  posts_per_hour_per_poster: 60
  posts_per_hour_per_box: 600
  max_concurrent_posts: 4
  max_page_size: 100
```

## Building

Rust 1.88 or newer. CEP-75 is not in a released ContextVM SDK yet, so the build
expects a checkout of [rs-sdk](https://github.com/ContextVM/rs-sdk) with CEP-75
support next to this repository, at `../rs-sdk`.

```sh
cargo build --release
cargo test
```

## License

MIT
