#!/usr/bin/env bash
# Deploys the latest build CI has published (see .github/workflows/ci.yml).
# Run every minute by rotorflight-tunes-update.timer. Nothing is compiled here.
#
#   sudo /opt/rotorflight-tunes/update.sh               deploy the latest build if it's new
#   sudo FORCE=1 /opt/rotorflight-tunes/update.sh       deploy it again (and end a pin)
#   sudo COMMIT=<12 digits> /opt/rotorflight-tunes/update.sh   deploy that build and stay
#                                                       there (pin) until FORCE=1
#
# After installing, the service must answer /health with the new commit;
# otherwise the previous binary is put back and the build is skipped until
# there is a newer one (or FORCE=1).
#
# The build brings its deploy/ files along: the systemd units, the Caddy site
# and this script are installed from it too.
set -euo pipefail

BASE=/opt/rotorflight-tunes
CONF=/etc/rotorflight-tunes.conf
BIN=/usr/local/bin/rotorflight-tunes
CADDY_SITE=/etc/caddy/sites.d/rotorflight-tunes.caddy
DEPLOYED=$BASE/deployed-commit
FAILED=$BASE/failed-commit
PIN=$BASE/pinned-commit
HEALTH_URL=http://127.0.0.1:8767/health

setting() { sed -n "s/^$1=//p" "$CONF" | tail -n 1 | tr -d '"'; }
REPO=$(setting TUNES_REPO)
DOMAIN=$(setting TUNES_DOMAIN)

exec 9>"$BASE/update.lock"
flock -n 9 || exit 0

# Pinned to an older build by hand: don't look for new ones until FORCE=1.
if [[ -e $PIN && -z ${FORCE:-} && -z ${COMMIT:-} ]]; then
    exit 0
fi

# Plain downloads from the public repository, without the API and its limits.
releases=https://github.com/$REPO/releases
if [[ -n ${COMMIT:-} ]]; then
    target=${COMMIT:0:12}
    FORCE=1
else
    target=$(curl -fsSL --retry 2 --max-time 30 "$releases/latest/download/commit.txt")
fi
if [[ ! $target =~ ^[0-9a-f]{12}$ ]]; then
    echo "Not a commit: $target" >&2
    exit 1
fi
current=$(cat "$DEPLOYED" 2>/dev/null || true)
if [[ -z ${FORCE:-} ]]; then
    [[ $target == "$current" ]] && exit 0
    [[ $target == "$(cat "$FAILED" 2>/dev/null || true)" ]] && exit 0
fi

echo "Deploying $target (was ${current:-nothing})"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
arch=$(uname -m | sed 's/x86_64/amd64/;s/aarch64/arm64/')
curl -fsSL --retry 2 --max-time 300 "$releases/download/build-$target/rotorflight-tunes-linux-$arch.tar.gz" -o "$work/build.tar.gz"
tar -xzf "$work/build.tar.gz" -C "$work"
new=$work/rotorflight-tunes
"$new/rotorflight-tunes" --help > /dev/null

for unit in rotorflight-tunes.service rotorflight-tunes-update.service rotorflight-tunes-update.timer; do
    install -m 0644 "$new/deploy/$unit" /etc/systemd/system/
done
systemctl daemon-reload
install -m 0755 "$new/deploy/update.sh" "$BASE/update.sh.new"
mv -f "$BASE/update.sh.new" "$BASE/update.sh"

# The Caddy site. Only reloaded when it changed, and never replaced by one
# that Caddy rejects: the relay and the logs site are served by the same Caddy.
sed "s/{\$TUNES_DOMAIN}/$DOMAIN/" "$new/deploy/Caddyfile" > "$work/site.caddy"
if ! cmp -s "$work/site.caddy" "$CADDY_SITE"; then
    cp -a "$CADDY_SITE" "$work/site.caddy.old" 2>/dev/null || true
    install -m 0644 "$work/site.caddy" "$CADDY_SITE"
    if caddy validate --config /etc/caddy/Caddyfile --adapter caddyfile > /dev/null 2>&1; then
        systemctl reload caddy
        echo "Reloaded Caddy with the new site configuration"
    else
        echo "Caddy rejects the new site configuration; keeping the previous one" >&2
        if [[ -e $work/site.caddy.old ]]; then cp -a "$work/site.caddy.old" "$CADDY_SITE"; else rm -f "$CADDY_SITE"; fi
    fi
fi

# The binary, keeping the previous one for going back.
[[ -e $BIN ]] && cp -a "$BIN" "$BIN.previous"
install -m 0755 "$new/rotorflight-tunes" "$BIN.new"
mv -f "$BIN.new" "$BIN"
systemctl enable --quiet rotorflight-tunes.service
systemctl restart rotorflight-tunes.service

healthy() {
    for _ in $(seq 20); do
        if curl -fsS "$HEALTH_URL" 2>/dev/null | grep -q "\"commit\":\"$target\""; then
            return 0
        fi
        sleep 1
    done
    return 1
}
if healthy; then
    echo "$target" > "$DEPLOYED"
    rm -f "$FAILED"
    if [[ -n ${COMMIT:-} ]]; then
        echo "$target" > "$PIN"
        echo "Deployed $target and pinned it until FORCE=1"
    else
        rm -f "$PIN"
        echo "Deployed $target"
    fi
else
    echo "$target doesn't answer /health; going back to the previous version" >&2
    echo "$target" > "$FAILED"
    if [[ -e $BIN.previous ]]; then
        mv -f "$BIN.previous" "$BIN"
        systemctl restart rotorflight-tunes.service
    fi
    exit 1
fi
