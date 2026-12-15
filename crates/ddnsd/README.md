# ddnsd: dynamic DNS for the UNO Q router

ddnsd keeps a DNS name pointing at the router: it finds the public IPv4 address (HTTPS echo
services) and the WAN's global IPv6 address (wand), and publishes them at **DuckDNS**,
**Cloudflare** (API v4), any **dyndns2** provider (No-IP, Dynu and others) or a **custom URL**.
It updates only when the address changes, refreshes every few weeks anyway, backs off on errors
and stops for good on answers like `badauth` until the settings change. One thread, ~3.5 MB RSS,
2.2 MB binary (aarch64, release).

**Behind the current uplink** (the Mac's Internet Sharing at home, the college server's NAT) the
published address is the upstream's public address: the name then reaches the upstream router,
not this one. Reaching the router from outside also needs a port forward upstream (on every NAT
in front of it).

## Files

| Path | What |
|---|---|
| `/etc/rustino/ddns.toml` | config (0644, no secrets); `ddns.toml.example` |
| `/etc/rustino/ddns.secret` | the secret (root 0600): DuckDNS token, Cloudflare API token, dyndns2 password or the custom URL's `{secret}`; passed in as the systemd credential `ddns-secret`. An **empty** file means "not configured" |
| `/run/ddnsd/status.json` | status (0644), as in `docs/status-files.md`; rewritten on every change and at least every minute; `"state": "stopped"` after a clean exit |
| `/var/lib/ddnsd/state.json` | saved state (0600): published addresses, last success, a fatal stop, the last answer, and a salted SHA-256 fingerprint of the publishing settings + secret |
| `ddnsd.service` | the unit: DynamicUser, no capabilities, network only |

## Config (`/etc/rustino/ddns.toml`)

| Key | Default | Meaning |
|---|---|---|
| `enabled` | `false` | off: ddnsd idles, status `disabled`, `--check-config` prints `ok: disabled ...` |
| `provider` | — | `duckdns`, `cloudflare`, `dyndns2`, `custom` (required when enabled) |
| `hostname` | — | the name to update (DuckDNS: `NAME` or `NAME.duckdns.org`) |
| `ipv4`, `ipv6` | `true`, `false` | which records to publish |
| `interval_s` | 300 | address check period (60-86400) |
| `min_interval_s` | 60 | never two updates closer than this (30-3600) |
| `force_days` | 25 | refresh even without a change (1-365) |
| `ipv4_detect` | ipify, ifconfig.co/ip, Cloudflare's /cdn-cgi/trace | echo services, tried in order (1-8) |
| `wan_state` | `/run/wand/state.json` | where the IPv6 address comes from |
| `[cloudflare] zone`, `proxied`, `ttl` | —, `false`, `1` | zone name (its id is looked up), proxy flag, TTL (1 = auto or 60-86400) |
| `[dyndns2] server`, `username` | — | e.g. `dynupdate.no-ip.com`, `api.dynu.com` (https); the password is the secret |
| `[custom] url` | — | https URL with `{hostname}` `{ipv4}` `{ipv6}` `{secret}` (URL-encoded when filled in; only in the path/query) |
| `[duckdns] api`, `[cloudflare] api` | the real endpoints | hidden test hooks: where the API lives |

With `enabled = false` only the values present are checked (the admin page can save half a form);
settings of the other providers may stay in the file. Unknown keys are refused.

**URLs** must be `https://`. Plain `http://` is accepted only to a loopback literal (`127.0.0.1`,
`[::1]`, `localhost`): that is how the tests reach their fake provider. No user info, no
fragment, no redirects followed (a redirect could carry the secret elsewhere).

## Providers

| Provider | Request | Success | Stops (fatal) | Retries |
|---|---|---|---|---|
| DuckDNS | `GET /update?domains=NAME&token=T&ip=A[&ipv6=B]&verbose=true` | `OK` | `KO` (wrong token or domain) | other HTTP answers, network |
| Cloudflare | Bearer token; `GET /zones?name=Z`, `GET /zones/ID/dns_records?type=A&name=H`, then `PUT .../dns_records/RID` or `POST .../dns_records` (A and AAAA) | `"success": true` (an already-correct record is not rewritten: `nochg`) | HTTP 401/403, error codes 9109, 10000, 9103, 6003, 6111, zone not found, other 4xx | 429, 5xx, network; a record deleted meanwhile is looked up again |
| dyndns2 | `GET /nic/update?hostname=H&myip=A[,B]`, Basic auth, User-Agent `rustino-ddnsd/VERSION (OSSC router)` | `good`, `nochg` | `badauth`, `nohost`, `notfqdn`, `abuse`, `badagent`, `!donator`, `numhost`, `!yours`, HTTP 401/403 | `911`, `dnserr` (at least 30 min), anything else |
| custom | `GET` the filled-in URL | HTTP 2xx | HTTP 401, 403 | anything else |

Zone and record ids from Cloudflare are used in URL paths only when they are hex.

## When it updates (the state machine, `src/machine.rs`)

- Every `interval_s` it re-detects. IPv4: the first echo answer that is a public address
  (private, loopback, CGNAT 100.64/10, link-local, multicast and reserved answers are refused;
  IPv4-only connections, at most 4 KiB read). IPv6: the active WAN's first 2000::/3 address in
  wand's state. A failed detection keeps the last good address (no internet now is not a new
  address) and shows the error.
- An update is sent when a detected address differs from the published one, when `force_days`
  have passed since the last success, or on "update now" (SIGHUP); never within
  `min_interval_s` of the previous attempt (10 s for "update now").
- Retryable errors: backoff 60 s, doubling, at most 1 h (at least what the provider asks: 30 min
  for `911`), reset on success.
- Fatal answers: no more attempts (state `fatal`, the reason in `fatal`) until the config or
  secret changes (a new fingerprint) or "update now". The stop survives restarts.
- A restart with the same settings and secret does not update again.

Status `state`: `ok`, `disabled`, `waiting` (no address yet, or waiting for the minimum interval),
`updating`, `backoff`, `fatal`, `error` (no or unusable secret), `stopped`.

## Security

- `DynamicUser=yes`, no capabilities, `ProtectSystem=strict`, `PrivateDevices`, `@system-service`
  minus `@privileged @resources`, `AF_INET AF_INET6 AF_UNIX` only, `MemoryDenyWriteExecute`.
- The secret reaches the service only as a credential; outside systemd the file must be 0600.
  It never appears in logs, the status file, the saved state or error texts: `Secret`'s Debug and
  Display print `***`, every text is redacted (raw and URL-encoded) before it leaves, URLs are
  logged as `scheme://host/path` only (DuckDNS and custom templates carry it in the query), and
  ureq's errors are mapped to short texts without the URL. Tests scan status, state and log.
- The fingerprint is a salted SHA-256 in a 0600 file of the service's own state directory.

## Commands

```sh
ddnsd [--config PATH] [--secret PATH]   # run (default /etc/rustino/ddns.toml; the secret as above)
ddnsd --check-config PATH                # validate (the secret is not needed): "ok: ..." or the reason
ddnsd status [--json]                    # the status file
sudo systemctl reload ddnsd              # update now (also after a fatal stop)
sudo systemctl restart ddnsd             # after changing the config or the secret
```

## Deploy

`sudo deploy ddns` (system/deploy) installs the binary, the unit and `ddns.toml.example` as
`/etc/rustino/ddns.toml` (enabled = false), and creates an **empty 0600
`/etc/rustino/ddns.secret` before the unit is installed**: `LoadCredential=` fails the unit
(243/CREDENTIALS) when the file is missing. The admin page (Dynamic DNS) writes the config and
the secret through `rweb apply` and starts, restarts or stops the unit.

## Tests

- Unit tests (`cargo test -p ddnsd`): each provider's request (URL encoding, auth) and answer
  (success, fatal, retry), detection parsing (plain, trace, invalid and private answers), the
  state machine with an injected clock (change, min interval, force, backoff, fatal, update now),
  config validation, persistence, redaction.
- `tests/e2e.rs`: the real binary against a fake provider + echo on 127.0.0.1 (dyndns2, DuckDNS,
  Cloudflare create/update, restart, badauth/KO, SIGHUP). `DDNSD_TEST_FAST=1` (tests only) turns
  the timings into seconds.
- `system/tests/ddnsd-netns-test.sh`: the same on the board in a user + net + PID namespace
  (only loopback exists there; nothing real can be contacted).
