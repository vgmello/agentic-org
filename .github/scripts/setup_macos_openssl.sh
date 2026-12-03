#!/usr/bin/env bash
# Select the same Ed25519-capable OpenSSL CLI for macOS tests and packaging.
set -euo pipefail

: "${GITHUB_PATH:?Run this helper as a GitHub Actions step}"

# openssl@3 is keg-only: installing it does not make it the first CLI on PATH.
if ! release_openssl_prefix="$(brew --prefix --installed openssl@3)"; then
  brew install openssl@3
  release_openssl_prefix="$(brew --prefix --installed openssl@3)"
fi
release_openssl_bin="$release_openssl_prefix/bin"
release_openssl_version="$("$release_openssl_bin/openssl" version)"
if [[ "$release_openssl_version" != "OpenSSL 3."* ]]; then
  printf 'Expected OpenSSL 3 at %s/openssl, got: %s\n' \
    "$release_openssl_bin" "$release_openssl_version" >&2
  exit 1
fi

# GitHub prepends this directory to PATH in subsequent steps of this job.
printf '%s\n' "$release_openssl_bin" >> "$GITHUB_PATH"
printf 'Release signing CLI: %s/openssl (%s)\n' \
  "$release_openssl_bin" "$release_openssl_version"
