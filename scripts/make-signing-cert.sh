#!/bin/zsh
# Creates a local self-signed code-signing identity ("Baboon.sh Signing") in a
# dedicated keychain so builds get a *stable* designated requirement. macOS ties
# Accessibility permission to that requirement, so with this identity you grant
# access once and it survives rebuilds (ad-hoc signatures change on every build).
set -euo pipefail

NAME="Baboon.sh Signing"
KEYCHAIN="$HOME/Library/Keychains/baboon-sh-signing.keychain-db"
source "$(dirname "$0")/signing-keychain.sh"   # where the keychain password lives
WORK="$(mktemp -d)"
MODE="${1:-create}"          # create | import <file.p12> <password>

if security find-identity -v -p codesigning 2>/dev/null | grep -q "$NAME"; then
  echo "✓ identity \"$NAME\" already exists"
  exit 0
fi

# Use the system LibreSSL: Homebrew's OpenSSL 3 writes PKCS#12 bundles that
# `security import` rejects ("MAC verification failed").
OPENSSL=/usr/bin/openssl

if [[ -f "$KEYCHAIN" ]]; then
  echo "▸ removing stale keychain $KEYCHAIN"
  security delete-keychain "$KEYCHAIN" || true
fi
PASS="$(signing_keychain_new_password)"
echo "▸ creating keychain $KEYCHAIN"
security create-keychain -p "$PASS" "$KEYCHAIN"
security set-keychain-settings "$KEYCHAIN"   # no auto-lock
security unlock-keychain -p "$PASS" "$KEYCHAIN"

if [[ "$MODE" == "import" ]]; then
  P12="${2:?usage: make-signing-cert.sh import <file.p12> <password>}"
  P12PASS="${3:?usage: make-signing-cert.sh import <file.p12> <password>}"
  echo "▸ importing identity from $P12"
  security import "$P12" -k "$KEYCHAIN" -P "$P12PASS" -T /usr/bin/codesign -T /usr/bin/security >/dev/null
  security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$PASS" "$KEYCHAIN" >/dev/null
else
echo "▸ generating self-signed code-signing certificate"
cat > "$WORK/ext.cnf" <<CNF
[req]
distinguished_name = dn
x509_extensions = v3
prompt = no
[dn]
CN = $NAME
[v3]
basicConstraints = critical,CA:false
keyUsage = critical,digitalSignature
extendedKeyUsage = critical,codeSigning
subjectKeyIdentifier = hash
CNF
$OPENSSL req -x509 -newkey rsa:2048 -nodes -days 3650 \
  -keyout "$WORK/key.pem" -out "$WORK/cert.pem" -config "$WORK/ext.cnf" 2>/dev/null
$OPENSSL pkcs12 -export -inkey "$WORK/key.pem" -in "$WORK/cert.pem" \
  -keypbe PBE-SHA1-3DES -certpbe PBE-SHA1-3DES -macalg sha1 \
  -out "$WORK/identity.p12" -passout "pass:$PASS" -name "$NAME"

echo "▸ importing identity"
security import "$WORK/identity.p12" -k "$KEYCHAIN" -P "$PASS" -T /usr/bin/codesign -T /usr/bin/security >/dev/null
security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$PASS" "$KEYCHAIN" >/dev/null
# Trust it for code signing (user trust domain only).
security add-trusted-cert -p codeSign -k "$KEYCHAIN" "$WORK/cert.pem" 2>/dev/null || \
  echo "  (could not add trust settings automatically; codesign may still work)"
fi

# Deliberately NOT left in the keychain search list: the build scripts add it only while they
# sign (see signing-keychain.sh), because a custom keychain in the search list makes every app
# that searches the keychain while it is locked (after a reboot) show "… wants to use the
# baboon-sh-signing keychain. Please enter the keychain password." Remove it if an
# earlier version of this script put it there.
typeset -a SEARCH
while IFS= read -r line; do
  entry="${line#"${line%%[![:space:]]*}"}"   # trim leading spaces
  entry="${entry%\"}"; entry="${entry#\"}"      # strip quotes
  [[ -f "$entry" && "$entry" != "$KEYCHAIN" ]] && SEARCH+=("$entry")
done < <(security list-keychains -d user)
security list-keychains -d user -s "${SEARCH[@]}"

rm -rf "$WORK"
if security find-identity -v -p codesigning "$KEYCHAIN" | grep -q "$NAME"; then   # (the keychain argument works for listing; signing needs the search list)
  echo "✓ created identity \"$NAME\""
else
  echo "✗ identity not visible to codesign; falling back to ad-hoc signing" >&2
  exit 1
fi
