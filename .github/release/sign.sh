#!/bin/bash
# Signs a program with a Developer ID and has Apple notarise it (REL-11). Usage: sign.sh <program>
#
# It needs a Mac with Xcode, and the credentials in the environment. It ends with an error unless
# Apple accepted the program, so that nothing else can reach a release (REL-19).
set -euo pipefail

# macOS knows the program by this name and its team. A permission that a person gave Fartlek is
# lost when it changes (REL-21).
identifier="tech.nickjones.fartlek"

fail() {
  echo "error: $1" >&2
  exit 1
}

program="$1"
[ -f "$program" ] || fail "There is no program at $program to sign."

missing=""
for name in APPLE_CERTIFICATE_P12 APPLE_CERTIFICATE_PASSWORD APPLE_API_KEY_P8 APPLE_API_KEY_ID APPLE_API_ISSUER_ID; do
  [ -n "${!name:-}" ] || missing="$missing $name"
done
[ -z "$missing" ] || fail "Could not sign, because the repository's environment \"release\" has no secret called:$missing. Add it with \`gh secret set <name> --env release\`, then run this workflow again."

umask 077
work="$(mktemp -d)"
keychain="$work/signing.keychain-db"
cleanup() {
  security delete-keychain "$keychain" >/dev/null 2>&1 || true
  rm -rf "$work"
}
trap cleanup EXIT

printf '%s' "$APPLE_CERTIFICATE_P12" | base64 --decode > "$work/certificate.p12" ||
  fail "APPLE_CERTIFICATE_P12 is not base64. Store it with \`base64 -i <file>.p12 | gh secret set APPLE_CERTIFICATE_P12 --env release\`."
printf '%s\n' "$APPLE_API_KEY_P8" > "$work/key.p8"

# A keychain of its own, with a password that nobody knows and that is gone with it.
keychain_password="$(uuidgen)"
security create-keychain -p "$keychain_password" "$keychain"
security set-keychain-settings -lut 3600 "$keychain"
security unlock-keychain -p "$keychain_password" "$keychain"
security import "$work/certificate.p12" -f pkcs12 -k "$keychain" -P "$APPLE_CERTIFICATE_PASSWORD" -T /usr/bin/codesign ||
  fail "The certificate could not be opened. See whether APPLE_CERTIFICATE_PASSWORD is the password it was exported with."
security set-key-partition-list -S apple-tool:,apple: -s -k "$keychain_password" "$keychain" >/dev/null
# codesign looks for the certificates between this one and Apple's own in the keychains listed.
security list-keychains -d user -s "$keychain" login.keychain-db

identity="$(security find-identity -v -p codesigning "$keychain" | awk '/"Developer ID Application: / { print $2; exit }')"
if [ -z "$identity" ]; then
  # Only the kinds are printed, such as "Apple Development", and what macOS holds against them.
  keys="$(security find-identity -p codesigning "$keychain" | sed -n 's/^ *[0-9]*) [0-9A-F]* "\([^":]*\)[^"]*"\(.*\)$/\1\2/p' | sort -u | paste -s -d ';' -)"
  certificates="$(security find-certificate -a "$keychain" | sed -n 's/^ *"labl"<blob>="\([^":]*\).*$/\1/p' | sort -u | paste -s -d ';' -)"
  echo "With a private key: ${keys:-none}" >&2
  echo "All certificates: ${certificates:-none}" >&2
  case "$keys" in
    *"Developer ID Application"*)
      fail "macOS does not accept the \"Developer ID Application\" certificate in APPLE_CERTIFICATE_P12. The reason is in brackets above. Either it has expired or been revoked, or this Mac lacks Apple's certificate that vouches for it." ;;
    *)
      fail "APPLE_CERTIFICATE_P12 has no \"Developer ID Application\" certificate with its private key. What it has is listed above. In Keychain Access, under My Certificates, export the one with that name, then store it again." ;;
  esac
fi

# The entitlement lets it run virtual machines (LNX-20).
codesign --force --sign "$identity" --keychain "$keychain" --identifier "$identifier" --options runtime --timestamp --entitlements "$(dirname "$0")/fartlek.entitlements" "$program"
codesign --verify --strict --verbose=2 "$program"

ditto -c -k "$program" "$work/fartlek.zip"
notary=(--key "$work/key.p8" --key-id "$APPLE_API_KEY_ID" --issuer "$APPLE_API_ISSUER_ID")
answer="$(xcrun notarytool submit "$work/fartlek.zip" "${notary[@]}" --wait --timeout 45m --output-format json)" ||
  fail "Apple's notary service did not take the program, or did not answer in 45 minutes. It said: ${answer:-nothing}"
echo "$answer"
id="$(jq -r '.id // empty' <<< "$answer")"
# The log can have warnings also when the program was accepted.
[ -z "$id" ] || xcrun notarytool log "$id" "${notary[@]}" || true
# notarytool ends with 0 also when Apple refused.
[ "$(jq -r .status <<< "$answer")" = "Accepted" ] ||
  fail "Apple refused to notarise the program. The log above says why."

# Asks Apple, as a Mac does that runs the program for the first time. The answer can lag behind.
notarised() {
  codesign --verify --strict --check-notarization --test-requirement="=notarized" --verbose=2 "$program"
}
notarised || { sleep 60; notarised; } || fail "Apple accepted the program, but does not say so when asked about it. Run this workflow again in a few minutes."
codesign --display --verbose=2 "$program"
echo "Signed and notarised: $program"
