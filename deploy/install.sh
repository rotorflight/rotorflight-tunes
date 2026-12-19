#!/usr/bin/env bash
# One-time setup on the instance that already runs the remote support relay
# and the blackbox logs site. See README, Deploying.
#
#   sudo bash install.sh [DOMAIN] [GITHUB_REPO]
#
# The defaults are tunes.rotorflight.org and rotorflight/rotorflight-tunes.
# update.sh must be next to this script (copy both from deploy/).
#
# Installs the configuration (fill in the GitHub OAuth app), and update.sh with
# its timer, which installs the latest build from CI. Nothing is compiled
# here. Running it again keeps the OAuth app and options.
set -euo pipefail

DOMAIN=${1:-tunes.rotorflight.org}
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
    # The same admins as on the logs site, if it is on this server.
    admins=$(sed -n 's/^LOGS_ARGS=//p' /etc/blackbox-logs.conf 2>/dev/null | grep -oE -- '--admin [0-9A-Za-z-]+' | tr '\n' ' ' || true)
    {
        echo "# The GitHub OAuth app that admins sign in with:"
        echo "#   https://$DOMAIN  callback https://$DOMAIN/auth/callback"
        echo "ROTORFLIGHT_GITHUB_CLIENT_ID="
        echo "ROTORFLIGHT_GITHUB_CLIENT_SECRET="
        echo "# Admins by GitHub user ID (api.github.com/users/<login> shows it as id), e.g."
        echo "# \"--admin 1234567 --admin 7654321\". See rotorflight-tunes --help for more"
        echo "# options; the limits are set in the code."
        echo "TUNES_ARGS=\"${admins% }\""
    } > "$CONF"
    echo "    Wrote $CONF -- fill in the GitHub OAuth app, then: sudo systemctl restart rotorflight-tunes"
    echo "    Admins, from the logs site: ${admins:-none, add them there too}"
else
    echo "    Keeping the OAuth app and options in $CONF"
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
echo "Admin page: https://$DOMAIN/admin"
echo "Logs: journalctl -u rotorflight-tunes -u rotorflight-tunes-update -f"
