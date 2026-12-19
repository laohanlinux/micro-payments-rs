#!/usr/bin/env bash
# Generate local development credentials for the deployment scripts.
#
#   ./scripts/gen-secrets.sh           ensure missing key/cert files exist
#   ./scripts/gen-secrets.sh keys      create the Ed25519 signing key if missing
#   ./scripts/gen-secrets.sh certs     rotate the development mTLS CA/certs
#
# Files live under a 0700 secrets/ directory. Mounted files are chmod 0644 and
# service TLS directories 0755 so the distroless non-root containers can read
# bind mounts on Linux too; never use these development credentials in
# production.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SECRETS_DIR="${SECRETS_DIR:-$ROOT_DIR/secrets}"
PRIVATE_KEY="$SECRETS_DIR/auth_ed25519.pem"
PUBLIC_KEY="$SECRETS_DIR/auth_ed25519.pub.pem"
TLS_DIR="$SECRETS_DIR/tls"
SERVICES="auth gateway notification transfer wallet webhook ops admin"

mode="${1:-ensure}"
case "$mode" in
  ensure) ;;
  keys) ;;
  certs) ;;
  *)
    echo "usage: $0 [ensure|keys|certs]" >&2
    exit 2
    ;;
esac

mkdir -p "$SECRETS_DIR"
chmod 700 "$SECRETS_DIR"

ensure_keys() {
  if [ ! -s "$PRIVATE_KEY" ] || [ ! -s "$PUBLIC_KEY" ] || [ "$PRIVATE_KEY" -nt "$PUBLIC_KEY" ]; then
    cargo run --quiet --manifest-path "$ROOT_DIR/Cargo.toml" \
      -p micro-payments-tools --bin authkey -- \
      -private "$PRIVATE_KEY" -public "$PUBLIC_KEY"
  fi
  chmod 644 "$PRIVATE_KEY" "$PUBLIC_KEY"
}

ensure_certs() {
  local missing=0 service name
  for name in $SERVICES; do
    for file in ca.pem cert.pem key.pem; do
      if [ ! -s "$TLS_DIR/$name/$file" ]; then
        missing=1
      fi
    done
  done
  if [ "$mode" = certs ] || [ "$missing" = 1 ]; then
    echo "generating development mTLS certificates in $TLS_DIR"
    cargo run --quiet --manifest-path "$ROOT_DIR/Cargo.toml" \
      -p micro-payments-tools --bin devca -- \
      -dir "$TLS_DIR" $SERVICES
    chmod 755 "$TLS_DIR"
    for name in $SERVICES; do
      chmod 755 "$TLS_DIR/$name"
      chmod 644 "$TLS_DIR/$name/ca.pem" "$TLS_DIR/$name/cert.pem" "$TLS_DIR/$name/key.pem"
    done
  fi
}

case "$mode" in
  keys)
    ensure_keys
    ;;
  certs)
    ensure_certs
    ;;
  ensure)
    ensure_keys
    ensure_certs
    ;;
esac
