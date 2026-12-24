#!/bin/bash
# Create a persistent 10-year self-signed macOS Code Signing certificate ("Conch Local Signing")
# in the user's Login Keychain so local `./scripts/build-macos.sh` builds keep a stable signing
# identity instead of ad-hoc CDHashes that reset macOS Keychain ACLs on every upgrade.
set -euo pipefail

[[ "$(uname)" == Darwin ]] || { echo "macOS only" >&2; exit 1; }

CERT_NAME="${CONCH_LOCAL_SIGNING_IDENTITY:-Conch Local Signing}"
LOGIN_KC="$HOME/Library/Keychains/login.keychain-db"

if /usr/bin/security find-identity -v -p codesigning "$LOGIN_KC" 2>/dev/null | grep -Fq "\"$CERT_NAME\""; then
  echo "Code signing identity '$CERT_NAME' is already installed and trusted."
  /usr/bin/security find-identity -v -p codesigning "$LOGIN_KC" | grep -F "\"$CERT_NAME\""
  exit 0
fi

TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/conch-local-cert.XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT

cat >"$TMP_DIR/cert.cnf" <<EOF
[ req ]
distinguished_name = req_dn
x509_extensions = v3_codesign
prompt = no

[ req_dn ]
CN = $CERT_NAME

[ v3_codesign ]
basicConstraints = critical, CA:false
keyUsage = critical, digitalSignature
extendedKeyUsage = critical, codeSigning
subjectKeyIdentifier = hash
EOF

openssl req -x509 -newkey rsa:2048 -sha256 -days 3650 -nodes \
  -keyout "$TMP_DIR/key.pem" -out "$TMP_DIR/cert.pem" \
  -config "$TMP_DIR/cert.cnf" >/dev/null 2>&1

PASS="$(openssl rand -hex 16)"
openssl pkcs12 -export -legacy \
  -inkey "$TMP_DIR/key.pem" -in "$TMP_DIR/cert.pem" \
  -out "$TMP_DIR/cert.p12" -passout "pass:$PASS" >/dev/null 2>&1

/usr/bin/security import "$TMP_DIR/cert.p12" -k "$LOGIN_KC" -P "$PASS" -T /usr/bin/codesign >/dev/null
echo "Imported '$CERT_NAME' into Login Keychain."
echo "Trusting '$CERT_NAME' for Code Signing (macOS may prompt for your login password)..."
/usr/bin/security add-trusted-cert -p codeSign -k "$LOGIN_KC" "$TMP_DIR/cert.pem"

echo "Done. Verify:"
/usr/bin/security find-identity -v -p codesigning "$LOGIN_KC" | grep -F "\"$CERT_NAME\"" || true
