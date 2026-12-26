.PHONY: build release test test-e2e test-simulator simulator lint fmt fmt-check audit check clean install release-patch release-minor release-major \
	nix-fmt-check nix-eval nix-shell-smoke nix-check msrv

# Minimum supported Rust version, read from Cargo.toml.
MSRV := $(shell sed -n 's/^rust-version = "\(.*\)"/\1/p' Cargo.toml)

build:
	cargo build

release:
	cargo build --release

test:
	cargo nextest run --lib --bin sharepoint --no-tests=pass
	@if ls tests/*.rs 2>/dev/null | grep -q .; then \
		cargo nextest run --test '*'; \
	fi

# Live e2e tests against a real SharePoint Online tenant.
# Requires SHAREPOINT_E2E_TENANT, SHAREPOINT_E2E_REFRESH_TOKEN,
# SHAREPOINT_E2E_SITE, SHAREPOINT_E2E_LIBRARY.
test-e2e:
	cargo nextest run --test e2e

# No tenant, credentials, browser, or network access beyond loopback required.
simulator:
	cargo run --example simulator -- serve

test-simulator: build
	cargo run --example simulator -- smoke --cli target/debug/sharepoint

lint:
	cargo clippy --all-targets -- -D warnings

fmt:
	cargo fmt

fmt-check:
	cargo fmt -- --check

check: fmt-check lint test

# Fails on a RustSec advisory against a locked dependency. Needs cargo-audit
# and network access for the advisory database, so it is not part of `check`.
audit:
	cargo audit

clean:
	cargo clean

nix-fmt-check:
	nix fmt -- --check flake.nix nix/*.nix

# Evaluate every supported platform without building during evaluation.
nix-eval:
	nix flake check --all-systems --no-build --no-update-lock-file --option allow-import-from-derivation false

# Smoke-test the development shell.
nix-shell-smoke:
	nix develop --command bash -euc 'cargo --version; rustc --version; cargo nextest --version; test -d "$$RUST_SRC_PATH"'

# Build and test the native packages.
nix-check:
	nix flake check --print-build-logs --no-update-lock-file

install: check release
	cp target/release/sharepoint ~/.local/bin/sharepoint

release-patch:
	vership bump patch

release-minor:
	vership bump minor

release-major:
	vership bump major

msrv:
	cargo +$(MSRV) check --locked --all-targets
