# Sourced by build-app.sh and make-dmg.sh.
#
# The "Baboon.sh Signing" identity lives in its own keychain, which must NOT stay in the
# keychain search list: any app that searches the keychain while a custom keychain in the list
# is locked (which it is after every reboot) shows "… wants to use the baboon-sh-signing
# keychain. Please enter the keychain password." But codesign only finds the identity, and
# evaluates trust in its self-signed certificate, when the keychain IS in the list. So the list
# gains the keychain for the seconds a script signs and is restored on exit, whatever happens.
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

typeset -a ORIGINAL_SEARCH_LIST
signing_keychain_enter() {
  [[ -f "$SIGN_KEYCHAIN" ]] || return 0
  # It locks on reboot; unlock it first, so codesign never pops a password dialog.
  if ! security unlock-keychain -p "$(signing_keychain_password)" "$SIGN_KEYCHAIN" 2>/dev/null; then
    echo "  the signing keychain could not be unlocked, so its identity is not used." >&2
    echo "  Set BABOON_SIGN_KEYCHAIN_PASSWORD, or delete $SIGN_KEYCHAIN and run make cert again." >&2
    return 0
  fi
  ORIGINAL_SEARCH_LIST=()
  while IFS= read -r line; do
    entry="${line#"${line%%[![:space:]]*}"}"   # trim leading spaces (never call this `path`: zsh ties that to PATH)
    entry="${entry%\"}"; entry="${entry#\"}"      # strip quotes
    [[ -f "$entry" && "$entry" != "$SIGN_KEYCHAIN" ]] && ORIGINAL_SEARCH_LIST+=("$entry")
  done < <(security list-keychains -d user)
  security list-keychains -d user -s "${ORIGINAL_SEARCH_LIST[@]}" "$SIGN_KEYCHAIN"
}

signing_keychain_leave() {
  [[ ${#ORIGINAL_SEARCH_LIST[@]} -gt 0 ]] || return 0
  security list-keychains -d user -s "${ORIGINAL_SEARCH_LIST[@]}"
  ORIGINAL_SEARCH_LIST=()
}

# Script-scoped, not inside the function: in zsh an EXIT trap set within a function fires
# when that function returns, which would take the keychain out again before signing.
trap signing_keychain_leave EXIT
