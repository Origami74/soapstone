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

Status: in development. The core library is done. The ContextVM server, the
command line client and packaging are not, so there is nothing to run yet:
`soapstone` only prints its version.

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

The server reads YAML. Only `limits` and `admins` may be left out.

```yaml
database: /var/lib/soapstone/soapstone.db
master_key_file: /etc/soapstone/master.key   # 64 hex characters, mode 0600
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

Rust 1.88 or newer.

```sh
cargo build --release
cargo test
```

## License

MIT
