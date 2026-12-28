# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- A ContextVM server with boxes, owner, poster and reader roles, tags with
  descriptions, replies and attachments.
- Notes are markdown, validated on post, with raw HTML refused, and stored on
  Blossom encrypted with a key per blob.
- Transport key authorization (CEP-75), so a session key can act for a user.
- Rate limits, quotas and protection against a change being sent again.
- The `soapstone` command line client, with local keys and remote signers
  (NIP-46).
- Servers are unannounced unless the configuration says otherwise.
- A Debian package, a Nix package and a NixOS module.
- Agent skills for use with and without the command line client.
- A napplet for reading boxes, notes and tags on a phone, and for managing who
  has access, in [napplet/](napplet/README.md).
- The napplet writes notes and replies.
- The napplet asks only for the server address; the rest is under Advanced.
- `server_info` names the server's Blossom servers, so the address is all a
  client needs.
- `box_list` tells owners and readers how many notes a box has.
- Clients that ask for explicit payment gating are accepted, although nothing
  is paid.
