# wgd: WireGuard VPN for the UNO Q router, in user space

The board's kernel (7.2.11-arduino1+) has no `wireguard` module, but TUN is built in. wgd runs
WireGuard in user space: Cloudflare's **boringtun** does the protocol (Noise IK handshake,
ChaCha20-Poly1305 sessions, timers, cookies), and wgd is the device around it. It speaks the
standard protocol, so the official WireGuard apps (Android, iOS, macOS, Windows) and kernel peers
connect to it unchanged.

## Why boringtun's protocol layer, not its `device` module

`boringtun::device` brings its own thread pool, epoll and TUN code (with its own `unsafe`), an
old `socket2 0.4`, and is configured through the `wg` UAPI socket, so a second config path would
sit next to ours. wgd uses only `boringtun::noise` (`Tunn`, `RateLimiter`,
`parse_handshake_anon`) and does the device part itself in one small poll loop:

- **UDP in:** the device-wide rate limiter checks MAC1 and answers with cookies under load
  (100 handshakes/s, as in boringtun's device), before any Diffie-Hellman. The datagram is routed to
  a peer: handshake initiations by the sender's static key, everything else by our receiver index.
  `Tunn::decapsulate` decrypts. Queued packets are flushed. **Cryptokey routing:** a decrypted packet
  reaches the TUN only if its inner source address maps back to that peer's allowed IPs. The peer's
  endpoint follows its last authenticated packet (roaming).
- **TUN in:** longest-prefix match on allowed IPs, then `Tunn::encapsulate`, then send to the
  peer's endpoint.
- **Timers:** every 250 ms (`update_timers`). The rate-limiter count resets every second.
  `/run/wgd/status.json` is written every 5 s.

## VPN client (`[client]`, wgc0)

The router can also connect OUT to a remote WireGuard server (a VPN provider, the club's server):
a second TUN interface (`wgc0`), its own UDP socket, key and `Device`, in the same poll loop as wg0.
Without a `[client]` table nothing changes: the config, the status file and the routes are as before.

- **Set up** on the admin page (VPN > VPN client: import a wg-quick `.conf`, pasted or uploaded, or
  the form). rweb's apply path (root) writes `[client]`, the private key `/etc/rustino/wgc.key` and
  an optional preshared key `/etc/rustino/wgc.psk` (both 0600, never in the TOML, never shown again),
  adds the `vpnc` firewall zone (system/router/firewall-vpnc.toml) through rfw's 120 s
  confirm/rollback, and reloads wgd (SIGHUP restarts only the client; road warriors keep their
  sessions). By hand: `sudo wgd genkey --file /etc/rustino/wgc.key` prints the public key for the
  server; the keys are documented in `wireguard.toml.example`.
- **split** (default): routes in the main table for the remote networks (allowed IPs other than /0).
- **full**: the kernel (7.2.11-arduino1+) has no policy routing (`CONFIG_IP_ADVANCED_ROUTER` is off,
  `ip rule` answers EOPNOTSUPP), but the FIB matches the TOS byte. rfw marks the LAN's forwarded IPv4
  connections DSCP 7 before routing (vpnc zone `full_tunnel = ["lan"]`, connections the LAN starts
  only, so port-forward answers keep the WAN) and clears the mark after routing; wgd adds
  `0.0.0.0/0 tos 0x1c dev wgc0`. The router's own traffic (TOS 0) keeps the WAN; every more specific
  route (LANs, wg0's subnet, the WAN's subnet, static routes) still wins; the endpoint gets a host
  route through the WAN gateway (it never enters its own tunnel; it follows failover). Without the
  kill switch the TOS route exists only while the tunnel is up (fail-open to the WAN).
- **kill switch** (full mode): `unreachable 0.0.0.0/0 tos 0x1c metric 4294967295` too. It is not
  tied to wgc0, so it holds while the tunnel is down **and while wgd is stopped or restarting**
  (wgd keeps it on SIGTERM); it is removed when the client is switched off, removed, set to split,
  or by `wgd client-cleanup` (`deploy vpn-off` runs it). After a reboot it is back once wgd starts
  (a few seconds after rfw); until then marked LAN traffic uses the WAN default.
- **IPv6**: an IPv6 tunnel address with `::/0` routes `::/1` + `8000::/1` through the tunnel in full
  mode (the router's own IPv6 too: IPv6 routes have no TOS key); without one, rweb adds the rule
  `VPN-client-no-IPv6-around` (lan -> wan IPv6 reject) in full mode.
- **Endpoint**: a name is resolved in a background thread (getaddrinfo can block), again when no
  handshake happened for 135 s, and at once when the WAN changes (wand's state file: active uplink
  or its address; or the default route), followed by a forced handshake (new NAT mapping).
  boringtun stops retrying after 90 s; wgd starts a new handshake every 5 s while there is no
  session and refreshes an idle session at 120 s, so the tunnel recovers by itself.
- **State** (status file `client`): `up` = session < 180 s and no initiation unanswered for 20 s.
- **Routes** carry rtm_protocol 83 and are converged against the kernel (dump, add/replace, then
  delete): a restart, a crash or a mode change leaves no stale route and no gap in the kill switch.
- Firewall: zone `vpnc` (wgc0): input drop, masquerade (the remote end sees the router's tunnel
  address), MSS clamping; forwarding lan -> vpnc (guest -> vpnc if chosen).
- Measured on the board (both ends in namespaces): LAN -> remote network 226-228 Mbit/s, wgd RSS 3.3 MB.
- Known limits: DNS from `[Interface] DNS` is recorded and shown, not used (routerd keeps answering
  the LAN with blocking and local names); IPv4 endpoints only (like the server's socket).

## Files

| Path | What |
|---|---|
| `/etc/rustino/wireguard.toml` | config (0644, public keys only); `wireguard.toml.example` |
| `/etc/rustino/wg.key` | the router's private key (0600 root), passed in as the credential `wg-key` |
| `/etc/rustino/wg-psk-NAME` | optional preshared keys (0600 root, made by `peer add --psk`) |
| `/etc/rustino/wgc.key`, `wgc.psk` | the VPN client's private / preshared key (0600 root; written by rweb apply or `wgd genkey --file`) |
| `/run/wgd/status.json` | status, as in `docs/status-files.md` |
| `wgd.service` | the systemd unit: CAP_NET_ADMIN only, `/dev/net/tun` only |

## Commands

```sh
wgd genkey | wgd pubkey | wgd genpsk        # like wg(8)
sudo wgd genkey --file /etc/rustino/wgc.key # the VPN client's key (0600); prints its public key
sudo wgd client-cleanup                     # remove the client's routes (kill switch included)
sudo wgd peer add phone --qr                # next free 10.44.0.N, prints the client config + QR
sudo wgd peer add laptop --lan-only --psk   # only the LAN through the VPN, with a preshared key
sudo wgd peer list
sudo wgd peer remove phone
sudo systemctl reload wgd                   # apply peer changes; other peers keep their sessions
wgd status          # or: wgd status --json
wgd --check-config /etc/rustino/wireguard.toml
```

The client's private key is printed once and is never stored on the router.

## Deploy (on the board, as root)

```sh
install -m 0755 wgd /usr/local/bin/
install -d -m 0755 /etc/rustino
umask 077; wgd genkey > /etc/rustino/wg.key; umask 022
install -m 0644 wireguard.toml.example /etc/rustino/wireguard.toml   # then set public_endpoint
install -m 0644 wgd.service /etc/systemd/system/
wgd --check-config /etc/rustino/wireguard.toml
systemctl daemon-reload && systemctl enable --now wgd
wgd peer add phone --qr && systemctl reload wgd
```

## Firewall (rfw): the vpn zone and the WAN port

Add this to `/etc/rustino/firewall.toml`, then `sudo rfw apply --confirm 60`:

```toml
[[zone]]
name = "vpn"                # WireGuard clients (wgd)
interfaces = ["wg0"]
subnets = ["10.44.0.0/24"]  # anti-spoofing
input = "accept"            # DNS, SSH and the web UI on the router, like the LAN
output = "accept"
forward = "reject"

[[forwarding]]
src = "vpn"
dest = "lan"

[[forwarding]]
src = "vpn"
dest = "wan"                # full-tunnel clients reach the internet through the router

[[rule]]
name = "Allow-WireGuard"
src = "wan"
proto = "udp"
dest_port = 51820
```

Checked with rfw's own `check`/`show`: this generates `input_vpn`/`forward_vpn` chains with anti-spoofing
for 10.44.0.0/24 and `udp dport 51820 accept` on the WAN. For a site-to-site peer whose own LAN
(say 192.168.50.0/24) talks through the tunnel, add that subnet to the zone's `subnets`, or the
anti-spoofing rule drops it. `input = "reject"` plus DNS/ICMP rules would be the stricter choice:
it treats VPN clients like guests.

## Limitations

- **Inbound needs a way in.** The router's WAN sits behind the server's NAT (the server shares its
  internet over USB with NetworkManager "shared" mode), so phones on the internet can't reach
  UDP 51820 unless:
  - the server forwards a port to the board (10.55.0.x:51820), and the server's own upstream
    forwards it to the server; or
  - the router connects **out** to a public hub as a peer with `endpoint` + `persistent_keepalive`
    (this works behind any NAT), and clients use the hub.
  VPN clients already on the server's network can reach the router directly.
- IPv4 transport only: the UDP socket binds 0.0.0.0. IPv6 inner traffic works if a peer's allowed
  IPs include IPv6, but the interface gets only an IPv4 address.
- Routes are installed for peers' allowed IPs outside 10.44.0.0/24, never `0.0.0.0/0`: that would
  take over the router's own default route.
- Speed: single-threaded, ChaCha20-Poly1305 on the A53 cores (ring uses NEON). Expect well above
  the 20 MHz Wi-Fi's ~75 Mbit/s, but it has not been measured on the board yet.
- Not validated on the board yet: TUN creation, rtnetlink setup and a real phone handshake are the
  first things to test.
