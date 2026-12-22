# Packaging targets. The ContextVM SDK is a path dependency: set SDK_DIR if its
# checkout is not next to this repository.
#
#   make deb        .deb in the pinned container, into deploy/
#   make nix        the Nix package
#   make nix-test   the NixOS VM test (Linux with KVM)

SHELL := /bin/bash
REPO := $(abspath $(dir $(abspath $(lastword $(MAKEFILE_LIST))))/..)
SDK_DIR ?= $(REPO)/../rs-sdk
SDK := $(abspath $(SDK_DIR))

# From a git checkout only tracked files are copied to the Nix store, which
# leaves build output behind.
SDK_REF = $(if $(wildcard $(SDK)/.git),git+file://,path:)$(SDK)
NIX_FLAGS = --override-input contextvm-sdk "$(SDK_REF)"

.PHONY: deb nix nix-test

deb:
	SDK_DIR="$(SDK)" bash "$(REPO)/packaging/debian/build-deb-container.sh"

nix:
	cd "$(REPO)" && nix build .#soapstone $(NIX_FLAGS)

nix-test:
	cd "$(REPO)" && nix build -L .#checks.$$(nix eval --raw --impure --expr builtins.currentSystem).nixos $(NIX_FLAGS)
