# Otto development and macOS acceptance checks. See docs/development.md.
# Tests use no live provider credentials; tool/dependency setup may use network.

BINARY := otto
INSTALL_DIR ?= $(HOME)/.local/bin
SKILLS_INSTALL_DIR ?= $(HOME)/.otto/skills
GO ?= go

CHAT_CONNECTOR_DIR := chat-connector

.PHONY: setup-git-hooks all build run install check-fast mutants-diff check check-tests check-linux rust-fmt rust-lint rust-test scripts-test license-check bump release-tag test-tui connect-check connect-build clean help test-encrypted-sessions lint-encrypted-sessions test-keychain-acceptance test-keychain-acceptance-python test-keychain-acceptance-native sandbox-acceptance outbound-network-acceptance

all: build

outbound-network-acceptance: ## run offline outbound-network capability and boundary tests
	cargo test --locked --offline -q -p otto-http-transport --lib destination::
	cargo test --locked --offline -q -p otto-sandbox --lib network::proxy::
	cargo test --locked --offline -q -p otto-shell-tool --lib proxy_failure_is_not_a_permission_denial
	cargo test --locked --offline -q -p otto-web-tools
	cargo test --locked --offline -q -p otto-controller --test definition_parity
	cargo test --locked --offline -q -p otto-provider --lib -- routes_keep_the_configured_origin message_redirect_is_not_followed
	cargo test --locked --offline -q -p otto-mcp --lib -- service_scope_preserves_local redirect_not_followed_is_transport_error
	cargo test --locked --offline -q -p otto-assembly --lib -- denied_and_filtered_planned_networks proxy_failures_log_only_fixed_codes
	cargo test --locked --offline -q -p otto-sandbox --lib -- network_rules_are_ip_only filtered_is_closed_without_driver_parameters_and_exceptions_are_literal
	cargo test --locked --offline -q -p otto-controller --lib sandbox_amendment

build: ## compile the Rust binary (release) to ./$(BINARY)
	cargo build --release
	cp target/release/$(BINARY) ./$(BINARY)

run: ## start Otto in the foreground with the settings from otto.env (run `build` first)
	./scripts/otto.sh

install: build connect-build ## install Otto, otto-connect and bundled skills
	install -d "$(INSTALL_DIR)"
	install -m 0755 ./$(BINARY) "$(INSTALL_DIR)/$(BINARY)"
	install -m 0755 target/otto-connect "$(INSTALL_DIR)/otto-connect"
	install -d "$(SKILLS_INSTALL_DIR)/sandbox-setup"
	install -m 0644 assets/skills/sandbox-setup/SKILL.md "$(SKILLS_INSTALL_DIR)/sandbox-setup/SKILL.md"
	install -d "$(SKILLS_INSTALL_DIR)/rust-best-practices/references"
	install -m 0644 assets/skills/rust-best-practices/SKILL.md "$(SKILLS_INSTALL_DIR)/rust-best-practices/SKILL.md"
	install -m 0644 assets/skills/rust-best-practices/LICENSE "$(SKILLS_INSTALL_DIR)/rust-best-practices/LICENSE"
	install -m 0644 assets/skills/rust-best-practices/references/sources.md "$(SKILLS_INSTALL_DIR)/rust-best-practices/references/sources.md"
	install -d "$(SKILLS_INSTALL_DIR)/otto-guide/references"
	install -m 0644 assets/skills/otto-guide/SKILL.md "$(SKILLS_INSTALL_DIR)/otto-guide/SKILL.md"
	install -m 0644 docs/manual/getting-started.md docs/manual/slash-commands.md docs/manual/troubleshooting.md "$(SKILLS_INSTALL_DIR)/otto-guide/references/"
	install -d "$(SKILLS_INSTALL_DIR)/rex"
	install -m 0644 assets/skills/rex/SKILL.md "$(SKILLS_INSTALL_DIR)/rex/SKILL.md"
	install -d "$(SKILLS_INSTALL_DIR)/agent-message"
	install -m 0644 assets/skills/agent-message/SKILL.md "$(SKILLS_INSTALL_DIR)/agent-message/SKILL.md"

setup-git-hooks: ## install the pre-commit hook (Gitleaks, code limits) for this clone and its worktrees
	@command -v gitleaks >/dev/null || { echo "Install gitleaks first (macOS: brew install gitleaks)"; exit 1; }
	@hooks="$$(git rev-parse --git-path hooks)"; \
	if [ -L "$$hooks/pre-commit" ] || { [ -e "$$hooks/pre-commit" ] && ! cmp -s scripts/pre-commit "$$hooks/pre-commit"; }; then \
	  echo "Existing pre-commit hook differs; integrate scripts/pre-commit without overwriting it"; exit 1; \
	fi; \
	mkdir -p "$$hooks" && install -m 0755 scripts/pre-commit "$$hooks/pre-commit"

rust-fmt: ## fail if any Rust file is not rustfmt-formatted
	cargo fmt --all -- --check

rust-lint: ## run clippy across the Rust workspace with warnings as errors
	cargo clippy --workspace --all-targets -- -D warnings

rust-test: ## run the full native Rust test suite
	cargo test --workspace

test-encrypted-sessions: ## test the developer-only otto-session encryption feature
	cargo test -p otto-session --features draft-encrypted-sessions

lint-encrypted-sessions: ## lint the developer-only otto-session encryption feature
	cargo clippy -p otto-session --all-targets --features draft-encrypted-sessions -- -D warnings

test-keychain-acceptance-python: ## run offline Python tests for the packager, profile verifier and state runner
	python3 -B -m unittest discover -s scripts/keychain-acceptance -p 'test_*.py' -v

test-keychain-acceptance-native: ## run macOS offline state tests and unsigned compile-only acceptance checks
	@if [ "$$(uname -s)" = Darwin ]; then \
		python3 native/macos/keychain-acceptance/test_state.py; \
	else \
		echo 'SKIP: macOS native keychain acceptance state tests and app compile (requires Darwin; not verified here)'; \
	fi

test-keychain-acceptance: test-keychain-acceptance-python test-keychain-acceptance-native ## offline Python and (on macOS) native acceptance checks

scripts-test: ## run the Node tests beside scripts/ (offline, no build needed)
	node --test scripts/*.test.mjs

code-limits: ## fail if a code file has over 800 lines, a line over 200 characters, a generic name, or a test module name that disagrees with cfg(test)
	node scripts/code-limits.mjs

license-check: ## fail if a shipped Rust crate uses a license outside the allowlist in scripts/license-check.mjs
	node scripts/license-check.mjs

bump: ## set a new release version in every manifest and lockfile (VERSION=X.Y.Z)
	@test -n "$(VERSION)" || { echo "usage: make bump VERSION=X.Y.Z"; exit 1; }
	node scripts/release.mjs bump $(VERSION)

release-tag: ## tag origin/main with the Cargo.toml version, push the tag and create the GitHub release (needs gh)
	node scripts/release.mjs tag

test-tui: ## run only the TUI PTY tests, local and --attach (rust-test runs them too)
	cargo test -p otto-cli --test tui_pty --test tui_attach_pty

# `cargo test --workspace --no-run` rather than `cargo build -p otto-cli`: both
# leave target/debug/otto, but only this one resolves the same features as
# rust-test, so in a gate it reuses that build instead of compiling the whole
# dependency tree and otto again (a `cargo build` leaves dev-dependency
# features off, which changes even proc-macro crates).
connect-check: ## Go chat connector: gofmt, vet, race tests; builds target/debug/otto for its end-to-end test
	cargo test --workspace --no-run
	@unformatted="$$(cd $(CHAT_CONNECTOR_DIR) && "$$($(GO) env GOROOT)/bin/gofmt" -l .)"; test -z "$$unformatted" || { echo "gofmt needed: $$unformatted"; exit 1; }
	cd $(CHAT_CONNECTOR_DIR) && $(GO) vet ./...
	cd $(CHAT_CONNECTOR_DIR) && OTTO_BIN="$(abspath $(or $(CARGO_TARGET_DIR),target))/debug/otto" $(GO) test -race ./...

connect-build: ## build the chat connector to target/otto-connect
	cd $(CHAT_CONNECTOR_DIR) && $(GO) build -o ../target/otto-connect ./cmd/otto-connect

.PHONY: test-foundation-consumer
test-foundation-consumer: ## run the independent Rust foundation consumer
	cargo run --quiet --locked --manifest-path examples/foundation-consumer/Cargo.toml

check-fast: ## local gate: only the checks for paths changed since origin/main
	@node scripts/check-changed.mjs

mutants-diff: ## report-only cargo-mutants run on the Rust lines changed since main (needs cargo-mutants 27.1.0)
	@sh scripts/mutants-diff.sh

check: code-limits rust-fmt rust-lint lint-encrypted-sessions check-tests ## full macOS acceptance: code limits, format, lint, all Rust tests (PTY tests included), host integration (no release build; see `build`)

check-tests: rust-test test-encrypted-sessions connect-check scripts-test test-keychain-acceptance ## `check` without rust-fmt and rust-lint
	@git diff --check || { echo "git diff --check failed"; exit 1; }

sandbox-acceptance: ## macOS 26+ outside any sandbox: sandbox tests, failing instead of skipping when Seatbelt cannot run
	OTTO_REQUIRE_SEATBELT=1 cargo test -p otto-sandbox --lib
	OTTO_REQUIRE_SEATBELT=1 cargo test -p otto-assembly --lib -- sandbox_runtime:: sandbox_switch::
	OTTO_REQUIRE_SEATBELT=1 cargo test -p otto-shell-tool --lib bash::
	OTTO_REQUIRE_SEATBELT=1 cargo test -p otto-cli --lib load_workspace_seatbelt

check-linux: code-limits rust-fmt rust-lint lint-encrypted-sessions rust-test test-encrypted-sessions connect-check scripts-test test-keychain-acceptance license-check ## Linux gate (code limits included): no Seatbelt, so no sandbox conformance
	@git diff --check || { echo "git diff --check failed"; exit 1; }

clean: ## remove the built binary and all Cargo build outputs in target/
	rm -f ./$(BINARY)
	cargo clean

help: ## list targets
	@awk 'BEGIN {FS = ":.*## "; printf "Usage: make [target]\n\n"} /^[a-zA-Z_-]+:.*## / {printf "  %-16s %s\n", $$1, $$2}' $(MAKEFILE_LIST)
