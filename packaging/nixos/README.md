# Soapstone on NixOS

The flake has the package and `nixosModules.default`. It takes the ContextVM SDK
source as the input `contextvm-sdk`, which has no usable default: give it a
checkout. Nix 2.26 or newer.

## Deploying from two local checkouts

Copy both repositories to the host, without their build output:

```sh
rsync -a --exclude target soapstone rs-sdk host:src/
```

In the flake of the host's configuration, with the full paths:

```nix
{
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    rs-sdk = {
      url = "git+file:///home/you/src/rs-sdk";
      flake = false;
    };
    soapstone = {
      url = "git+file:///home/you/src/soapstone";
      inputs.nixpkgs.follows = "nixpkgs";
      inputs.contextvm-sdk.follows = "rs-sdk";
    };
  };

  outputs = { nixpkgs, soapstone, ... }: {
    nixosConfigurations.host = nixpkgs.lib.nixosSystem {
      system = "x86_64-linux";
      modules = [
        ./configuration.nix
        soapstone.nixosModules.default
        ./soapstone.nix
      ];
    };
  };
}
```

`git+file` takes what is checked out in each repository; add `?ref=<branch>` for
another branch. The checkouts should be owned by the user who runs
`nixos-rebuild`.

`soapstone.nix`:

```nix
{
  services.soapstone = {
    enable = true;
    serverKeyFile = "/var/lib/secrets/soapstone/server.key";
    masterKeyFile = "/var/lib/secrets/soapstone/master.key";
    settings = {
      relays = [ "wss://relay.example.com" ];
      blossom_servers = [ "https://blossom.example.com" ];
      admins = [ "npub1..." ];
    };
  };
}
```

Then:

```sh
nixos-rebuild switch --flake .#host --sudo
sudo install -d -m 700 /var/lib/secrets/soapstone
sudo soapstone-admin init --keys-dir /var/lib/secrets/soapstone   # prints the npub
sudo soapstone-admin create-box inbox --owner npub1...
sudo systemctl start soapstone
sudo soapstone-admin address   # npub, nprofile and relays for clients
journalctl -u soapstone
```

The service is skipped until both key files exist, and starts at boot from then
on. After copying new sources, run `nix flake update soapstone rs-sdk` and
rebuild.

## Options

| Option | What |
|--------|------|
| `enable` | Run the server |
| `serverKeyFile`, `masterKeyFile` | Paths of the key files on the host |
| `settings` | The server configuration (see the main README) |
| `package` | Set by the flake |

The keys are passed with `LoadCredential`, so they can stay readable by root
only. They are never copied into the Nix store. `settings` is, so it holds no
secrets. The database is in `/var/lib/soapstone`. Back it up with the keys.

### agenix and sops-nix

Point the key options at the decrypted files:

```nix
services.soapstone.serverKeyFile = config.age.secrets.soapstone-server.path;
services.soapstone.masterKeyFile = config.age.secrets.soapstone-master.path;
# sops-nix: config.sops.secrets."soapstone/server-key".path
```

Make new keys to encrypt with
`soapstone admin --config ../config.example.yaml init --keys-dir <dir>`.

## Without flakes

```nix
{ pkgs, ... }:
{
  imports = [ /home/you/src/soapstone/packaging/nixos ];
  services.soapstone.package =
    pkgs.callPackage /home/you/src/soapstone/packaging/nixos/package.nix {
      contextvm-sdk = /home/you/src/rs-sdk;
    };
}
```

## The package alone, and the test

From this repository:

```sh
make -C packaging nix
make -C packaging nix-test
```

The test ([test.nix](test.nix)) boots a VM with a local relay, makes keys and a
box, and checks that the command line client reaches the server.
