#!/usr/bin/env bash
# Installs a zip on this machine, sets it up through its API, upgrades it in
# place and removes it. For CI runners and throwaway machines only.
#   sudo scripts/smoke-test.sh <zip>
set -euo pipefail
ZIP="$(realpath "${1:?zip}")"; T="$(mktemp -d)"
[ ! -e /opt/kairox-opcua ] || { echo "a connector is installed here already" >&2; exit 1; }
unzip -q "$ZIP" -d "$T"; cd "$T"/kairox-opcua-*
api() { curl -sSk --noproxy 127.0.0.1 -b "$T/c" -c "$T/c" -H 'x-kairox: 1' -H 'content-type: application/json' "$@"; }
U=https://127.0.0.1:18085
./install.sh --yes --port 18085 --data "$T/data" | tee "$T/out"
code="$(sed -n 's/.*Setup code *//p' "$T/out")"
api "$U/" | grep -q 'id="root"'
api "$U/api/setup" -d "{\"code\":\"$code\",\"password\":\"smoke test 123\",\"name\":\"smoke\",\"prefix\":\"smoke\"}" | grep -q admin
./install.sh --yes > "$T/out2"
grep -q Upgraded "$T/out2"
if grep -q 'Setup code' "$T/out2"; then echo "the upgrade lost the setup" >&2; exit 1; fi
api "$U/api/session" -d '{"role":"admin","password":"smoke test 123"}' | grep -q admin
api "$U/api/settings" | grep -q '"prefix":"smoke"'
new="$(docker exec kairox-opcua kairox-opcua reset-password | sed 's/.*: //')"
api "$U/api/session" -d "{\"role\":\"admin\",\"password\":\"$new\"}" | grep -q admin
/opt/kairox-opcua/install.sh --uninstall
[ -f "$T/data/config.json" ] && [ ! -e /opt/kairox-opcua ]
echo "smoke test passed, leftovers in $T"
