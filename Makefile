APP := build.noindex/Baboon.sh.app
CARGO := PATH="/opt/homebrew/opt/rustup/bin:$(HOME)/.cargo/bin:$(PATH)" cargo

.PHONY: build debug run install test check clean icon dmg release cert cert-export notarize-setup cli-link

build: ## Build the release .app bundle into build.noindex/ (a folder Spotlight leaves alone)
	./scripts/build-app.sh release

debug: ## The same, unoptimised
	./scripts/build-app.sh debug

run: build ## Build and launch the app (its own data folder, "Baboon.sh Rust")
	open "$(APP)"

install: build ## Copy the app into /Applications (quits a running copy first; refuses while it hosts terminals unless FORCE=1, and over another app of the name unless REPLACE_OTHER=1)
	@./scripts/quit-for-install.sh
	rm -rf "/Applications/Baboon.sh.app"
	cp -R "$(APP)" /Applications/
	@./scripts/post-install.sh
	@echo "Installed to /Applications/Baboon.sh.app"

cert: ## One-time: create a local signing identity so Accessibility survives rebuilds
	./scripts/make-signing-cert.sh

cert-export: ## Export the signing identity for another release builder: make cert-export OUT=x.p12 PASS=secret
	./scripts/export-signing-cert.sh "$(OUT)" "$(PASS)"

dmg: ## Build the distributable disk image + zip into dist/ (universal; notarized when BABOON_NOTARY_PROFILE is set)
	./scripts/make-dmg.sh

notarize-setup: ## One-time: store the App Store Connect credentials notarytool uses: make notarize-setup APPLE_ID=you@example.com TEAM_ID=ABCDE12345
	@test -n "$(APPLE_ID)" -a -n "$(TEAM_ID)" || { echo "usage: make notarize-setup APPLE_ID=<Apple ID email> TEAM_ID=<10-character Team ID>"; exit 1; }
	xcrun notarytool store-credentials baboon-sh --apple-id "$(APPLE_ID)" --team-id "$(TEAM_ID)"
	@echo "now build with: BABOON_SIGN_IDENTITY=\"Developer ID Application: <name> ($(TEAM_ID))\" BABOON_NOTARY_PROFILE=baboon-sh make dmg"

release: dmg ## Build dist/ and publish it as GitHub release v<version>, which the in-app updater installs: make release [NOTES=notes.md]
	./scripts/publish-release.sh "$(NOTES)"

cli-link: ## Symlink the bundled `baboon` command into /usr/local/bin
	@mkdir -p /usr/local/bin 2>/dev/null || sudo mkdir -p /usr/local/bin
	@ln -sf "/Applications/Baboon.sh.app/Contents/MacOS/baboon" /usr/local/bin/baboon 2>/dev/null || sudo ln -sf "/Applications/Baboon.sh.app/Contents/MacOS/baboon" /usr/local/bin/baboon
	@echo "baboon -> /Applications/Baboon.sh.app/Contents/MacOS/baboon"

icon: ## Redraw resources/AppIcon.icns and the menu bar glyph from shapes (crates/baboon-art)
	$(CARGO) run -q -p baboon-art

test: ## Every test of the workspace
	$(CARGO) test --workspace

check: ## What a change has to pass: formatting, lints and tests
	$(CARGO) fmt --check
	$(CARGO) clippy --all-targets
	$(CARGO) test --workspace

notices: ## Rewrite the list of Rust dependencies in THIRD_PARTY_NOTICES.md
	python3 scripts/third-party-notices.py table THIRD_PARTY_NOTICES.md

clean:
	rm -rf build.noindex dist
	$(CARGO) clean
