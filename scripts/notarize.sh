#!/bin/zsh
# Notarizes one file with Apple and staples the ticket.
#
#   scripts/notarize.sh <file.zip|file.dmg> [<what to staple>]
#
# Apple accepts a .zip, .dmg or .pkg. A .zip cannot carry a ticket, so when submitting a zip
# of the app pass the app bundle as the second argument and that is stapled instead.
# Needs BABOON_NOTARY_PROFILE, a notarytool keychain profile (make notarize-setup).
set -euo pipefail
FILE="${1:?usage: notarize.sh <file.zip|file.dmg> [<bundle to staple>]}"
STAPLE_TARGET="${2:-$FILE}"
PROFILE="${BABOON_NOTARY_PROFILE:?set BABOON_NOTARY_PROFILE to a notarytool keychain profile (make notarize-setup)}"

echo "▸ notarizing $(basename "$FILE") with profile \"$PROFILE\" (this waits for Apple, usually 1–5 minutes)"
set +e
OUT=$(xcrun notarytool submit "$FILE" --keychain-profile "$PROFILE" --wait --output-format json 2>&1)
RC=$?
set -e
ID=$(sed -n 's/.*"id" *: *"\([^"]*\)".*/\1/p' <<< "$OUT" | head -1)
STATUS=$(sed -n 's/.*"status" *: *"\([^"]*\)".*/\1/p' <<< "$OUT" | tail -1)
if [[ $RC -ne 0 || "$STATUS" != "Accepted" ]]; then
  echo "✗ notarization of $(basename "$FILE") failed: status \"${STATUS:-none}\" (submission ${ID:-unknown})" >&2
  echo "$OUT" >&2
  if [[ -n "$ID" ]]; then
    echo "▸ Apple's log:" >&2
    xcrun notarytool log "$ID" --keychain-profile "$PROFILE" >&2 || true
  fi
  exit 1
fi
xcrun stapler staple -q "$STAPLE_TARGET"
echo "✓ notarized (submission $ID) and stapled $(basename "$STAPLE_TARGET")"
