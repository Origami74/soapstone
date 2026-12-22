#!/usr/bin/env bash
# Publishes the napplet so a phone can install it. EVERYTHING SENT IS PUBLIC:
# index.html goes to the Blossom server and a signed manifest to the relay.
# Both must be on public hosts (https, wss): the phone fetches nothing else.
#
#   BLOSSOM=https://… RELAY=wss://… SEC=<nsec, hex key or bunker:// URL> ./publish.sh
#
# Keep using the same key, or the phone sees a different app and not an update.
set -euo pipefail
cd "$(dirname "$0")"
: "${BLOSSOM:?}" "${RELAY:?}" "${SEC:?}"
node build.mjs >/dev/null
export NOSTR_SECRET_KEY="$SEC" # not an argument, which others can see
nak blossom --server "$BLOSSOM" upload index.html </dev/null >/dev/null
hash="$(shasum -a 256 index.html | cut -d' ' -f1)"
event="$(nak event -k 35129 -d soapstone -c "Read your Soapstone boxes and manage who has access." \
  -t x="$hash" -t title="Soapstone" -t server="$BLOSSOM" \
  -t R=cvm -t R=identity -t R=relay -t R=resource -t O=local -t O=theme -t O=link \
  "$RELAY" </dev/null)"
# The signed event names the key, which also works with a remote signer.
pubkey="$(printf '%s' "$event" | node -e 'process.stdout.write(JSON.parse(require("fs").readFileSync(0,"utf8")).pubkey)')"
naddr="$(nak encode naddr -d soapstone -a "$pubkey" -k 35129 -r "$RELAY" </dev/null)"
echo "open on the phone: myco://napplet/$naddr"
