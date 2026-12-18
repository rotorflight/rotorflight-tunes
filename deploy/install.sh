#!/usr/bin/env bash
# One-time setup on the instance that already runs the remote support relay
# and the blackbox logs site. See README, Deploying.
#
#   sudo bash install.sh [DOMAIN] [GITHUB_REPO]
#
# The defaults are tune.rotorflight.org and rotorflight/rotorflight-tunes.
# update.sh must be next to this script (copy both from deploy/).
#
# Installs the configuration with a random admin password, and update.sh with
# its timer, which installs the latest build from CI. Nothing is compiled
# here. Running it again keeps the password and options.
set -euo pipefail

DOMAIN=${1:-tune.rotorflight.org}
REPO=${2:-rotorflight/rotorflight-tunes}
BASE=/opt/rotorflight-tunes
CONF=/etc/rotorflight-tunes.conf
HERE=$(cd "$(dirname "$0")" && pwd)

if [[ $EUID -ne 0 ]]; then
    echo "Run as root (sudo)." >&2
    exit 1
fi
for tool in caddy curl tar flock; do
    if ! command -v "$tool" >/dev/null; then
        echo "$tool is missing. The relay's install.sh sets up Caddy and the rest." >&2
        exit 1
    fi
done

echo "==> Configuration"
if [[ ! -e $CONF ]]; then
    install -m 0600 /dev/null "$CONF"
    password=$(head -c 18 /dev/urandom | base64 | tr '+/' '-_')
    {
        echo "# For https://$DOMAIN/admin, with any user name."
        echo "TUNES_ADMIN_PASSWORD=\"$password\""
        echo "# Further options, see rotorflight-tunes --help. The limits are set in the code."
        echo 'TUNES_ARGS=""'
    } > "$CONF"
    echo "    Wrote $CONF with a new admin password"
else
    echo "    Keeping the password and options in $CONF"
fi
# These always follow the arguments.
sed -i '/^TUNES_DOMAIN=/d;/^TUNES_REPO=/d' "$CONF"
echo "TUNES_DOMAIN=\"$DOMAIN\"" >> "$CONF"
echo "TUNES_REPO=\"$REPO\"" >> "$CONF"

echo "==> Caddy"
# This service's site goes into its own file (written by update.sh), which
# the relay's main Caddyfile imports.
mkdir -p /etc/caddy/sites.d
if ! grep -q '^import /etc/caddy/sites.d/\*' /etc/caddy/Caddyfile; then
    printf '\n# Further sites.\nimport /etc/caddy/sites.d/*.caddy\n' >> /etc/caddy/Caddyfile
fi

echo "==> First deploy"
mkdir -p "$BASE"
install -m 0755 "$HERE/update.sh" "$BASE/update.sh.new"
mv -f "$BASE/update.sh.new" "$BASE/update.sh"
FORCE=1 "$BASE/update.sh"
systemctl enable --now rotorflight-tunes-update.timer

echo
echo "Done. The site is at https://$DOMAIN and follows master automatically."
echo "Admin password: sudo grep PASSWORD $CONF"
echo "Logs: journalctl -u rotorflight-tunes -u rotorflight-tunes-update -f"
