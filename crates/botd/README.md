# botd: the OSSC router's bot for Discord and Telegram

`botd` lets the core members of the OpenSource Students Club DBIT (OSSC) watch the router from
Discord and Telegram. One daemon runs both frontends. Each one runs when its config table and its
token are present. botd:

- posts router notifications: router online, temperature high or back to normal, WAN down or up,
  and optionally a daily summary and new Wi-Fi devices;
- answers read-only commands from core members only.

It makes **outgoing connections only**: the Discord gateway WebSocket, Discord REST, and Telegram
long polling. The router sits behind NAT, and nothing listens on it. botd runs as a transient
unprivileged user with no capabilities. It reads the other daemons' status files, `/proc` and
`/sys`, and **changes nothing**.

One 2.9 MB binary (aarch64, stripped). It uses tokio (single thread), rustls on *ring* with
Mozilla's roots compiled in, tokio-tungstenite for the gateway and hyper's HTTP/1.1 client
connection for REST.

## Commands

| Command | Who | What |
|---|---|---|
| `/status` | core | uptime, hottest zone (+ alertd state), load + CPU %, memory, WAN (up, address, gateway), internet (TCP connect to 1.1.1.1:443), both Wi-Fi networks (SSID, channel, width, clients), DNS cache hit rate + blocked, VPN peers if wgd runs |
| `/temp` | core | every thermal zone; alertd's threshold and state |
| `/clients` | core | Wi-Fi devices: name (routerd lease), IP, network (main/guest), signal, connected time, traffic, the last 3 bytes of the MAC (`mac_bytes_shown`) |
| `/network` | core | WAN interface, address, gateway, link (operstate, carrier), throughput now (counters sampled 1 s apart), totals since boot, LAN throughput |
| `/dns` | core | queries, cache hit rate, blocked, blocklist size, cache entries, upstreams |
| `/vpn` | core | WireGuard peers: name, last handshake, traffic, allowed IPs ("not deployed" without wgd). Peer endpoints (home IPs) are not shown |
| `/alerts` | core | alertd: state, temperature, threshold, last alert, Telegram/webhook channel status |
| `/help` | core | the list (admins also see admin commands) |
| `/bot` | admins | botd itself: connections, latency, session counters, errors, memory |
| `/id`, `/start` | anyone (Telegram) | "Your chat id is N; ask an admin to allow it." In allowed chats `/start` is `/help`. From a chat that is not allowed it is also recorded as an access request (see "Telegram access requests") |

On Discord, `/status` and `/network` are deferred: Discord shows "thinking…", and the reply
replaces it when ready. The others answer at once. On Telegram the slow ones show "typing…".

## Notifications

| Notification | Default (Discord / Telegram) | Detection |
|---|---|---|
| Router online | on / on | When the frontend first connects. Says how long after kernel start that was if the router booted less than 10 min ago. Not repeated if an earlier run posted it less than 10 min ago in the same boot (restart loop; the time is kept in `StateDirectory=botd`). |
| Temperature high / back to normal | on / **off** | alertd's `state` going ok→hot and hot→ok. A missing or stale (> 60 s) alertd file is ignored: nothing is posted without alertd. Telegram is off because alertd already sends these alerts to the same bot. |
| WAN down / back up | on / on | `wand` state if wand runs (fresh file), otherwise the default route via usb0/enx* and that interface's operstate/carrier. The new state must last `wan_debounce_s` (20 s). "Back up" says how long it was down. |
| Daily summary | off / off | Once per local day at `daily_summary_time` (local = `utc_offset`, default +05:30). Never right after a start past that time, and not while the clock is unsynced. |
| New Wi-Fi device | off / off | A MAC that stays connected `new_device_debounce_s` (60 s) and was not seen in the last 12 h. Main network only, unless `new_device_guests`. |

The first observation of each state is the baseline: botd does not post "WAN down" just because
the WAN was already down at start ("router online" shows the state). A notification that cannot be
delivered (the WAN is down, say) is retried for up to an hour.

Colours (Discord): command replies OSSC orange `#F88000`, routine notices gold `#F8C848`, alerts
red, recoveries green. Every message has the footer "OSSC Router · Managed by Pavan Gowda S K,
Mithun Gowda B.". Telegram gets the same content as HTML, with `[!]` and `[ok]` markers, split
into messages of at most 4000 characters at line boundaries.

## Security model

- **Tokens.** botd reads each token from its systemd credential (`$CREDENTIALS_DIRECTORY/discord-bot-token`,
  `telegram-token`, via `LoadCredential=`). Without a credential it reads the configured file,
  which must be mode 0600 (an empty file means "off").
  - Each token lives only inside a type whose Debug and Display print `[discord token]` or
    `[telegram token]`.
  - It leaves that type only when a request is built: the Discord token goes into an
    Authorization header value marked sensitive, the Telegram token into the request path.
  - Request paths are never printed: requests are logged by route label (`POST
    /channels/{id}/messages`, `telegram getUpdates`). Discord interaction tokens are in paths too.
  - Network, TLS and WebSocket errors become short fixed texts, never a library error's Debug
    (tungstenite's WriteBufferFull holds the identify frame).
  - Every error text, status-file error and panic message passes a redactor that replaces both
    tokens and their secret parts. Tests check every path.
- **Who may use it (Discord).** The interaction must:
  - come from the configured guild with a `member` (no DMs);
  - come from a user who has one of `core_role_ids` (from `member.roles`) or is in
    `admin_user_ids`;
  - be used in `channel_id`.

  Anyone else gets an ephemeral "not allowed" that only they see. Core members in the wrong
  channel are told which channel to use; others learn nothing about it. Admin commands also need
  `admin_user_ids`. `--check-config` refuses the guild id as a core role (it is @everyone).
- **Who may use it (Telegram).** Chats in `allowed_chat_ids` get the commands; admin commands
  also need the sender in `admin_user_ids`. Every other chat gets only the chat-id answer to
  `/start` or `/id`, at most once a minute per chat, and nothing else. Commands older than 5 min
  (sent while botd was down) are not answered. Commands addressed to another bot
  (`/status@OtherBot`) are ignored.
- **Untrusted text.** DHCP host names, SSIDs, peer names and alertd's error texts are cleaned
  (control characters removed, length capped).
  - Discord: they are markdown-escaped, and every message has `allowed_mentions: {"parse": []}`,
    so a device named `@everyone` pings no one.
  - Telegram: they are HTML-escaped, and botd emits only `<b>`, `<i>` and `<code>`.
- **Read-only and unprivileged.** botd reads no secret files: no Wi-Fi passphrases, no WireGuard
  keys. Under `DynamicUser=` it could not read them anyway. The status file holds no token,
  session id or message text. Since the Telegram access page it does hold chat ids: the allowed
  list botd runs with (`telegram_allowed`) and the chats that asked for access
  (`access_requests`: id, type, display name, @username, when, how often). It stays 0644 in
  /run/botd (rweb runs as another dynamic user and reads it); on the router only admins log in.

## Setup

### Discord

1. <https://discord.com/developers/applications> > New Application ("OSSC Router"). Copy the
   **Application ID** (General Information).
2. Bot > Reset Token, and copy the token. Leave every *Privileged Gateway Intent* off: botd asks
   only for GUILDS.
3. Discord client: User Settings > Advanced > Developer Mode on. Then copy:
   - the **server id** (right-click the server);
   - the **private channel id** (right-click the channel);
   - the **core role id(s)** (Server Settings > Roles);
   - optionally the admins' **user ids**.
4. On the board, put the ids in `/etc/rustino/botd.toml` (from `botd.toml.example`) and store the
   token:
   `sudo install -m 600 /dev/null /etc/rustino/discord-bot.token && sudo nano /etc/rustino/discord-bot.token`
5. `botd invite-url` prints the OAuth2 URL (scopes `bot applications.commands`, permissions View
   Channels, Send Messages, Embed Links and Read Message History = 84992). Open it and add the bot
   to the server.
6. **Add the bot (or its role) to the private channel's permission overrides** (View Channel,
   Send Messages, Embed Links). Otherwise the bot cannot see the channel, and notifications fail
   with 403. botd logs a warning when the channel is missing from the guild it sees.
7. Slash commands are registered at each start (a PUT of the whole list, idempotent).
   `botd register` does it once by hand.

### Telegram (@OSSCRTBot)

The token is `/etc/rustino/telegram.token`, the same file alertd uses to send alerts.

1. Start with `[telegram]` and `allowed_chat_ids = []`.
2. Send `/id` to the bot from each chat that should be allowed (a private chat, or the core
   group). Put the ids in `allowed_chat_ids`, and your user id in `admin_user_ids` if wanted.
   Restart botd.
3. **alertd coexistence.** alertd only *sends* (sendMessage), which does not conflict with
   polling. Its one-shot `alertd chat-ids` uses getUpdates, which conflicts with botd's polling
   (HTTP 409: botd backs off and logs it). While botd runs, use `/id` instead. A webhook set on
   the bot also causes 409; botd does not delete it.

### Telegram access requests (rweb's "Telegram access" page)

When a chat that is not in `allowed_chat_ids` sends `/start` or `/id`, botd records it (no message
text) in `access_requests` of its status file: the last 20 distinct chats, deduplicated by chat
id, with type, display name (control and bidi-override characters removed, at most 64
characters), @username, last time and count. The list is kept across restarts in
`$STATE_DIRECTORY/access-requests.json` (0600; saved at most once a minute and at stop), because
allowing a chat restarts botd. botd itself never changes its config: rweb's Telegram access page
queues the change and `rweb apply` (root) edits `[telegram] allowed_chat_ids` in
`/etc/rustino/botd.toml` (comments kept, `botd --check-config` on the candidate, previous file kept
as `botd.toml.rweb-bak`) and restarts botd. The same page picks the chat for alertd's temperature
alerts (`chat_id` in `/etc/rustino/alertd.toml`, alertd restarted). Allowed chats also get the
notifications unless `notify_chat_ids` is set.

### Deploy (needs the user's go-ahead on the board)

```
install -m 755 botd /usr/local/bin/botd
install -m 644 crates/botd/botd.service /etc/systemd/system/botd.service
install -m 644 botd.toml /etc/rustino/botd.toml
install -m 600 /dev/null /etc/rustino/discord-bot.token   # then paste the token (or leave empty: Discord off)
test -e /etc/rustino/telegram.token || install -m 600 /dev/null /etc/rustino/telegram.token
botd --check-config /etc/rustino/botd.toml
systemctl daemon-reload && systemctl enable --now botd
journalctl -u botd -f        # botd status
```

`LoadCredential=` fails the unit (243/CREDENTIALS) when a token file is missing, hence the empty
placeholders.

## Behaviour details

### Discord gateway (src/discord/gateway.rs, a state machine without I/O)

- Connects to `wss://gateway.discord.gg/?v=10&encoding=json` (from GET /gateway/bot, which also
  checks the token and the identify budget). Uses intents GUILDS only, no compression.
- After Hello: Identify, or Resume if a session exists. The first heartbeat comes after
  `interval × random(0..1)`, then one every interval.
- A heartbeat that falls due while the previous one is unacknowledged means a zombie connection:
  botd closes with 4000 and resumes on `resume_gateway_url`. A host outside `*.discord.gg` is
  never used.
- Op 1: heartbeat now. Op 7: close 4000, resume at once. Op 9: wait 1-5 s, then resume (`d:
  true`) or identify anew (`d: false`).
- Close codes:
  - 4004 (bad token) and 4010-4014 (shards, API version, intents) are fatal: the frontend stops
    and botd exits 78 if no frontend is left (`RestartPreventExitStatus=78`).
  - 4007 and 4009 need a new session.
  - Everything else resumes.
- Reconnects back off from 1 s, doubling to 120 s with jitter. The backoff resets only after
  READY or RESUMED, not on TCP connect.
- At most 5 identifies in 10 minutes, so a session that dies at once cannot burn the
  1000-a-day identify budget.
- Timeouts: no Hello in 20 s, or no READY in 30 s, means reconnect.
- REST 401 anywhere counts like 4004.

### Discord REST (src/discord/rest.rs, src/ratelimit.rs)

- `PUT /applications/{app}/guilds/{guild}/commands` at start, retried with backoff.
- `POST /interactions/{id}/{token}/callback`: type 4 (reply), type 5 (deferred) or an ephemeral
  denial.
- `PATCH /webhooks/{app}/{token}/messages/@original`: the deferred reply.
- `POST /channels/{id}/messages`: notifications.
- Rate limits, roughly per route (with the major id): remaining and reset from `X-RateLimit-*`.
  - A 429 waits `retry_after` from the body (or `Retry-After`) and retries, up to 30 s; a
    longer one gives up for now (notifications retry later).
  - `global` blocks every route.
  - 5xx is retried twice.
- One kept-alive HTTPS connection is reused; requests time out after 15 s.

### Telegram (src/telegram/)

- `getMe` (token check, @username for `/cmd@name`) and `setMyCommands` (the menu: Core commands +
  `/id`).
- `getUpdates` long polling: timeout 50 s, offset tracking, `allowed_updates: ["message"]`.
  Malformed updates still advance the offset.
- Errors:
  - 409: wait at least 10 s, doubling.
  - 429: wait `retry_after`.
  - Others: 2 s doubling to 5 min.
  - 401/404: the Telegram frontend stops.
- Replies use `sendMessage` with `parse_mode: HTML`, link previews off, as a reply to the
  command.

## Status file

`/run/botd/status.json`, rewritten every 5 s and on connection state changes (contract in
docs/status-files.md):
per frontend its state, connected, since, session counters (Discord), bot user, latency, last
event, last error (redacted) and command/notification counters, plus `last_online_post`,
`telegram_allowed` and `access_requests` (above).
`botd status [--json]` prints it.

## Files

| File | What |
|---|---|
| src/main.rs | CLI: run, `--check-config`, `invite-url`, `register`, `status` |
| src/daemon.rs, src/app.rs | wiring: tokens, frontends, notifier loop, status writer, signals, exit codes |
| src/config.rs | `/etc/rustino/botd.toml`, validation |
| src/secret.rs | token types, loading (credential / 0600 file), the redactor |
| src/sources.rs | status files, /proc, /sys, WAN resolution (wand, or routes + fib_trie) |
| src/report.rs, src/views.rs | the neutral report and every command / notification view |
| src/commands.rs | the command list (access, effect, slow) and execution |
| src/notify.rs | transitions and debouncing (injected clock) |
| src/status.rs | botd's own status file |
| src/telegram/access.rs | access requests: recording, cleaning, bound, saving |
| src/http.rs | HTTPS transport (hyper + rustls/ring + webpki roots) |
| src/discord/ | gateway machine, I/O loop, REST, interactions/authorization, embeds |
| src/telegram/ | Bot API client, polling loop, update parsing/authorization, HTML |
| testdata/board/ | fixture /proc, /sys and /run trees (with a hostile DHCP host name) |

## Tests

`cargo test -p botd` needs no network. It covers:

- the gateway (hello, identify, heartbeat, missed ACK, resume, op 7, op 9, close codes, backoff,
  identify budget) with fake frames, and the I/O loop against a fake gateway on loopback;
- interaction parsing and the authorization matrix;
- every view from the fixture trees, the embed limits (60 clients) and the Telegram split (120
  clients);
- escaping;
- redaction in every error path;
- the REST rate limits (429, buckets, global) and the Telegram 409/429 policy;
- a full Telegram polling session against a scripted API;
- config validation, notifier transitions with an injected clock, and the status file contract.

## Adding admin commands with side effects (not implemented)

The command layer has `Access::Admin` (enforced before execution) and an `Effect` enum, today only
`ReadOnly`. The planned path (see src/commands.rs) matches rweb's apply units:

1. The handler queues a fixed-kind request file in botd's `StateDirectory=`.
2. A root `botd-apply.path` unit starts `botd apply`, which accepts only known kinds, re-checks
   them, acts, and writes a result that botd reports.

botd itself never gets privileges.

## Not covered / choices

- Local time is a fixed `utc_offset` (default +05:30, no time zone database).
- Discord interactions are not answered over HTTP (no public endpoint).
- No message content intent: botd cannot read channel messages.
- One kept-alive connection per host. Telegram replies sent during a long poll open their own.
