# alertd: temperature alerts for the router (Telegram, Discord)

`alertd` watches the board's thermal zones. When the CPU stays hot, it sends a message to
Telegram, to a Discord channel, or to both. It sends one more message when the board has cooled
down. It is one small process with no capabilities, running as a transient user. It writes
`/run/alertd/status.json` for the web UI.

## Behaviour

Every `interval_s` (10 s) it reads `/sys/class/thermal/thermal_zone*/{type,temp}`. It takes the
hottest zone whose type matches `zones` (default `cpuss*`, i.e. `cpuss0-thermal` and
`cpuss1-thermal`). If no zone matches, it uses the hottest zone of all and logs a warning. A zone
whose `temp` can't be read, or holds a placeholder value like -273000, is skipped.

| State | Becomes | When | Message |
|---|---|---|---|
| ok | hot | every sample `>= threshold_c` (45.0) for `sustain_s` (120 s) | "too hot", at once |
| hot | hot | every `repeat_min` (30) while hot; `repeat_min = 0` means no repeats | "still too hot" |
| hot | ok | every sample `< threshold_c - hysteresis_c` (42.0) for `sustain_s` | "back to normal", once |

- One sample below the threshold restarts the hot timer.
- While hot, a sample between 42 and 45 °C restarts the cool-down timer. No repeats are sent
  while cooling down.
- alertd starts in "ok" with no history. A restart while hot therefore alerts again only after a
  full sustain period: there is no alert storm, even if it crash-loops.
- The timers run on the monotonic clock. The board has no RTC and NTP steps the date after boot.
  The unix times in the status file are converted from it, so they are right as soon as the
  clock is.

A message looks like this. The first line is the tag, which defaults to "<hostname> Router":

```
OSSC Router: too hot, 47.3 °C
Sensor: cpuss1-thermal (threshold 45.0 °C)
Hot for: 2 min
Load (1 min): 1.23
Uptime: 2 d 3 h
Wi-Fi clients: 3 (lan 2, guest 1)
WAN: usb0
Host: OSSC
```

Where the data comes from:
- Wi-Fi clients: `/run/apd/status.json`.
- DHCP leases: `/run/routerd/status.json`, used only when apd's file is missing.
- WAN: `/run/wand/state.json`. NetworkManager runs the WAN today, so this line is usually absent.

A missing file, or one older than 60 s, just leaves its line out.

- **Telegram:** HTML parse mode, with every dynamic value escaped. The tag is bold.
- **Discord:** the headline goes in `content`, so it shows in notifications. The details go in an
  embed coloured by state: orange for hot, red for still hot, green for back to normal, blue for
  the test message.
  - Markdown in dynamic values is escaped, and `allowed_mentions` is empty, so nothing can ping
    `@everyone`.
  - The username is the tag (left out if it contains "discord", which Discord refuses). Both
    texts are capped at 2000 characters.

## Delivery

The sampling loop never waits on the network. Each configured channel has its own delivery
thread with a small queue (8 messages).

- **When it is retried:** on a network error, an HTTP 5xx, or a 429. A 429's `retry_after` is
  honoured; Telegram sends it as integer seconds and Discord as float seconds or a `Retry-After`
  header.
- **Backoff:** 2 s, 5 s, 15 s, 30 s, 1 min, 2 min, then every 5 min. After an hour the message is
  dropped. So an alert raised while the WAN is down still arrives when it comes back.
- **Permanent errors:** a 4xx such as a bad token, an unknown chat or a deleted webhook drops that
  message. The error shows in the status file and in the journal.
- **At start:** each thread checks its credentials once. Telegram calls `getMe`; Discord sends a
  GET to the webhook. A wrong token shows up at once rather than at the first hot afternoon.

The HTTP client is `ureq` 3 with rustls on *ring* and Mozilla's root certificates compiled in
(webpki-roots).
- It reads no system CA files and has no C TLS library: aws-lc-rs is not in the tree.
- Timeouts: 5 s DNS, 8 s connect, 20 s per request.
- It never follows a redirect, so a secret URL cannot be sent to another host, and it refuses
  plain HTTP.

## Secrets

| Secret | File (0600 root) | systemd credential | Format |
|---|---|---|---|
| Telegram bot token | `/etc/rustino/telegram.token` | `telegram-token` | `123456789:AAH...` from @BotFather |
| Discord webhook URL | `/etc/rustino/discord.webhook` | `discord-webhook` | `https://discord.com/api/webhooks/<id>/<token>` |

The service reads them from `$CREDENTIALS_DIRECTORY` (`LoadCredential=`). By hand (`sudo alertd
test`, `sudo alertd chat-ids`) they are read from the files. A file must be mode 0600, or it is
refused, like wgd's key.

**An empty file means "not configured".** systemd fails a unit whose `LoadCredential=` source is
missing (243/CREDENTIALS). The deploy steps therefore create both files empty, and you fill in
only the channels you use. The alternatives were:
- `ImportCredential=`: it skips missing credentials, but only searches `/etc/credstore/` and
  similar, not `/etc/rustino/`.
- Reading the files directly: not possible, since the files are root-only and the service runs as
  a `DynamicUser`.

The Discord webhook URL is accepted only from `discord.com`, `discordapp.com` or their `ptb.` and
`canary.` subdomains. The path must be `/api[/vN]/webhooks/<17-20 digit id>/<token>`, with no
port, user info, query or fragment.

The secrets never appear in logs, errors, Debug output or the status file:
- The bot token prints as `bot***`.
- The webhook prints as `discord webhook …/1234` (the first 4 digits of its id).
- HTTP errors are mapped to short fixed texts, never ureq's own message, which can contain the
  URL. Everything also passes a final redaction.
- No `log` logger is installed, so ureq and rustls stay silent.

## Files

| Path | What |
|---|---|
| `/etc/rustino/alertd.toml` | config: thresholds, timing, zones, Telegram `chat_id` (0644, no secrets); `alertd.toml.example` |
| `/etc/rustino/telegram.token`, `/etc/rustino/discord.webhook` | the secrets (0600 root; may be empty) |
| `/run/alertd/status.json` | status, as in `docs/status-files.md` (every `interval_s`) |
| `alertd.service` | the systemd unit: `DynamicUser`, no capabilities, `ProtectSystem=strict` |

## Commands

```sh
alertd --check-config /etc/rustino/alertd.toml   # config errors fail; missing secrets only print
sudo alertd test          # send a test message to every configured channel; one line per channel
sudo alertd chat-ids      # Telegram chats that messaged the bot (to find your chat_id)
alertd status             # print /run/alertd/status.json
ALERTD_DEBUG=1 alertd --config ./alertd.toml   # run in the foreground
```

## Deploy (on the board, as root)

```sh
install -m 0755 alertd /usr/local/bin/
install -d -m 0755 /etc/rustino
[ -e /etc/rustino/alertd.toml ] || install -m 0644 alertd.toml.example /etc/rustino/alertd.toml
# empty placeholders (LoadCredential needs both files; empty = not configured). Never overwrite:
# `install /dev/null` on an existing file would erase the secret in it.
for f in telegram.token discord.webhook; do
  [ -e /etc/rustino/$f ] || install -m 0600 /dev/null /etc/rustino/$f
done
install -m 0644 alertd.service /etc/systemd/system/
alertd --check-config /etc/rustino/alertd.toml
systemctl daemon-reload && systemctl enable --now alertd
journalctl -u alertd -n 20      # "telegram: ready (bot @..., chat ...)" / "discord: ready (...)"
```

It runs now with both channels "not configured". Set them up as below. After changing a secret
or the config: `systemctl restart alertd`. It reads them only at start.

## Setup

### Telegram

1. In Telegram, talk to **@BotFather**: send `/newbot`, choose a name and a username ending in
   `bot`. It replies with the token (`123456789:AAH...`).
2. On the board, paste the token into the file created 0600 by the deploy steps, so it never
   lands in the shell history:
   ```sh
   sudo nano /etc/rustino/telegram.token      # paste the token, save
   ```
3. Open your bot in Telegram (`https://t.me/<username>`) and press **Start** (or send `/start`).
4. `sudo alertd chat-ids` prints `chat_id = 987654321  # private Pavan @...`. Put that line into
   `/etc/rustino/alertd.toml`, replacing the commented-out example line. For a group, add the bot to the group, send a message there, and
   use the negative id.
5. `sudo alertd test`, then `sudo systemctl restart alertd`.

### Discord

1. In the Discord channel: **Edit Channel > Integrations > Webhooks > New Webhook**, then
   **Copy Webhook URL**.
2. `sudo nano /etc/rustino/discord.webhook`: paste the URL and save. The file was created 0600
   by the deploy steps.
3. `sudo alertd test`, then `sudo systemctl restart alertd`.

## Limitations

- *ring* has no post-quantum key exchange; rustls 0.23.48 deprecated its provider for that
  reason. Connections use classical X25519/ECDHE, which is fine for alerts.
- A message waiting for retry carries the facts from when it was raised: "hot for", load and
  clients.
- Telegram only: `chat-ids` lists the chats in the updates Telegram has not yet delivered
  (kept for 24 h). It does not consume them. It fails with 409 if a webhook is set on the bot.
- Not validated on the board yet. First tests: the credential path under systemd, DNS and TLS
  from the board, and a real hot period (e.g. `stress-ng --cpu 4`).
