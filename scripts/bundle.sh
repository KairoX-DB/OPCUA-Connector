#!/usr/bin/env bash
# Makes the offline install zip from an image in the local Docker.
#   scripts/bundle.sh <version> <amd64|arm64> <image> [out-dir]
set -euo pipefail
VERSION="${1:?version}" ARCH="${2:?arch}" IMAGE="${3:?image}" OUT="${4:-dist}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
NAME="kairox-opcua-$VERSION-linux-$ARCH"
found="$(docker image inspect -f '{{.Architecture}}' "$IMAGE")"
[ "$found" = "$ARCH" ] || { echo "$IMAGE is for $found, not $ARCH" >&2; exit 1; }
mkdir -p "$OUT"; OUT="$(cd "$OUT" && pwd)"
[ ! -e "$OUT/$NAME.zip" ] || { echo "$OUT/$NAME.zip exists already" >&2; exit 1; }
STAGE="$(mktemp -d)"
D="$STAGE/$NAME"; mkdir "$D"
docker tag "$IMAGE" "kairox-opcua:$VERSION"
docker save "kairox-opcua:$VERSION" | gzip -6 > "$D/kairox-opcua-image.tar.gz"
install -m 0755 "$ROOT/deploy/install.sh" "$D/"
install -m 0644 "$ROOT/deploy/docker-compose.yml" "$ROOT/deploy/README.txt" "$ROOT/LICENSE" "$D/"
echo "$VERSION" > "$D/VERSION"; echo "$ARCH" > "$D/ARCH"
(cd "$STAGE" && zip -qrm0 "$OUT/$NAME.zip" "$NAME")
rmdir "$STAGE"
(cd "$OUT" && sha256sum "$NAME.zip" > "$NAME.zip.sha256")
ls -l "$OUT/$NAME.zip"
