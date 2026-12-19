APP := build.noindex/Baboon.sh.app
CARGO := PATH="/opt/homebrew/opt/rustup/bin:$(HOME)/.cargo/bin:$(PATH)" cargo

.PHONY: build debug run test check clean

build: ## Build the release .app bundle into build.noindex/ (a folder Spotlight leaves alone)
	./scripts/build-app.sh release

debug: ## The same, unoptimised
	./scripts/build-app.sh debug

run: build ## Build and launch the app (its own data folder, "Baboon.sh Rust")
	open "$(APP)"

test: ## Every test of the workspace
	$(CARGO) test --workspace

check: ## What a change has to pass: formatting, lints and tests
	$(CARGO) fmt --check
	$(CARGO) clippy --all-targets
	$(CARGO) test --workspace

notices: ## Rewrite the list of Rust dependencies in THIRD_PARTY_NOTICES.md
	python3 scripts/third-party-notices.py table THIRD_PARTY_NOTICES.md

clean:
	rm -rf build.noindex
	$(CARGO) clean
