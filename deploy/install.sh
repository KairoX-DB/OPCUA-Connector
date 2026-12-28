#!/usr/bin/env bash
# Installs the KairoX OPC UA connector on a Linux server with Docker.
#
#   sudo ./install.sh               install, or upgrade an existing install
#   sudo ./install.sh --port 9085   use another port for the page
#   sudo ./install.sh --yes         take the defaults without asking
#   sudo ./install.sh --uninstall   remove the connector, keep its data
#
# It needs no internet when Docker is installed: the image is in this folder.
# Running it again upgrades and keeps settings, certificates and readings that
# wait on disk.
set -euo pipefail

APP_DIR=/opt/kairox-opcua
ENV_FILE="$APP_DIR/.env"
USER_ID=10001 # the user inside the image
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PORT="" DATA="" YES=no REMOVE=no

if [ -t 1 ]; then B=$'\e[1m' G=$'\e[32m' Y=$'\e[33m' R=$'\e[31m' N=$'\e[0m'; else B='' G='' Y='' R='' N=''; fi
ok()   { printf '  %s✓%s %s\n' "$G" "$N" "$*"; }
warn() { printf '  %s!%s %s\n' "$Y" "$N" "$*"; }
die()  { printf '\n%sError:%s %s\n' "$R" "$N" "$*" >&2; exit 1; }
usage() {
  sed -n '2,11p' "$0" | sed 's/^# \{0,1\}//'
  cat <<EOF

Options:
  --port N       port of the connector's page (default 8085, or the one already installed)
  --data PATH    data folder (default /var/lib/kairox-opcua, or the one already installed)
  -y, --yes      do not ask
  --uninstall    remove the connector and keep the data folder
EOF
}

while [ $# -gt 0 ]; do
  case "$1" in
    --port) PORT="${2:?--port needs a number}"; shift 2 ;;
    --data) DATA="${2:?--data needs a folder}"; shift 2 ;;
    -y|--yes) YES=yes; shift ;;
    --uninstall) REMOVE=yes; shift ;;
    -h|--help) usage; exit 0 ;;
    *) usage; die "unknown option: $1" ;;
  esac
done
[ "$(id -u)" -eq 0 ] || die "run this as root: sudo ./install.sh"

compose() { docker compose --project-directory "$APP_DIR" -f "$APP_DIR/docker-compose.yml" --env-file "$ENV_FILE" "$@"; }
prev() { if [ -f "$ENV_FILE" ]; then sed -n "s/^$1=//p" "$ENV_FILE" | tail -n1; fi; }

if [ "$REMOVE" = yes ]; then
  [ -f "$ENV_FILE" ] || die "the connector is not installed here."
  data="$(prev KAIROX_OPCUA_DATA)"
  compose down
  rm -f /opt/kairox-opcua/.env /opt/kairox-opcua/docker-compose.yml /opt/kairox-opcua/install.sh
  rmdir /opt/kairox-opcua 2>/dev/null || true
  printf '\nThe connector is removed. Its data is still in %s; delete that folder if you do not need it.\n' "$data"
  exit 0
fi

# -------------------------------------------------------------- checks --
[ "$(uname -s)" = Linux ] || die "this installer is for Linux."
VERSION="$(cat "$HERE/VERSION" 2>/dev/null || true)"
TAR="$HERE/kairox-opcua-image.tar.gz"
if [ -z "$VERSION" ] || [ ! -f "$TAR" ]; then die "unpack the whole zip and run install.sh from inside it."; fi
case "$(uname -m)" in x86_64|amd64) arch=amd64 ;; aarch64|arm64) arch=arm64 ;; *) arch="$(uname -m)" ;; esac
[ "$(cat "$HERE/ARCH")" = "$arch" ] || die "this zip is for $(cat "$HERE/ARCH"), but this server is $arch. Download the $arch zip."
command -v docker >/dev/null || die "Docker is missing. Install it (https://docs.docker.com/engine/install/) and run this again."
docker info >/dev/null 2>&1 || die "Docker is installed but not running. Start it (systemctl start docker) and run this again."
docker compose version >/dev/null 2>&1 || die "Docker Compose is missing. Install the docker-compose-plugin package and run this again."

printf '%sKairoX OPC UA connector %s%s\n' "$B" "$VERSION" "$N"
UPGRADE=no; [ -f "$ENV_FILE" ] && UPGRADE=yes
if [ "$UPGRADE" = no ] && [ "$YES" = no ] && [ -t 0 ]; then
  if [ -z "$DATA" ]; then read -r -p "  Data folder, readings wait here while KairoX is away [/var/lib/kairox-opcua]: " DATA; fi
  if [ -z "$PORT" ]; then read -r -p "  Port of the connector's page [8085]: " PORT; fi
fi
PORT="${PORT:-$(prev KAIROX_OPCUA_PORT)}"; PORT="${PORT:-8085}"
DATA="${DATA:-$(prev KAIROX_OPCUA_DATA)}"; DATA="${DATA:-/var/lib/kairox-opcua}"
case "$PORT" in *[!0-9]*) die "the port must be a number." ;; esac
case "$DATA" in /*) ;; *) die "the data folder must be a full path, such as /data/kairox-opcua." ;; esac
if [ "$PORT" != "$(prev KAIROX_OPCUA_PORT)" ] && (exec 3<>"/dev/tcp/127.0.0.1/$PORT") 2>/dev/null; then
  die "port $PORT is used by another program. Choose another one: sudo ./install.sh --port 9085"
fi

# ------------------------------------------------------------- install --
image="kairox-opcua:$VERSION"
gunzip -c "$TAR" | docker load >/dev/null
ok "image $image loaded"
install -d -m 0755 "$APP_DIR"
install -d -m 0750 -o "$USER_ID" -g "$USER_ID" "$DATA"
install -m 0644 "$HERE/docker-compose.yml" "$APP_DIR/docker-compose.yml"
[ "$HERE" = "$APP_DIR" ] || install -m 0755 "$HERE/install.sh" "$APP_DIR/install.sh"
# Anything else set by hand in .env stays.
settings="$(printf 'KAIROX_OPCUA_IMAGE=%s\nKAIROX_OPCUA_PORT=%s\nKAIROX_OPCUA_DATA=%s\n' "$image" "$PORT" "$DATA"
  if [ -f "$ENV_FILE" ]; then grep -vE '^KAIROX_OPCUA_(IMAGE|PORT|DATA)=' "$ENV_FILE" || true; fi)"
(umask 077 && printf '%s\n' "$settings" > "$ENV_FILE")
compose up -d
state=""
for _ in $(seq 1 60); do
  state="$(docker inspect -f '{{.State.Health.Status}}' kairox-opcua 2>/dev/null || true)"
  [ "$state" = healthy ] && break
  sleep 1
done
if [ "$state" != healthy ]; then
  docker logs --tail 20 kairox-opcua || true
  die "the connector did not start. Its last messages are above."
fi
ok "the connector is running"

ip="$(ip -4 route get 1.1.1.1 2>/dev/null | sed -n 's/.* src \([0-9.]*\).*/\1/p' | head -n1 || true)"
[ -n "$ip" ] || ip="$(hostname -I 2>/dev/null | awk '{print $1}' || true)"
printf '\n  Open        %shttps://%s:%s%s\n' "$B" "${ip:-localhost}" "$PORT" "$N"
code="$(docker exec kairox-opcua kairox-opcua setup-code)"
if [[ "$code" =~ ^[A-Z0-9]{4}-[A-Z0-9]{4}$ ]]; then printf '  Setup code  %s%s%s\n' "$B" "$code" "$N"; fi
cat <<EOF

  The browser warns about the certificate the first time, because the
  connector made its own. That is expected.

  Lost password  sudo docker exec kairox-opcua kairox-opcua reset-password
  Messages       sudo docker logs kairox-opcua
  Remove         sudo $APP_DIR/install.sh --uninstall
EOF
if [ "$UPGRADE" = yes ]; then printf '\n  Upgraded. Settings and waiting readings were kept.\n'; fi
if command -v ufw >/dev/null && ufw status 2>/dev/null | grep -q 'Status: active'; then
  warn "the ufw firewall is on. To open the page from other computers: sudo ufw allow $PORT/tcp"
fi
