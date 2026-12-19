# Rotorflight Tunes

The website behind **Share tune** in the
[Rotorflight Configurator](https://github.com/rotorflight/rotorflight-configurator):
**https://tunes.rotorflight.org**.

A pilot presses *Share tune* on the Configurator's Profiles tab, picks the
profiles, adds their equipment and notes if they like, and gets a link such as
`https://tunes.rotorflight.org/t/Ab3dE5gH7j`. Anyone with the link sees a tune
sheet with the PID profiles, bandwidths, tail and governor settings, rates and
setup, the flight controller, and the firmware release with its commit, and can
save it as an image.

Below the sheet is the tune as commands for the Rotorflight CLI, to copy and
paste ([`src/cli.rs`](src/cli.rs)). They set the PID and rate profiles to what
the sheet shows. Other profile settings, servos, gearing and the receiver are
not part of them.

Pilots need no account. The Configurator that shared a tune keeps its delete
key and can delete it again.

The start page searches the tunes by model, pilot, equipment and board, and
shows **pro pilot tunes**, which the Rotorflight team chooses (see
[Admins](#admins)). The pilot decides when sharing whether the search may find
the tune; otherwise only its link leads to it.

## Keeping spam out

Sharing without signing in is open to bots, so several layers work together.
[`src/spam.rs`](src/spam.rs) has the details and the numbers.

| Layer | What it does |
|-------|--------------|
| Nothing to gain | A tune is numbers in plausible ranges plus a few short texts. Links and e-mail addresses are refused, pictures don't exist, unknown fields are refused. Tunes are `noindex` for search engines. Our own search only shows what someone looks for: there is no list of new tunes to get onto, notes aren't searched, and only admins choose what the start page shows. |
| Proof of work | Every share needs a solved challenge (SHA-256, 18 bits): about a second in the Configurator. It doubles with every share after the third in a day, and for everyone while the site is flooded. A challenge is signed, works once and expires after 10 minutes. |
| Limits | 6 shares an hour and 20 a day per sender (IPv4 address or IPv6 /64), 120 an hour and 600 a day for the whole site, 50,000 tunes in total. |
| Duplicates | The same tune again gets the existing link instead of a new page. |
| Reports | Every tune has *Report this tune*. One report takes it out of the search and three from different visitors hide it, until an admin decides. Reports can't affect an approved tune again, and a hidden one can't be shared again. |
| Admins | `/admin` shows reported tunes first and can approve, hide and delete, one or many at once, such as everything from one sender. |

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
  controller. It does send what the pilot typed in, the flight controller's
  manufacturer and board name, the firmware release and commit, and the servo,
  gear ratio and receiver settings.
- A tune nobody has opened for a year is deleted, a hidden one after 90 days.
  Pro pilot tunes stay.

## Admins

Admins sign in with GitHub, the same way as on
[logs.rotorflight.org](https://logs.rotorflight.org). `--admin` (repeatable)
names a GitHub account. Give its **numeric user ID**
(`https://api.github.com/users/<login>` shows it as `id`, and so does trying to
sign in): it never changes, while a login can be renamed and then registered
by someone else.

`/admin` lists every tune, 50 to a page. The list can be searched, filtered
(reported, hidden, pro, link only, age, not opened for some time) and sorted by
age or by how long nobody has opened them. To clean up, filter it, then delete
the selected tunes or all that were found. This asks first and can't be undone.
Pro tunes are left out. *N from this sender* shows everything one sender shared
in the last 7 days. Admins looking at a tune don't count as opening it.

Choose a pro pilot tune on `/admin` or on the tune's own page, with *Add to pro
tunes*. Anyone can type in any pilot's name, so make sure it really is theirs.
A tune that was shared with its link only can't be chosen.

## API

Open to every origin. Errors are Problem Details
([RFC 9457](https://www.rfc-editor.org/rfc/rfc9457)) with a `detail` that can
be shown to the pilot.

| Request | What |
|---------|------|
| `GET /api/v1/challenge` | `{challenge, difficulty, expires_in}` |
| `POST /api/v1/tunes` | `{challenge, nonce, tune, listed}`, where `listed` (default false) lets the search find it and SHA-256 of `<challenge>:<nonce>` starts with `difficulty` zero bits. Answers 201 with `{id, url, delete_key}`, or 200 with `{id, url, existing, listed}` for a duplicate, which stays as it is |
| `GET /api/v1/tunes/<id>` | The tune as JSON |
| `DELETE /api/v1/tunes/<id>` | With `Authorization: Bearer <delete_key>`; answers 204 |
| `GET /health` | Status, commit and number of tunes, for monitoring |

[`src/tune.rs`](src/tune.rs) describes the tune. Unknown fields are refused,
so when the format grows, **deploy the server before releasing the
Configurator** that sends the new field, and make new fields optional so that
older tunes still load.

## Running it locally

```
cargo run -- --dev-user your-login --admin 1
```

serves http://localhost:8767 with its database in `./data`. `--dev-user` makes
signing in work without GitHub; it is refused for anything but localhost. To share from a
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
2. Add a DNS `A` record for `tunes.rotorflight.org` with the same address as
   `remote.rotorflight.org` (DNS only, not proxied).
3. Create a [GitHub OAuth app](https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/creating-an-oauth-app),
   ideally owned by the Rotorflight organization, with the homepage
   `https://tunes.rotorflight.org` and the callback URL
   `https://tunes.rotorflight.org/auth/callback`. The logs site's app can't be
   used, as GitHub allows one callback domain per app.
4. Copy the scripts to the server and run the installer:
   ```
   scp deploy/install.sh deploy/update.sh relay:
   ssh relay sudo bash install.sh
   ```
   For another domain or repository: `install.sh DOMAIN OWNER/REPO`.
   It takes over the admins of the logs site if that is on the same server.
5. Fill in the OAuth app (and the admins, `TUNES_ARGS="--admin 1234567 --admin ..."`)
   in `/etc/rotorflight-tunes.conf`, then `sudo systemctl restart rotorflight-tunes`.

| What | Where |
|------|-------|
| OAuth app, admins, options | `/etc/rotorflight-tunes.conf` (mode 600), then `sudo systemctl restart rotorflight-tunes` |
| Database | `/var/lib/rotorflight-tunes/tunes.sqlite3` |
| Caddy site | `/etc/caddy/sites.d/rotorflight-tunes.caddy` |
| Deployed commit | `/opt/rotorflight-tunes/deployed-commit`, and `commit` in `/health` |
| Logs | `journalctl -u rotorflight-tunes -u rotorflight-tunes-update -f` |
| Deploy again | `sudo FORCE=1 /opt/rotorflight-tunes/update.sh` (also ends a pin) |
| Go back | `sudo COMMIT=<12 digits> /opt/rotorflight-tunes/update.sh` deploys that build and stays there until `FORCE=1` |
