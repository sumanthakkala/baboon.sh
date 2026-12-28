#!/bin/zsh
# Publishes dist/ for the version in Cargo.toml as a GitHub release.
# The in-app updater (Settings → Updates) reads the latest release of this repository,
# downloads the .zip, checks it against the .sha256 and installs it in place.
#
#   scripts/publish-release.sh [notes.md]      notes file, else GitHub generates them
set -euo pipefail
cd "$(dirname "$0")/.."

REPO="sumanthakkala/baboon.sh"
VERSION=$(sed -n 's/^version = "\([^"]*\)".*/\1/p' Cargo.toml | head -n 1)
TAG="v$VERSION"
NOTES="${1:-}"

for f in "dist/Baboon.sh-$VERSION.dmg" "dist/Baboon.sh-$VERSION.zip" "dist/Baboon.sh-$VERSION.sha256"; do
  [[ -f "$f" ]] || { echo "missing $f (run make dmg, or make release)" >&2; exit 1; }
done
# Anything uncommitted that could end up in the build blocks the release. Untracked files
# under docs/ (drafts, notes) do not ship, so they are allowed.
DIRTY=$(git status --porcelain | grep -v '^?? docs/' || true)
if [[ -n "$DIRTY" ]]; then
  echo "the working tree has uncommitted changes; commit first so the tag points at what you shipped:" >&2
  printf '  %s\n' "$DIRTY" >&2
  exit 1
fi
# What is published is what this commit builds: the bundle records the commit count it was made at.
BUILT=$(/usr/libexec/PlistBuddy -c "Print :CFBundleShortVersionString" -c "Print :CFBundleVersion" build.noindex/Baboon.sh.app/Contents/Info.plist | paste -sd ' ' -)
if [[ "$BUILT" != "$VERSION $(git rev-list --count HEAD)" ]]; then
  echo "the build ($BUILT) is not of this commit ($VERSION $(git rev-list --count HEAD)); run make dmg again" >&2
  exit 1
fi
(cd dist && shasum -a 256 -c --status "Baboon.sh-$VERSION.sha256") || { echo "dist/ does not match its checksums; run make dmg again" >&2; exit 1; }
git fetch -q origin
if ! git branch -r --contains HEAD | grep -q .; then
  echo "HEAD is not on the remote yet; push first (the release tag must point at a pushed commit)" >&2
  exit 1
fi
if gh release view "$TAG" --repo "$REPO" >/dev/null 2>&1; then
  echo "release $TAG already exists; bump the version in Cargo.toml" >&2
  exit 1
fi

args=(release create "$TAG" --repo "$REPO" --title "Baboon.sh $VERSION" --target "$(git rev-parse HEAD)")
if [[ -n "$NOTES" ]]; then args+=(--notes-file "$NOTES"); else args+=(--generate-notes); fi
echo "▸ publishing $TAG"
gh "${args[@]}" "dist/Baboon.sh-$VERSION.dmg" "dist/Baboon.sh-$VERSION.zip" "dist/Baboon.sh-$VERSION.sha256"
echo "✓ https://github.com/$REPO/releases/tag/$TAG"
