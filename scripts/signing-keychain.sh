# Sourced by build-app.sh, make-dmg.sh and the certificate scripts.
#
# The "Baboon.sh Signing" identity lives in a keychain of its own, which is never put in the
# keychain search list: any app that searches the keychain while a custom one in the list is
# locked (as it is after every reboot) shows "… wants to use the baboon-sh-signing keychain."
# codesign takes the keychain by path and the identity by its hash instead. Found that way the
# certificate needs no trust settings either, so making it asks for no password.
SIGN_KEYCHAIN="$HOME/Library/Keychains/baboon-sh-signing.keychain-db"

# The keychain's password is random, made on this Mac by make-signing-cert.sh and kept in a file
# only this user can read. BABOON_SIGN_KEYCHAIN_PASSWORD, when set, is used instead.
SIGN_KEYCHAIN_PASSWORD_FILE="${BABOON_SIGN_KEYCHAIN_PASSWORD_FILE:-$HOME/.config/baboon-sh/signing-keychain-password}"

# Prints the password; fails when there is none.
signing_keychain_password() {
  if [[ -n "${BABOON_SIGN_KEYCHAIN_PASSWORD:-}" ]]; then
    printf '%s' "$BABOON_SIGN_KEYCHAIN_PASSWORD"
  elif [[ -s "$SIGN_KEYCHAIN_PASSWORD_FILE" ]]; then
    cat "$SIGN_KEYCHAIN_PASSWORD_FILE"
  else
    return 1
  fi
}

# Prints the password for a keychain about to be created, making and keeping one if needed.
signing_keychain_new_password() {
  if [[ -z "${BABOON_SIGN_KEYCHAIN_PASSWORD:-}" ]]; then
    mkdir -p "$(dirname "$SIGN_KEYCHAIN_PASSWORD_FILE")"
    (umask 077; rm -f "$SIGN_KEYCHAIN_PASSWORD_FILE"; /usr/bin/openssl rand -hex 32 | tr -d '\n' > "$SIGN_KEYCHAIN_PASSWORD_FILE")
  fi
  signing_keychain_password
}

# Finds the identity called $1. Sets SIGN_HASH (empty when there is none) and SIGN_KEYCHAIN_ARGS,
# what codesign needs beside it. The signing keychain is looked in first, then the usual ones,
# where only an identity macOS trusts (a Developer ID) counts.
typeset -a SIGN_KEYCHAIN_ARGS
signing_identity() {
  SIGN_HASH=""
  SIGN_KEYCHAIN_ARGS=()
  if [[ -f "$SIGN_KEYCHAIN" ]]; then
    # It locks on reboot; unlock it first, so codesign never pops a password dialog.
    if security unlock-keychain -p "$(signing_keychain_password)" "$SIGN_KEYCHAIN" 2>/dev/null; then
      SIGN_HASH=$(security find-identity -p codesigning "$SIGN_KEYCHAIN" | awk -v name="\"$1\"" 'index($0, name) { print $2; exit }')
      [[ -n "$SIGN_HASH" ]] && SIGN_KEYCHAIN_ARGS=(--keychain "$SIGN_KEYCHAIN")
    else
      echo "  the signing keychain could not be unlocked, so its identity is not used." >&2
      echo "  Set BABOON_SIGN_KEYCHAIN_PASSWORD, or restore the identity from its backup (make-signing-cert.sh import)." >&2
    fi
  fi
  if [[ -z "$SIGN_HASH" ]]; then
    SIGN_HASH=$(security find-identity -v -p codesigning 2>/dev/null | awk -v name="$1" 'index($0, "\"" name) { print $2; exit }')
  fi
  return 0
}
