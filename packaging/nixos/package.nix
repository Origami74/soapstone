{
  lib,
  rustPlatform,
  # Source of the ContextVM SDK, which Cargo.toml expects at ../rs-sdk.
  contextvm-sdk,
}:
let
  root = ../..;
  # As a string, so that looking inside does not copy a whole checkout.
  sdkPath = contextvm-sdk.outPath or (toString contextvm-sdk);
  sdk = lib.cleanSourceWith {
    name = "rs-sdk";
    src = contextvm-sdk;
    filter =
      path: type:
      !(type == "directory" && (baseNameOf path == "target" || baseNameOf path == ".git"));
  };
in
lib.throwIfNot (builtins.pathExists (sdkPath + "/Cargo.toml"))
  ''
    soapstone: no ContextVM SDK source. Override the flake input, for example
      --override-input contextvm-sdk git+file:///path/to/rs-sdk
    or in your flake
      inputs.soapstone.inputs.contextvm-sdk.follows = "rs-sdk";
  ''
  (
    rustPlatform.buildRustPackage {
      pname = "soapstone";
      version = (lib.importTOML (root + "/Cargo.toml")).package.version;

      src = lib.fileset.toSource {
        inherit root;
        fileset = lib.fileset.unions [
          (root + "/Cargo.toml")
          (root + "/Cargo.lock")
          (root + "/src")
          (root + "/tests")
        ];
      };
      cargoLock.lockFile = root + "/Cargo.lock";

      # Beside the unpacked source, where the path dependency points.
      postUnpack = ''
        cp -r ${sdk} rs-sdk
        chmod -R u+w rs-sdk
      '';

      # nixpkgs asks for the system SQLite; use the bundled copy, as the other
      # builds do.
      preBuild = ''
        export LIBSQLITE3_SYS_USE_PKG_CONFIG=0
      '';

      # `cargo test` is run in development; the package build only builds.
      doCheck = false;

      meta = {
        description = "Markdown notes for people and LLM agents, over ContextVM";
        license = lib.licenses.mit;
        mainProgram = "soapstone";
      };
    }
  )
