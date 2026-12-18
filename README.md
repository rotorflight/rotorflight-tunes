# Rotorflight Tunes

The website behind **Share tune** in the
[Rotorflight Configurator](https://github.com/rotorflight/rotorflight-configurator):
**https://tune.rotorflight.org**.

A pilot presses *Share tune* on the Configurator's Profiles tab, picks the
profiles, adds their equipment and notes if they like, and gets a link such as
`https://tune.rotorflight.org/t/Ab3dE5gH7j`. Anyone with the link sees a tune
sheet with the PID profiles, bandwidths, tail and governor settings, rates and
setup, and can save it as an image.

There are no accounts. The Configurator that shared a tune keeps its delete
key and can delete it again.

## Keeping spam out

Sharing without signing in is open to bots, so several layers work together.
[`src/spam.rs`](src/spam.rs) has the details and the numbers.

| Layer | What it does |
|-------|--------------|
| Nothing to gain | A tune is numbers in plausible ranges plus a few short texts. Links and e-mail addresses are refused, pictures don't exist, unknown fields are refused. There is no public list, and tunes are `noindex` for search engines. |
| Proof of work | Every share needs a solved challenge (SHA-256, 18 bits): about a second in the Configurator. It doubles with every share after the third in a day, and for everyone while the site is flooded. A challenge is signed, works once and expires after 10 minutes. |
| Limits | 6 shares an hour and 20 a day per sender (IPv4 address or IPv6 /64), 120 an hour and 600 a day for the whole site, 50,000 tunes in total. |
| Duplicates | The same tune again gets the existing link instead of a new page. |
| Reports | Every tune has *Report this tune*. Three reports from different visitors hide it until an admin decides. An approved tune can't be hidden by reports again, and a hidden one can't be shared again. |
| Admins | `/admin` shows reported tunes first and can approve, hide and delete, also everything from one sender at once. |

The site-wide limit also means that someone with enough addresses can keep
others from sharing for a while. That is the price for a small server that
can't be filled up; tunes that are already shared stay available.

## Privacy

- IP addresses are neither stored nor logged. The limits keep a keyed hash of
  them in memory for a day.
- A tune keeps the sender's keyed hash for 7 days, so a wave of spam can be
  deleted at once.
- A report stores a hash that is different for every tune.
- The Configurator sends no serial number or other ID of the flight
  controller. It does send what the pilot typed in, board, firmware version,
  and the servo, gear ratio and receiver settings.
- A tune nobody has opened for a year is deleted, a hidden one after 90 days.

## API

Open to every origin. Errors are Problem Details
([RFC 9457](https://www.rfc-editor.org/rfc/rfc9457)) with a `detail` that can
be shown to the pilot.

| Request | What |
|---------|------|
| `GET /api/v1/challenge` | `{challenge, difficulty, expires_in}` |
| `POST /api/v1/tunes` | `{challenge, nonce, tune}`, where SHA-256 of `<challenge>:<nonce>` starts with `difficulty` zero bits. Answers 201 with `{id, url, delete_key}`, or 200 with `{id, url, existing}` for a duplicate |
| `GET /api/v1/tunes/<id>` | The tune as JSON |
| `DELETE /api/v1/tunes/<id>` | With `Authorization: Bearer <delete_key>`; answers 204 |
| `GET /health` | Status, commit and number of tunes, for monitoring |

[`src/tune.rs`](src/tune.rs) describes the tune. Unknown fields are refused,
so when the format grows, **deploy the server before releasing the
Configurator** that sends the new field, and make new fields optional so that
older tunes still load.

## Running it locally

```
TUNES_ADMIN_PASSWORD=dev cargo run
```

serves http://localhost:8767 with its database in `./data`. To share from a
local Configurator, start it with `VITE_TUNE_SERVER=http://localhost:8767`;
the development build may also share the virtual flight controller's tune.

`cargo test` runs the tests. `rotorflight-tunes --help` lists the options.

## Deploying

It runs on the same EC2 instance as the
[remote support relay](https://github.com/WingFlight/wingflight-remote-relay)
(port 8765) and the blackbox logs site (8766), on port **8767** behind the
same Caddy. It needs about 10 MB of memory and at most 250 MB of disk.

Every commit on `master` that passes CI is deployed within about a minute, as
for the logs site: CI publishes static binaries as a release, and a timer on
the server installs the latest one. If the new version doesn't answer
`/health`, the previous one is put back.

One-time setup:

1. Create the repository `rotorflight/rotorflight-tunes` and push `master`.
   It has to be **public**, as the server downloads the builds without a token.
   Wait for CI to publish the first build.
2. Add a DNS `A` record for `tune.rotorflight.org` with the same address as
   `remote.rotorflight.org` (DNS only, not proxied).
3. Copy the scripts to the server and run the installer:
   ```
   scp deploy/install.sh deploy/update.sh relay:
   ssh relay sudo bash install.sh
   ```
   For another domain or repository: `install.sh DOMAIN OWNER/REPO`.

| What | Where |
|------|-------|
| Admin password, options | `/etc/rotorflight-tunes.conf` (mode 600), then `sudo systemctl restart rotorflight-tunes` |
| Database | `/var/lib/rotorflight-tunes/tunes.sqlite3` |
| Caddy site | `/etc/caddy/sites.d/rotorflight-tunes.caddy` |
| Deployed commit | `/opt/rotorflight-tunes/deployed-commit`, and `commit` in `/health` |
| Logs | `journalctl -u rotorflight-tunes -u rotorflight-tunes-update -f` |
| Deploy again | `sudo FORCE=1 /opt/rotorflight-tunes/update.sh` (also ends a pin) |
| Go back | `sudo COMMIT=<12 digits> /opt/rotorflight-tunes/update.sh` deploys that build and stays there until `FORCE=1` |
