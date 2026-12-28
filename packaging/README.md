# Packaging

A Debian package and a Nix package with a NixOS module
([nixos/README.md](nixos/README.md)).

## The SDK checkout

The build needs a checkout of the ContextVM SDK with CEP-75 support, which is
not in a release yet. Put it next to this repository, as `rs-sdk`, or point
`SDK_DIR` at it. Both packages are built from the two checkouts as they are.

For now the checkout is the `cep-75-with-fixes` branch of [Origami74/rs-sdk](https://github.com/Origami74/rs-sdk),
as explained in the [README](../README.md):
`git clone -b cep-75-with-fixes https://github.com/Origami74/rs-sdk.git rs-sdk`.

| Target | Result |
|--------|--------|
| `make -C packaging deb` | `deploy/soapstone_<version>_<arch>.deb` |
| `make -C packaging nix` | `result` |
| `make -C packaging nix-test` | the NixOS VM test; Linux with KVM |

## Debian and Ubuntu

`make deb` needs Docker. It builds in an Ubuntu image pinned by digest
([build-floor.env](build-floor.env)) and fails if a binary needs a newer glibc
than the floor declared there. The package is for the architecture Docker runs
on; set `DOCKER_PLATFORM=linux/amd64` to build for another.

```sh
sudo apt install ./soapstone_*.deb
sudo soapstone-admin init                     # make the keys; prints the npub
sudoedit /etc/soapstone/config.yaml           # relays, Blossom servers, admins
sudo soapstone-admin create-box inbox --owner npub1...
sudo systemctl start soapstone
sudo soapstone-admin address                  # what to give clients
journalctl -u soapstone
```

| Path | What |
|------|------|
| `/etc/soapstone/config.yaml` | Configuration, seeded once and never overwritten |
| `/etc/soapstone/server.key`, `master.key` | Keys, readable by root only |
| `/var/lib/soapstone/` | The database, owned by the `soapstone` user |

The service gets the keys through `LoadCredential`, runs as `soapstone` and is
sandboxed. It is enabled on installation and skipped until the keys exist.
`soapstone-admin` runs `soapstone admin` with the same user and keys.

Back up the keys and the database. Removing or purging the package keeps them;
purging deletes the configuration.
