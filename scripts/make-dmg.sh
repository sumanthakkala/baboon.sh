#!/bin/zsh
# Builds a distributable disk image: dist/Baboon.sh-<version>.dmg
# (app + Applications shortcut + Read Me), plus a .zip and SHA-256 sums.
#
# Environment :
#   BABOON_SIGN_IDENTITY    identity for the app; default "Baboon.sh Signing" (the local
#                                 self-signed one), or "Developer ID Application: …"
#   BABOON_NOTARY_PROFILE   a notarytool keychain profile (make notarize-setup). With a
#                                 Developer ID identity the app and the disk image are notarized
#                                 and stapled, and recipients see no Gatekeeper dialog at all.
#   BABOON_UNIVERSAL        1 (default): arm64 + x86_64 so Intel Macs can run it; 0: host only
#                                 (the universal build needs both rustup targets installed)
set -euo pipefail
cd "$(dirname "$0")/.."

IDENTITY="${BABOON_SIGN_IDENTITY:-Baboon.sh Signing}"
NOTARY_PROFILE="${BABOON_NOTARY_PROFILE:-}"
DEVELOPER_ID=0
[[ "$IDENTITY" == "Developer ID Application"* ]] && DEVELOPER_ID=1
if [[ -n "$NOTARY_PROFILE" && $DEVELOPER_ID == 0 ]]; then
  echo "BABOON_NOTARY_PROFILE is set but the identity is \"$IDENTITY\"; Apple only notarizes Developer ID signatures." >&2
  exit 1
fi
NOTARIZE=0
[[ -n "$NOTARY_PROFILE" ]] && NOTARIZE=1

# A release is never ad-hoc signed (every recipient would lose the Accessibility grant) and
# ships universal unless told otherwise.
BABOON_REQUIRE_IDENTITY=1 BABOON_UNIVERSAL="${BABOON_UNIVERSAL:-1}" ./scripts/build-app.sh release

APP="build.noindex/Baboon.sh.app"
VERSION=$(/usr/libexec/PlistBuddy -c "Print :CFBundleShortVersionString" "$APP/Contents/Info.plist")
DIST="dist"
mkdir -p "$DIST"
DMG="$DIST/Baboon.sh-$VERSION.dmg"
ZIP="$DIST/Baboon.sh-$VERSION.zip"

# Notarize the app first, through a throwaway zip, and staple the ticket to the bundle, so the
# copy inside the disk image and the one in the .zip both carry it (the updater installs the
# .zip; a stapled app opens without a network round trip to Apple).
if [[ $NOTARIZE == 1 ]]; then
  WORK="$(mktemp -d)"
  ditto -c -k --keepParent "$APP" "$WORK/Baboon.sh.zip"
  BABOON_NOTARY_PROFILE="$NOTARY_PROFILE" ./scripts/notarize.sh "$WORK/Baboon.sh.zip" "$APP"
  rm -rf "$WORK"
fi

STAGE="$(mktemp -d)/Baboon.sh"
mkdir -p "$STAGE/.background"
ditto "$APP" "$STAGE/Baboon.sh.app"
# The window's layout and picture (scripts/dmg-layout.py). The picture is found by the volume's
# name, so the name carries no version.
cp resources/dmg/DS_Store "$STAGE/.DS_Store"
cp resources/dmg/background.tiff "$STAGE/.background/background.tiff"
ln -s /Applications "$STAGE/Applications"
cp docs/READ-ME-FIRST.txt "$STAGE/Read Me First.txt"

echo "▸ creating $DMG"
rm -f "$DMG"
hdiutil create -volname "Baboon.sh" -srcfolder "$STAGE" -fs HFS+ -ov -format UDZO -quiet "$DMG"
rm -rf "$(dirname "$STAGE")"

# The disk image is signed only when it is also notarized. On macOS 15 and later Gatekeeper
# refuses to even mount a downloaded image whose signature is anything but a notarized Developer
# ID ("Apple could not verify … is free of malware"), whereas an unsigned image mounts and merely
# passes the quarantine flag on to the app inside — which then gets its one "Open Anyway". Signing
# it with the local identity would put that dialog in front of the image itself, before anyone
# reached the app.
if [[ $NOTARIZE == 1 ]]; then
  codesign --force --timestamp --sign "$IDENTITY" "$DMG"
  BABOON_NOTARY_PROFILE="$NOTARY_PROFILE" ./scripts/notarize.sh "$DMG"
fi

echo "▸ creating $ZIP"
rm -f "$ZIP"
ditto -c -k --keepParent "$APP" "$ZIP"

(cd "$DIST" && shasum -a 256 "$(basename "$DMG")" "$(basename "$ZIP")" > "Baboon.sh-$VERSION.sha256")

echo "✓ $DMG"
echo "✓ $ZIP"
echo "  $(cat "$DIST/Baboon.sh-$VERSION.sha256" | tr '\n' ' ')"
echo "  architectures: $(lipo -archs "$APP/Contents/MacOS/baboon-app"); signed with \"$IDENTITY\""
if [[ $NOTARIZE == 1 ]]; then
  echo "  Gatekeeper: notarized and stapled; the image and the app open with no dialog"
  spctl --assess --type execute -v "$APP" 2>&1 | sed 's/^/  /'
elif [[ $DEVELOPER_ID == 1 ]]; then
  echo "  Gatekeeper: Developer ID but NOT notarized — recipients still need \"Open Anyway\" once; set BABOON_NOTARY_PROFILE (make notarize-setup)"
else
  echo "  Gatekeeper: not notarized — the image mounts, the app needs \"Open Anyway\" once per Mac (docs/READ-ME-FIRST.txt)"
fi
