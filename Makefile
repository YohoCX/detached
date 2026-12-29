.PHONY: check check-screens structure check-linux-docker linux-stand app kit ui-test agent-test codex-live agent-login warm ramdisk smoke drive e2e-app fmt build deny sign-setup release adapters-sign plugins-sign clean-build clean-runs

# The tests' sandboxes go on the RAM disk when `make ramdisk` made one: a quarter faster. The build
# runs first without it, so the linker's temp files stay off it.
TESTS = cargo test --no-run $(1) && $(if $(wildcard /Volumes/DetachedTests),TMPDIR=/Volumes/DetachedTests) cargo test $(1)
# The relay is Linux's alone.
WORKSPACE = --workspace $(if $(filter Windows_NT,$(OS)),--exclude detached-server)

# All but the screens; what GitHub runs.
check:
	cargo fmt --all --check
	bash ./scripts/ratchet.sh
	cargo test -p detached-core --test structure --test workspace_layers
	cargo clippy $(WORKSPACE) --all-targets -- -D warnings
# The product as shipped: no tests, no test-only features.
	cargo clippy $(WORKSPACE) -- -D warnings
	$(call TESTS,$(WORKSPACE) --lib --bins --test '[!p]*' --no-fail-fast)

# The screens as a person uses them, on our own computers before a release.
check-screens:
	$(call TESTS,$(WORKSPACE) --test person --no-fail-fast)

structure:
	bash ./scripts/ratchet.sh
	cargo test -p detached-core --test structure --test workspace_layers

# Run the Linux merge gate and smoke in a disposable container, as an unprivileged user.
check-linux-docker:
	./scripts/check-linux-docker.sh

linux-stand:
	./scripts/linux-stand.sh

# Release speed, on the real config directory.
app:
	cargo run -p detached-app --profile app

# The gallery of crates/kit, or its pictures with SHOTS=<dir>.
kit:
	$(if $(SHOTS),SHOTS=$(abspath $(SHOTS)) cargo test -p detached-kit --test gallery,cargo run -p detached-kit --example gallery)

# One test file with t=<name>, as in `make ui-test t=repos`.
ui-test:
	$(call TESTS,-p detached-app $(if $(t),--test all $(t)::))

# The user's `claude` on a scripted fake Messages API, in temp homes; not in check, since it needs
# `claude` and runs a 3-minute command. A missing one fails.
agent-test:
	cargo test -p detached-kernel --lib session::tests::real -- --ignored
	cargo test -p detached-kernel --lib council::tests::real -- --ignored

# The owner's, never CI's: direct Codex on his own CLI and login, with a few short model turns.
codex-live:
	cargo test -p detached-core --lib codex::tests::live -- --ignored --nocapture --test-threads=1

# The owner's, never CI's or an agent's: `detached --session` on his own `claude` and login, in a
# temp repo and config directory kept between runs; prompt=<text> (else stdin), args=--past,
# --resume <id> or --delete <id>. Between turns stdin takes /mode, /model and /stop <task id>.
LOGIN = $(patsubst %/,%,$(or $(TMPDIR),/tmp))/detached-agent-login
agent-login:
	test -d "$(LOGIN)/repo" || (git init -q "$(LOGIN)/repo" && \
		git -C "$(LOGIN)/repo" -c user.name=d -c user.email=d@d commit -q --allow-empty -m init)
	DETACHED_CONFIG_DIR="$(LOGIN)/config" cargo run -p detached-app -- \
		--session "$(LOGIN)/repo" $(args) $(if $(prompt),"$(prompt)")

# In a new worktree: its build starts from the worktree that built last.
warm:
	./scripts/warm.sh

# Once per boot, macOS: a RAM disk the tests' sandboxes go on.
ramdisk:
	./scripts/ramdisk.sh

# Boots, draws one frame and exits, on a throwaway config directory. The app is the one the tests
# built: by itself it unifies features another way, and all of it would build again.
smoke:
	@if [ "$$(uname -s)" = Linux ]; then \
		./scripts/linux-stand.sh "$${LINUX_STAND_REPORT:-target/linux-qa/stand.txt}"; \
	else \
		echo "not_run: linux-stand (requires Linux)"; \
	fi
	@profile=$$(mktemp -d) || exit 1; \
	trap 'rm -rf -- "$$profile"' 0; \
	trap 'exit 1' HUP INT TERM; \
	cargo test $(WORKSPACE) --test person --no-run && \
	DETACHED_CONFIG_DIR="$$profile" "$${CARGO_TARGET_DIR:-target}/debug/detached" --smoke

# macOS and Linux: the app for an agent to drive, on a sandbox and a temp config directory; commands
# on the socket it prints, shots in $(DRIVE); repos=<n> seeds n repos (3), each with a diff.
DRIVE = $(patsubst %/,%,$(or $(TMPDIR),/tmp))/detached-drive
drive:
	@set -e; \
	if [ "$${HANDS_OFF_DRY:-0}" = 1 ]; then \
		DETACHED_HANDS_OFF_WHAT="make drive" bash ./scripts/hands-off.sh \
			cargo test -p detached-app --test drive; \
		exit 0; \
	fi; \
	os=$$(uname -s); \
	if [ "$$os" != Darwin ] && [ "$$os" != Linux ]; then \
		echo "not_run: drive requires macOS or Linux"; \
		exit 0; \
	fi; \
	cargo test -p detached-app --test drive --no-run; \
	profile=$$(mktemp -d); \
	trap 'rm -rf -- "$$profile"' 0; \
	trap 'exit 1' HUP INT TERM; \
	if [ "$$os" = Darwin ]; then \
		DETACHED_HANDS_OFF_WHAT="make drive" bash ./scripts/hands-off.sh \
			env DETACHED_CONFIG_DIR="$$profile" DRIVE="$(DRIVE)" REPOS="$(or $(repos),3)" \
			cargo test -p detached-app --test drive; \
	else \
		env DETACHED_CONFIG_DIR="$$profile" DRIVE="$(DRIVE)" REPOS="$(or $(repos),3)" \
			cargo test -p detached-app --test drive; \
	fi

fmt:
	cargo fmt --all

# The native packages for this OS in target/package: Detached.app and its zip per arch, NSIS, or deb, rpm and AppImage.
build:
	./scripts/package.sh

# Advisories, bans, licenses and sources by deny.toml; by hand, not in check (`cargo install --locked cargo-deny`).
deny:
	cargo deny check advisories bans licenses sources

# One-time: a stable local code-signing identity, so Keychain access survives rebuilds.
sign-setup:
	./scripts/sign-setup.sh

# Bundled app's backend self-test, launched through LaunchServices like Finder does.
e2e-app:
	./scripts/e2e-app.sh

# The fallback to adapters.yml's signing: signs adapters/adapters.json with the catalog's key, made
# outside the repo on first use; entry=<entry.json> from an adapters-* release adds that entry first.
adapters-sign:
	./scripts/adapters-sign.sh $(entry)

# The fallback to plugins.yml's signing: signs plugins/plugins.json with the catalog's key, made
# outside the repo on first use; entry=<entry.json> adds or replaces that entry first.
plugins-sign:
	sh ./scripts/plugins-sign.sh $(entry)

# Tags v<version from Cargo.toml> once Check passed on HEAD; release.yml signs and publishes Check's packages.
release:
	./scripts/release.sh

# Optional DRY_RUN=1 lists eligible paths. AGE is mandatory.
clean-build:
	python3 scripts/clean-artifacts.py build

clean-runs:
	python3 scripts/clean-artifacts.py runs
