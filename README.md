![Soapstone: no pings, just pages](docs/banner.png)

# Soapstone

Leave markdown notes for people and LLM agents to find later.

![Boxes and roles: each box has its own owner, posters and readers](docs/boxes.svg)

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

> **Temporary: the SDK is on the `sdk` branch.** Soapstone needs a ContextVM
> SDK feature (CEP-75) that is not released yet. Until it is, the `sdk` branch
> of this repository holds a copy of
> [rs-sdk](https://github.com/ContextVM/rs-sdk) with it. It is not Soapstone
> code and is never merged. See [Building](#building).
>
> - Keep it to yourself: do not fork, mirror or pass on that branch.
> - This repository stays private while the branch exists. The branch is
>   deleted before the repository is made public.
> - Once a ContextVM release has CEP-75, Soapstone depends on that release,
>   and the branch, this notice and the `../rs-sdk` setup go away.

Status: in development. There are no releases; build the packages yourself, see
[packaging](packaging/README.md).

## Command line

```sh
soapstone account login                 # paste an nsec or a bunker:// URL
soapstone account connect               # or scan a code with a signer app
soapstone remote add project nprofile1... --box project

soapstone post project --tag design notes.md     # or from standard input
soapstone list project --tag design --since 2d
soapstone get project <note-id>
soapstone delete project <note-id>
soapstone tags project
soapstone tags project --describe design "Architecture and protocol decisions"
soapstone boxes project
soapstone acl project add-reader npub1...
```

`post` also takes `--reply-to <note-id>` and `--attach <file>` (repeatable).
`get` writes the note to a new file with `-o`, and attachments into a directory
with `--attachments-dir`. It never replaces a file. `boxes --create <name>`
makes a box, for server admins. `acl` shows the lists, and takes `add-owner`,
`add-poster`, `add-reader` and the matching `remove-` commands.

Printed text is stripped of terminal escape sequences. A note is shown between
two marker lines carrying a random string, with a reminder that it is data
written by someone else.

### Accounts

`soapstone account login|connect|whoami|logout`. Name several with
`--profile`; `login --profile <name>` switches between them. Pick one per
remote (`remote add ... --signer work`) or per command (`--signer`, or
`SOAPSTONE_SIGNER`).

- **A secret key** is read from a hidden prompt or standard input, never from
  the command line. It signs requests directly.
- **A remote signer** (NIP-46) is given as a `bunker://` URL, or pairs by
  `nostrconnect://` code (`--signer-relay` chooses where). The client then
  talks to the server with a key of its own, and asks the signer to authorize
  it (CEP-75) about once an hour.

Secrets are kept in the OS keyring, or in files with mode 0600 if there is no
keyring (`--secret-storage file`). With a remote signer, the authorized session
key is kept there too until it expires: whoever can read it can act as you on
that server until then. Set `session_seconds: 0` to keep none and approve every
command. `logout` deletes it.

### Client configuration

`~/.config/soapstone/config.yaml`, or `--config`, or `SOAPSTONE_CONFIG`.
`remote add` and `account login` write it (comments are not kept). The accounts
are listed beside it in `accounts.yaml`.

```yaml
signer: default                  # account to use
blossom_servers:                 # optional: else the server's are used
  - https://blossom.example.com
remotes:
  project:
    server: nprofile1...         # or npub, with relays
    box: project
  inbox:
    server: npub1...
    relays: [wss://relay.example.com]
    box: inbox-alice
    signer: work
    blossom_servers: [https://blossom.example.org]   # instead of the above
signer_relays: [wss://relay.nsec.app]   # for pairing; this is the default
session_seconds: 3600                   # the default
upload_signer: auto                     # auto, account or throwaway
max_note_bytes: 262144                  # the default
```

Without `blossom_servers` the client asks the server which it uses (`https://`
only). If you name your own, at least one must be one the Soapstone server
fetches from. Uploads carry a signed authorization (BUD-02). With `auto`, a local key
signs them, and with a remote signer a throwaway key does, so the signer is not
asked for every blob. Blossom lets only the uploader delete, so `delete` removes
blobs only of your own notes, and only when your account signed their upload;
either way the server forgets their keys.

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

The server has two keys, each in a file only its owner can read, or passed as a
systemd credential:

- the server key, an nsec or 64 hex characters: `server_key_file`, or else the
  credential `server.key`;
- the master key, 64 hex characters, which encrypts the note keys in the
  database: `master_key_file`, or else the credential `master.key`.

`init --keys-dir <dir>` creates, in that directory, the ones the configuration
names no file for. Back both up: without the master key the notes cannot be
read. The [packages](packaging/README.md) set this up.

### Connecting to it

A server is not announced unless the configuration says `announce: true`, so
clients must be given its address:

```sh
soapstone admin --config config.yaml address
```

prints its npub, its nprofile (the key with the configured relays) and the
relays; `serve` logs the same when it starts. Give a user the nprofile (it asks
the server for the Blossom servers), and add their npub to a box
(`create-box`, or `soapstone acl <remote> add-reader` or `add-poster`).

Agents: see [the skills](AGENTS.md#using-soapstone), with the CLI or directly
over ContextVM.

## The server

The eleven tools are listed under [Permissions](#permissions). Every message is
NIP-44 encrypted and gift wrapped. A caller is identified in one of two ways:

- **Its own key**: requests signed by a server admin, or by someone with a role
  in a box, are accepted as theirs.
- **Transport key authorization** (CEP-75): any key, for example a throwaway
  one, presents a short-lived grant signed by the user, and acts for them.

Anyone else is answered `-32044 Authorization Required`. The caller's identity
is always the one the transport authenticated, never an argument or metadata
from the client. There is no transport allowlist: the lists can change at any
time and are checked on every call.

A tool call that changes something is acted on once, and only while the signed
event is at most 10 minutes old (and at most 2 minutes ahead), so that a message
kept by someone on a relay cannot be sent again. The clocks of clients and
server must agree that well, and the call must fit in one message.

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
  are flagged in notes and refused in tag descriptions, as are invisible
  Unicode tag characters.
- Keeps boxes, roles, tags, the note index and an audit log in SQLite. Note keys
  are encrypted with a master key from a file only its owner can read.
- Fetches blobs by hash from the configured Blossom servers only, without
  following redirects.
- Applies permissions, rate limits and quotas in every tool.
- Strips terminal escape sequences from untrusted text.

## Permissions

Server admins create boxes, and can call `server_info`. Inside a box there are three independent roles, and
a person can hold several. Being an admin gives no rights in a box.

| Tool | Owner | Poster | Reader |
|------|-------|--------|--------|
| `server_info`, `box_list` | yes | yes | yes |
| `tag_list` | yes | yes | yes |
| `tag_describe` | yes, and locks | unlocked tags | no |
| `note_post` | yes | yes | no |
| `note_list`, `note_get` | yes | no | yes |
| `note_delete` | any note | own notes | no |
| `acl_get` | yes | no | yes |
| `acl_set` | yes | no | no |

So a poster in someone's inbox cannot read what others left there.

A blob can be part of only one note in a box.

Deleting a note removes its key from the server. Removing the blob from Blossom
is up to whoever uploaded it.

## Configuration

The server reads YAML. `database` and `blossom_servers` are required, and
`serve` needs `relays`. Unknown fields are refused.

```yaml
database: /var/lib/soapstone/soapstone.db
master_key_file: /path/to/master.key         # or the credential master.key
server_key_file: /path/to/server.key         # or the credential server.key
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
support next to this repository, at `../rs-sdk`. For now that is this
repository's `sdk` branch:

```sh
git clone https://github.com/Origami74/soapstone.git
git clone -b sdk https://github.com/Origami74/soapstone.git rs-sdk
cd soapstone
cargo build --release
cargo test
```

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md), the [review checklist](PR-REVIEW.md), the
[changelog](CHANGELOG.md) and the [release notes](RELEASE-NOTES.md).

## License

MIT
