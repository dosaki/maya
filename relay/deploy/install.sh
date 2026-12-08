#!/bin/sh
# Installs Maya's relay on a Debian or Ubuntu server: the maya-relay
# binary, a systemd service, and Caddy in front of it for HTTPS.
# Run it as root; run it again to update (accounts are kept).
#
#   sudo sh install.sh [address] [--version X.Y.Z]
#
# address   the name people reach the relay at, such as relay.example.com.
#           With none, <public-ip-with-dashes>.sslip.io is used.
# --version a release to install (default: the latest).
# MAYA_RELAY_BINARY=/path installs that file instead of downloading one.
#
# The systemd unit and the Caddyfile are written from this file, so that it
# works when downloaded alone; relay/deploy/maya-relay.service is a copy of
# the unit for reading. Keep them in step.
set -eu

REPO=dosaki/maya
DATA=/var/lib/maya-relay
BIN=/usr/local/bin/maya-relay

say() { printf '%s\n' "$*"; }
die() { printf 'install.sh: %s\n' "$*" >&2; exit 1; }

address=""
version=""
while [ $# -gt 0 ]; do
  case "$1" in
    --version)
      [ $# -ge 2 ] || die "--version needs a number, such as --version 0.70.0"
      version="${2#v}"
      shift 2 ;;
    -*) die "unknown option $1. Usage: sh install.sh [address] [--version X.Y.Z]" ;;
    *)
      [ -z "$address" ] || die "give one address only. Usage: sh install.sh [address] [--version X.Y.Z]"
      address="$1"
      shift ;;
  esac
done

case "$address" in
  *[[:space:]]* | *'{'* | *'}'*) die "the address must not contain spaces, { or }." ;;
esac

[ "$(id -u)" -eq 0 ] || die "run this as root: sudo sh install.sh"
command -v apt-get >/dev/null 2>&1 || die "this script needs a Debian or Ubuntu server (apt)."
command -v systemctl >/dev/null 2>&1 || die "this script needs systemd."

case "$(uname -m)" in
  x86_64 | amd64) arch=x86_64 ;;
  aarch64 | arm64) arch=aarch64 ;;
  *) die "no relay build for $(uname -m)." ;;
esac

export DEBIAN_FRONTEND=noninteractive
need=""
command -v curl >/dev/null 2>&1 || need="$need curl"
command -v gpg >/dev/null 2>&1 || need="$need gnupg"
if [ -n "$need" ] || [ ! -d /usr/share/keyrings ]; then
  apt-get update -qq
  # shellcheck disable=SC2086
  apt-get install -y -qq ca-certificates apt-transport-https $need
fi

if [ -z "$address" ]; then
  ip="$(curl -4 -fsS --max-time 10 https://checkip.amazonaws.com)" || die "could not find this server's public address. Give one: sh install.sh relay.example.com"
  ip="$(printf '%s' "$ip" | tr -d '[:space:]')"
  [ -n "$ip" ] || die "could not find this server's public address. Give one: sh install.sh relay.example.com"
  case "$ip" in
    *[!0-9.]* | .* | *. | *..*) die "the public address lookup gave \"$ip\", not an IPv4 address. Give an address: sh install.sh relay.example.com" ;;
  esac
  address="$(printf '%s' "$ip" | tr . -).sslip.io"
  say "No address given; using $address"
fi

# The binary.
tmp="$(mktemp)"
trap 'rm -f "$tmp"' EXIT
if [ -n "${MAYA_RELAY_BINARY:-}" ]; then
  [ -f "$MAYA_RELAY_BINARY" ] || die "$MAYA_RELAY_BINARY is not a file."
  cp "$MAYA_RELAY_BINARY" "$tmp"
else
  if [ -z "$version" ]; then
    version="$(curl -fsS "https://api.github.com/repos/$REPO/releases/latest" | sed -n 's/.*"tag_name": *"v\{0,1\}\([^"]*\)".*/\1/p' | head -n 1)"
    [ -n "$version" ] || die "could not find the latest release. Pass one: --version X.Y.Z"
  fi
  say "Downloading maya-relay $version ($arch)"
  curl -fsSL -o "$tmp" "https://github.com/$REPO/releases/download/v$version/maya-relay-linux-$arch" \
    || die "could not download maya-relay $version for $arch."
fi
install -m 755 "$tmp" "$BIN"

# The service user and its data.
if ! id maya-relay >/dev/null 2>&1; then
  useradd --system --home "$DATA" --shell /usr/sbin/nologin maya-relay
fi
install -d -m 700 -o maya-relay "$DATA"

# Caddy, from Caddy's own apt repository (https://caddyserver.com/docs/install).
# The key and the list are downloaded to temporary files and put in place
# only when both are whole, the list last: an empty or missing list means
# the repository is not added yet, so a failed download is tried again on
# the next run instead of leaving Ubuntu's older Caddy to be installed.
caddy_list=/etc/apt/sources.list.d/caddy-stable.list
caddy_key=/usr/share/keyrings/caddy-stable-archive-keyring.gpg
if [ ! -s "$caddy_list" ]; then
  say "Adding Caddy's apt repository"
  mkdir -p /usr/share/keyrings
  caddy_tmp="$(mktemp -d)"
  trap 'rm -rf "$tmp" "$caddy_tmp"' EXIT
  curl -fsSL -o "$caddy_tmp/gpg.key" https://dl.cloudsmith.io/public/caddy/stable/gpg.key \
    || die "could not download Caddy's signing key."
  gpg --batch --yes --dearmor -o "$caddy_tmp/keyring.gpg" "$caddy_tmp/gpg.key" \
    || die "Caddy's signing key is not a key."
  curl -fsSL -o "$caddy_tmp/caddy.list" https://dl.cloudsmith.io/public/caddy/stable/debian.deb.txt \
    || die "could not download Caddy's apt list."
  [ -s "$caddy_tmp/keyring.gpg" ] && [ -s "$caddy_tmp/caddy.list" ] || die "Caddy's key or apt list came down empty."
  install -m 644 "$caddy_tmp/keyring.gpg" "$caddy_key"
  install -m 644 "$caddy_tmp/caddy.list" "$caddy_list"
fi
# Every run, so a run whose update failed after the list went in is made good.
apt-get update -qq
apt-get install -y -qq caddy

# The Caddyfile is written only when it is missing, is this script's own
# (its first line is CADDY_MARK, or it holds only the one site an earlier
# run wrote), or is the one the caddy package ships. Any other Caddyfile
# is the server owner's: it is left alone, and the site is printed to add.
caddyfile=/etc/caddy/Caddyfile
CADDY_MARK="# maya-relay: install.sh writes this file. Remove this line to keep your own changes."
site="$address {
	reverse_proxy 127.0.0.1:4128
}"

# What the Caddyfile is: none, ours, stock or other.
caddyfile_kind() {
  [ -s "$1" ] || { echo none; return; }
  [ "$(head -n 1 "$1")" = "$CADDY_MARK" ] && { echo ours; return; }
  # Its lines without comments, blank lines or indentation, joined by |.
  body="$(sed -e 's/#.*//' -e 's/^[[:space:]]*//' -e 's/[[:space:]]*$//' "$1" | grep -v '^$' | tr '\n' '|')"
  case "$body" in
    ':80 {|root * /usr/share/caddy|file_server|}|') echo stock ;;
    *'|'*'|'*'|'*'|'*) echo other ;;
    *' {|reverse_proxy 127.0.0.1:4128|}|') echo ours ;;
    *) echo other ;;
  esac
}

caddy_kind="$(caddyfile_kind "$caddyfile")"
if [ "$caddy_kind" = other ]; then
  say ""
  say "$caddyfile already holds other sites, so it is left as it is."
  say "Add this site to it, then run: sudo systemctl reload caddy"
  say ""
  say "$site"
  say ""
else
  printf '%s\n%s\n' "$CADDY_MARK" "$site" > "$caddyfile"
fi

cat > /etc/systemd/system/maya-relay.service <<'UNIT'
[Unit]
Description=Maya relay
After=network-online.target
Wants=network-online.target

[Service]
User=maya-relay
ExecStart=/usr/local/bin/maya-relay serve --listen 127.0.0.1:4128 --data /var/lib/maya-relay
Restart=always
RestartSec=2
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
ReadWritePaths=/var/lib/maya-relay

[Install]
WantedBy=multi-user.target
UNIT

systemctl daemon-reload
systemctl enable --now maya-relay
systemctl restart maya-relay
systemctl enable caddy
if [ "$caddy_kind" = other ]; then
  say ""
  say "The relay is installed and running. It answers at https://$address once"
  say "you add the site above to $caddyfile and reload Caddy."
else
  systemctl restart caddy
  say ""
  say "The relay is installed and running at https://$address"
fi
say ""
say "Next, make an account (you pick its password; use 12 characters or more):"
say "  sudo -u maya-relay maya-relay account add <name>"
say ""
say "Then, on your main Maya: Settings > Devices > Relay > Join."
say "Address: $address"
