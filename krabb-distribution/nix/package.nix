{ lib, rustPlatform }:

let
  root = ../..;
  workspace = (lib.importTOML (root + "/Cargo.toml")).workspace.package;

  # Only what the build reads, so documentation and site changes keep the same derivation.
  sources = lib.fileset.toSource {
    inherit root;

    fileset = lib.fileset.unions [
      (root + "/Cargo.toml")
      (root + "/Cargo.lock")
      (root + "/krabb")
      (root + "/krabb-core")
      (root + "/krabb-daemon")
      (root + "/krabb-libs")
      (root + "/krabb-plugins")
      (root + "/krabb-runtime")
    ];
  };
in
rustPlatform.buildRustPackage {
  pname = "krabb";
  version = workspace.version;
  src = sources;

  cargoLock.lockFile = root + "/Cargo.lock";
  cargoBuildFlags = [
    "-p"
    "krabb"
    "-p"
    "krabb-daemon"
  ];

  # The workspace tests run in Krabb's own CI; this build only packages the binaries.
  doCheck = false;

  # Nix owns these binaries, so `krabb update` points at Nix instead of replacing them.
  postInstall = ''
    mkdir -p "$out/share/krabb"
    echo '{"by": "Nix", "update": "nix profile upgrade krabb"}' > "$out/share/krabb/krabb.managed"
  '';

  meta = {
    description = "A small, self-hosted agent that answers in your terminal and your chat apps";
    homepage = "https://krabb.sh";
    license = lib.licenses.asl20;
    mainProgram = "krabb";
    platforms = lib.platforms.linux ++ lib.platforms.darwin;
  };
}
