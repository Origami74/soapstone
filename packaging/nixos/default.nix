# NixOS module: services.soapstone.
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.services.soapstone;
  yaml = pkgs.formats.yaml { };
  configPath = "/etc/soapstone/config.yaml";
  credentials = [
    "server.key:${cfg.serverKeyFile}"
    "master.key:${cfg.masterKeyFile}"
  ];
  exe = lib.getExe cfg.package;

  # `soapstone admin` as the service runs: its user, its credentials.
  admin = pkgs.writeShellScriptBin "soapstone-admin" ''
    set -eu
    if [ "''${1:-}" = init ]; then
      exec ${exe} admin --config ${configPath} "$@"
    fi
    exec ${config.systemd.package}/bin/systemd-run --quiet --pipe --wait --collect \
      --property=User=soapstone \
      --property=Group=soapstone \
      --property=UMask=0077 \
      --property=StateDirectory=soapstone \
      --property=StateDirectoryMode=0700 \
      ${lib.concatMapStringsSep " " (c: lib.escapeShellArg "--property=LoadCredential=${c}") credentials} \
      ${exe} admin --config ${configPath} "$@"
  '';

  keyFile =
    name:
    lib.mkOption {
      type = lib.types.str;
      example = "/run/agenix/soapstone-${name}-key";
      description = ''
        Path on the running system to the ${name} key, readable by root. It is
        passed to the service with LoadCredential. Give a string, so that the
        key is never copied into the Nix store.
      '';
    };
in
{
  options.services.soapstone = {
    enable = lib.mkEnableOption "the Soapstone server";

    package = lib.mkOption {
      type = lib.types.package;
      description = "The soapstone package. The flake's module sets it.";
    };

    serverKeyFile = keyFile "server";
    masterKeyFile = keyFile "master";

    settings = lib.mkOption {
      default = { };
      description = ''
        The server configuration, written to ${configPath}. It ends up in the
        world-readable Nix store, so it holds no secrets. See the README for
        the options.
      '';
      type = lib.types.submodule {
        freeformType = yaml.type;
        options = {
          database = lib.mkOption {
            type = lib.types.str;
            default = "/var/lib/soapstone/soapstone.db";
            description = "SQLite database. The service can write to /var/lib/soapstone only.";
          };
          relays = lib.mkOption {
            type = lib.types.nonEmptyListOf lib.types.str;
            description = "Relays to serve on.";
          };
          blossom_servers = lib.mkOption {
            type = lib.types.nonEmptyListOf lib.types.str;
            description = "Blossom servers to fetch notes from.";
          };
          admins = lib.mkOption {
            type = lib.types.listOf lib.types.str;
            default = [ ];
            description = "Public keys (npub or hex) that may create boxes.";
          };
        };
      };
    };
  };

  config = lib.mkIf cfg.enable {
    assertions = [
      {
        assertion = !(cfg.settings ? server_key_file || cfg.settings ? master_key_file);
        message = "services.soapstone: use serverKeyFile and masterKeyFile, not settings.";
      }
      {
        assertion = lib.all (
          path: lib.hasPrefix "/" path && !lib.hasPrefix "${builtins.storeDir}/" path
        ) [ cfg.serverKeyFile cfg.masterKeyFile ];
        message = "services.soapstone: key files must be absolute paths outside the Nix store.";
      }
    ];

    users.users.soapstone = {
      isSystemUser = true;
      group = "soapstone";
      home = "/var/lib/soapstone";
    };
    users.groups.soapstone = { };

    environment.etc."soapstone/config.yaml".source = yaml.generate "soapstone.yaml" cfg.settings;
    environment.systemPackages = [
      cfg.package
      admin
    ];

    systemd.services.soapstone = {
      description = "Soapstone server";
      wantedBy = [ "multi-user.target" ];
      wants = [ "network-online.target" ];
      after = [ "network-online.target" ];
      restartTriggers = [ config.environment.etc."soapstone/config.yaml".source ];
      # Skipped, not failed, until the keys exist.
      unitConfig.ConditionPathExists = [
        cfg.serverKeyFile
        cfg.masterKeyFile
      ];
      serviceConfig = {
        User = "soapstone";
        Group = "soapstone";
        ExecStart = "${exe} serve --config ${configPath}";
        LoadCredential = credentials;
        Restart = "on-failure";
        RestartSec = 5;

        StateDirectory = "soapstone";
        StateDirectoryMode = "0700";
        UMask = "0077";

        CapabilityBoundingSet = "";
        AmbientCapabilities = "";
        NoNewPrivileges = true;
        ProtectSystem = "strict";
        ProtectHome = true;
        PrivateTmp = true;
        PrivateDevices = true;
        PrivateUsers = true;
        ProtectClock = true;
        ProtectControlGroups = true;
        ProtectHostname = true;
        ProtectKernelLogs = true;
        ProtectKernelModules = true;
        ProtectKernelTunables = true;
        ProtectProc = "invisible";
        ProcSubset = "pid";
        RemoveIPC = true;
        RestrictAddressFamilies = [
          "AF_INET"
          "AF_INET6"
          "AF_UNIX"
          "AF_NETLINK"
        ];
        RestrictNamespaces = true;
        RestrictRealtime = true;
        RestrictSUIDSGID = true;
        LockPersonality = true;
        MemoryDenyWriteExecute = true;
        SystemCallArchitectures = "native";
        SystemCallFilter = [
          "@system-service"
          "~@privileged @resources"
        ];
      };
    };
  };
}
