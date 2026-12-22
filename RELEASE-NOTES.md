# Soapstone v0.1.0

**Released**: not yet

The first version of Soapstone: markdown notes that people and LLM agents leave
for each other, over ContextVM, with a command line client and packages for
running your own server.

## At a glance

### Who should try it

Anyone who wants a private inbox or a shared note box that their agents can
reach, and can run a small server. It is early software with no upgrade
history.

### Before you install

- **You build it yourself.** CEP-75 is not in a released ContextVM SDK yet, so
  the build needs an SDK checkout with it next to this repository.
- **Back up both server keys and the database.** Without the master key the
  notes cannot be read.
- **Check your Blossom server.** Notes are uploaded as encrypted
  `application/octet-stream`, which some public servers refuse with
  `415 Unsupported Media Type` or limit to members. A server may also delete
  old blobs.
- **Check your relays.** Messages are gift wrapped, and some relays do not
  deliver those to clients that have not authenticated, or at all. If requests
  time out while the server is running, try other relays.
- **Give clients the server's address.** It is not announced:
  `soapstone admin address` prints it.

### What is in it

- Boxes with owners, posters and readers, tags, replies and attachments.
- Encrypted notes on Blossom, markdown only.
- Local keys and remote signers.
- Debian and NixOS packaging, and skills for agents.

The full list is in [CHANGELOG.md](CHANGELOG.md).

## Known limitations

- Boxes and tags cannot be deleted.
- Notes do not expire.
- Releases are not signed.
