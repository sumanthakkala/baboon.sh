#!/bin/zsh
# Publishes dist/ for the version in Cargo.toml as a GitHub release.
# The in-app updater (Settings → Updates) reads the latest release of this repository,
# downloads the .zip, checks it against the .sha256 and installs it in place.
# The Mac's files are built here, where the signing certificate is. The Linux packages are the
# ones GitHub built and tried for this very commit (.github/workflows/check.yml): with either
# missing nothing is published, so every version is out for both or for neither.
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
(cd dist && grep -e '\.dmg$' -e '\.zip$' "Baboon.sh-$VERSION.sha256" | shasum -a 256 -c --status -) || { echo "dist/ does not match its checksums; run make dmg again" >&2; exit 1; }
git fetch -q origin
if ! git branch -r --contains HEAD | grep -q .; then
  echo "HEAD is not on the remote yet; push first (the release tag must point at a pushed commit)" >&2
  exit 1
fi
if gh release view "$TAG" --repo "$REPO" >/dev/null 2>&1; then
  echo "release $TAG already exists; bump the version in Cargo.toml" >&2
  exit 1
fi

echo "▸ the Linux packages built for $(git rev-parse --short HEAD)"
RUN=$(gh run list --repo "$REPO" --workflow check.yml --branch main --commit "$(git rev-parse HEAD)" --status success --limit 1 --json databaseId --jq '.[0].databaseId // empty')
if [[ -z "$RUN" ]]; then
  echo "no finished, passing check of this commit on main yet: https://github.com/$REPO/actions" >&2
  exit 1
fi
LINUX=("baboon_${VERSION}_amd64.deb" "baboon_${VERSION}_arm64.deb" "Baboon.sh-$VERSION-linux-amd64.tar.gz" "Baboon.sh-$VERSION-linux-arm64.tar.gz")
(cd dist && rm -f -- "${LINUX[@]}")
gh run download "$RUN" --repo "$REPO" --name linux-amd64 --dir dist
gh run download "$RUN" --repo "$REPO" --name linux-arm64 --dir dist
for f in "${LINUX[@]}"; do
  [[ -f "dist/$f" ]] || { echo "the check's packages have no $f" >&2; exit 1; }
done
# One list of checksums for every file; the Mac's lines come first, as the updater reads them.
(cd dist && { grep -v -e '\.deb$' -e '\.tar\.gz$' "Baboon.sh-$VERSION.sha256"; shasum -a 256 "${LINUX[@]}"; } > .sums && mv .sums "Baboon.sh-$VERSION.sha256")

args=(release create "$TAG" --repo "$REPO" --title "Baboon.sh $VERSION" --target "$(git rev-parse HEAD)")
if [[ -n "$NOTES" ]]; then args+=(--notes-file "$NOTES"); else args+=(--generate-notes); fi
echo "▸ publishing $TAG"
gh "${args[@]}" "dist/Baboon.sh-$VERSION.dmg" "dist/Baboon.sh-$VERSION.zip" "dist/Baboon.sh-$VERSION.sha256" "${LINUX[@]/#/dist/}"
echo "✓ https://github.com/$REPO/releases/tag/$TAG"
