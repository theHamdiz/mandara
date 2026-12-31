{
  description = "Mandara Shell: a design-first desktop shell for sixteen Wayland compositors";

  # Prebuilt Mandara from the binary cache (.github/workflows/nix-cache.yml).
  # Nix asks before it uses these, and only honours them for trusted users;
  # the NixOS module's `programs.mandara.binaryCache.enable` adds the cache
  # system-wide. The key must match nix/nixos-module.nix.
  nixConfig = {
    extra-substituters = [ "https://mandara.cachix.org" ];
    extra-trusted-public-keys = [
      "mandara.cachix.org-1:oOp26vScHzVwCDKAGScpvgPFE8r06UQpDyCdA5u1gh8="
    ];
  };

  inputs.nixpkgs.url = "https://channels.nixos.org/nixos-unstable/nixexprs.tar.zst";
  inputs.rust-overlay = {
    url = "github:oxalica/rust-overlay";
    inputs.nixpkgs.follows = "nixpkgs";
  };

  outputs =
    {
      self,
      nixpkgs,
      rust-overlay,
    }:
    let
      inherit (nixpkgs) lib;
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems = f: lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});

      # The `mandara` binary's version (crates/mandara-app/Cargo.toml).
      version = (lib.importTOML ./crates/mandara-app/Cargo.toml).package.version;
      # The version and its date, not the commit: a commit's own hash in the
      # package would make every commit a different build, and the binary
      # cache would only ever hold the few commits it built.
      releaseUnix = import ./nix/release-date.nix {
        inherit lib version;
        changelog = builtins.readFile ./CHANGELOG.md;
      };
      websiteAssets = lib.fileset.unions [
        ./assets/cards
        ./assets/css
        ./assets/donate
        ./assets/js
        ./assets/video
      ];
      # Only what the build reads (the changelog is part of the shell). The
      # website, the guides and the Arch recipes change between releases
      # without changing Mandara, so they must not change the package either.
      src = lib.fileset.toSource {
        root = ./.;
        fileset = lib.fileset.unions [
          ./.cargo
          ./CHANGELOG.md
          ./Cargo.lock
          ./Cargo.toml
          (lib.fileset.difference ./assets websiteAssets)
          ./crates
          ./packaging/org.mandara.studio.desktop
          ./packaging/org.mandara.studio.svg
          ./packaging/pam
          ./plugins
          ./tools
          ./vendor
          ./versions.toml
          ./xtask
        ];
      };
      # Keep Rust's stdarch and LLVM from the same distributed toolchain;
      # mismatched AVX-512 VNNI signatures break the CPU inference kernels.
      rustFor = pkgs: (pkgs.extend rust-overlay.overlays.default).rust-bin.stable.latest.minimal;
      mandaraFor =
        pkgs:
        pkgs.callPackage ./nix/package.nix {
          inherit src version releaseUnix;
          rustPlatform = pkgs.makeRustPlatform {
            cargo = rustFor pkgs;
            rustc = rustFor pkgs;
          };
        };
    in
    {
      packages = forAllSystems (pkgs: rec {
        mandara = mandaraFor pkgs;
        default = mandara;
      });

      apps = forAllSystems (pkgs: {
        default = {
          type = "app";
          program = lib.getExe self.packages.${pkgs.stdenv.hostPlatform.system}.mandara;
          meta.description = "Run Mandara Shell";
        };
      });

      overlays.default = final: _prev: { mandara = mandaraFor final; };

      nixosModules = rec {
        mandara = import ./nix/nixos-module.nix self;
        default = mandara;
      };

      homeManagerModules = rec {
        mandara = import ./nix/home-manager-module.nix self;
        default = mandara;
      };
      # The name newer Home Manager documentation uses.
      homeModules = self.homeManagerModules;

      checks = forAllSystems (
        pkgs:
        let
          system = pkgs.stdenv.hostPlatform.system;
          # A minimal NixOS system with the module and Mandara Login on. A
          # container system (no kernel, firmware or boot loader) and no
          # speech synthesis keep the check's download small; neither
          # touches what the module sets up.
          nixos = lib.nixosSystem {
            modules = [
              self.nixosModules.default
              {
                nixpkgs.hostPlatform = system;
                boot.isContainer = true;
                services.speechd.enable = false;
                programs.mandara = {
                  enable = true;
                  binaryCache.enable = true;
                  greeter.enable = true;
                  monitorBrightness.enable = true;
                };
                system.stateVersion = "25.11";
              }
            ];
          };
          # The Home Manager module against the few Home Manager options it
          # sets (declared here, so the check needs no Home Manager input).
          hm = lib.evalModules {
            modules = [
              self.homeManagerModules.default
              {
                options = {
                  home.packages = lib.mkOption { type = lib.types.listOf lib.types.package; };
                  xdg.configFile = lib.mkOption {
                    type = lib.types.attrsOf (
                      lib.types.submodule { options.source = lib.mkOption { type = lib.types.path; }; }
                    );
                    default = { };
                  };
                  systemd.user.services = lib.mkOption {
                    type = lib.types.attrsOf lib.types.anything;
                    default = { };
                  };
                };
                config = {
                  _module.args.pkgs = pkgs;
                  programs.mandara = {
                    enable = true;
                    settings.bar.height = 30;
                    systemd.enable = true;
                  };
                };
              }
            ];
          };
          service = hm.config.systemd.user.services.mandara;
          cfg = hm.config.programs.mandara;
          # The file the module writes is the TOML of exactly these settings.
          configFile = hm.config.xdg.configFile."mandara/config.toml".source;
          expectedFile = (pkgs.formats.toml { }).generate "mandara-config.toml" cfg.settings;
        in
        {
          host-packages = import ./nix/tests/host-packages.nix { inherit self lib pkgs; };
          nixos-module = nixos.config.system.build.toplevel;
          compression-library =
            assert lib.assertMsg (
              lib.any (input: input.drvPath == pkgs.zstd.drvPath) self.packages.${system}.mandara.buildInputs
            ) "Mandara's compression backend requires zstd in buildInputs";
            pkgs.testers.hasPkgConfigModules {
              package = pkgs.zstd;
              moduleNames = [ "libzstd" ];
            };
          rust-intrinsics =
            pkgs.runCommand "mandara-rust-intrinsics"
              {
                nativeBuildInputs = [ (rustFor pkgs) ];
              }
              ''
                rustc --edition=2024 --crate-type=lib -D warnings --emit=obj ${./nix/tests/avx512.rs} -o $out
              '';
          # Checked while Nix evaluates (no build script): the assertions
          # fail the check with their message, the file only marks success.
          home-manager-module =
            assert lib.assertMsg (cfg.settings.bar.height == 30) "the Home Manager settings lost bar.height";
            assert lib.assertMsg (
              toString configFile == toString expectedFile
            ) "~/.config/mandara/config.toml isn't the TOML of programs.mandara.settings";
            assert lib.assertMsg (
              service.Service.ExecStart == lib.getExe cfg.package
            ) "the systemd service doesn't start the module's package";
            assert lib.assertMsg (
              lib.length hm.config.home.packages == 1
            ) "the module should add exactly one package";
            pkgs.writeText "mandara-home-manager-module" "checked\n";
        }
      );

      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShell {
          inputsFrom = [ self.packages.${pkgs.stdenv.hostPlatform.system}.mandara ];
          packages = with pkgs; [
            ((rustFor pkgs).override {
              extensions = [
                "clippy"
                "rustfmt"
              ];
            })
            rust-analyzer
          ];
          # `cargo run` builds load Vulkan, Wayland and libpam with dlopen;
          # the packaged binary has them on its RUNPATH instead.
          LD_LIBRARY_PATH = lib.makeLibraryPath (
            with pkgs;
            [
              vulkan-loader
              libGL
              wayland
              libxkbcommon
              linux-pam
            ]
          );
        };
      });

      formatter = forAllSystems (pkgs: pkgs.nixfmt-tree);
    };
}
