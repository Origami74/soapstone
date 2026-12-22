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

Status: design. Nothing to run yet.

## License

MIT
