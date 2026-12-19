#!/bin/zsh
# Exports the "Baboon.sh Signing" identity (cert + private key) as a .p12 so
# another machine can produce releases that keep users' Accessibility grants.
#   scripts/export-signing-cert.sh <out.p12> <password>
# Import elsewhere with:  scripts/make-signing-cert.sh import <file.p12> <password>
set -euo pipefail
OUT="${1:?usage: export-signing-cert.sh <out.p12> <password>}"
PASS="${2:?usage: export-signing-cert.sh <out.p12> <password>}"
source "$(dirname "$0")/signing-keychain.sh"   # SIGN_KEYCHAIN and its password
security unlock-keychain -p "$(signing_keychain_password)" "$SIGN_KEYCHAIN"
security export -k "$SIGN_KEYCHAIN" -t identities -f pkcs12 -P "$PASS" -o "$OUT"
echo "✓ exported to $OUT (keep it private; anyone with it can sign as Baboon.sh)"
