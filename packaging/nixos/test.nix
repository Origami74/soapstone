# VM test: the module starts the server against a local relay, and the command
# line client reaches it.
{ pkgs, module }:
pkgs.testers.runNixOSTest {
  name = "soapstone";

  nodes.machine = {
    imports = [ module ];

    services.nostr-rs-relay = {
      enable = true;
      port = 7777;
    };

    services.soapstone = {
      enable = true;
      serverKeyFile = "/var/lib/secrets/server.key";
      masterKeyFile = "/var/lib/secrets/master.key";
      settings = {
        relays = [ "ws://127.0.0.1:7777" ];
        # Nothing here posts notes, so no Blossom server runs.
        blossom_servers = [ "http://127.0.0.1:3000" ];
      };
    };
  };

  testScript = ''
    import re

    def npub(output):
        found = re.search(r"server: (npub1[0-9a-z]+)", output)
        assert found, output
        return found.group(1)

    machine.wait_for_unit("multi-user.target")
    machine.wait_for_unit("nostr-rs-relay.service")
    machine.wait_for_open_port(7777)

    # Without keys the unit is skipped, not failed.
    machine.fail("systemctl is-active soapstone.service")
    machine.fail("systemctl is-failed soapstone.service")

    machine.succeed("install -d -m 700 /var/lib/secrets /root/client")
    server = npub(machine.succeed("soapstone-admin init --keys-dir /var/lib/secrets"))
    # A second server key serves as the client's secret key.
    client = npub(machine.succeed("soapstone-admin init --keys-dir /root/client"))

    machine.succeed(f"soapstone-admin create-box project --owner {client}")
    machine.succeed("systemctl start soapstone.service")
    machine.wait_for_unit("soapstone.service")
    machine.wait_until_succeeds("journalctl -u soapstone.service | grep -q serving")

    owner = machine.succeed("stat -c '%U %a' /var/lib/soapstone/soapstone.db").strip()
    assert owner == "soapstone 600", owner

    cli = "HOME=/root soapstone"
    machine.succeed(f"{cli} account login --nsec --secret-storage file < /root/client/server.key")
    machine.succeed(f"{cli} remote add project {server} --relay ws://127.0.0.1:7777")
    machine.wait_until_succeeds(f"{cli} boxes project | grep -q project")
    machine.succeed(f"{cli} tags project --describe design 'Decisions'")
    machine.succeed(f"{cli} tags project | grep -q Decisions")
  '';
}
