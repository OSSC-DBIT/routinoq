# upnpd: UPnP IGD + NAT-PMP + PCP for the UNO Q router

The OpenWrt `miniupnpd` equivalent: games, consoles, P2P and call apps on the LAN ask the router to
forward a port to them. **Off by default**, LAN only, always in secure mode.

- **UPnP IGD v1 (default) or v2:** SSDP discovery on 239.255.255.250:1900 (M-SEARCH answers after a
  random delay within MX, NOTIFY alive every 10 min and twice at start, byebye at stop), the
  description `http://10.42.0.1:5000/rootDesc.xml` (InternetGatewayDevice → WANDevice →
  WANConnectionDevice; Layer3Forwarding in v1), SCPDs generated from the same action tables the
  dispatcher uses, and SOAP control:
  WANIPConnection: AddPortMapping, AddAnyPortMapping (v2), DeletePortMapping,
  GetSpecificPortMappingEntry, GetGenericPortMappingEntry, GetExternalIPAddress, GetStatusInfo,
  GetConnectionTypeInfo, GetNATRSIPStatus; WANCommonInterfaceConfig: GetCommonLinkProperties,
  GetTotal{Bytes,Packets}{Sent,Received}; Layer3Forwarding: GetDefaultConnectionService.
  No GENA eventing: the state variables are declared `sendEvents="no"`, `eventSubURL` is empty,
  SUBSCRIBE gets 501.
- **NAT-PMP (RFC 6886)** and **PCP (RFC 6887: MAP, ANNOUNCE)** on the LAN address, UDP 5351:
  external address, map/refresh/delete (lifetime 0, internal port 0 = all of the client's), PCP
  nonces, PREFER_FAILURE, THIRD_PARTY refused, FILTER/unknown mandatory options UNSUPP_OPTION,
  short/long error lifetimes (30 s / 30 min); the external-address and ANNOUNCE announcements to
  224.0.0.1:5350 at start, on an address change and after a reload (10 times, 250 ms doubling).
- **LAN only, by construction:** every socket is bound to the configured interface
  (SO_BINDTODEVICE): SSDP on 0.0.0.0:1900 joined on that interface, HTTP and NAT-PMP/PCP on its
  address. Nothing arriving on the WAN or the guest network reaches them, whatever the firewall.
  Requests are answered only from on-link addresses of that interface that are not the router.

## Security (secure mode, always on)

- A client maps **only to itself**: UPnP NewInternalClient must be the requester (718 for IGD v1,
  606 for v2), PCP's client field must be the source address (ADDRESS_MISMATCH), THIRD_PARTY is
  NOT_AUTHORIZED, NAT-PMP has no other choice. Never to the router.
- External and internal ports only in `external_ports` / `internal_ports` (default 1024-65535);
  never an external port in `deny_external_ports` (22, 53, 67, 68, 80, 123, 443, 546, 547, 1900,
  5350, 5351, 5353, 51820 and the HTTP port) nor one the router listens on (0.0.0.0, :: or the WAN
  address, from /proc/self/net/{tcp,udp}[6]): a WAN DNAT would take that service over. If those
  tables cannot be read, every mapping is refused (fail closed).
- `max_mappings` (64) and `max_per_client` (16); leases clamped to `min_lease_s`..`max_lease_s`
  (120 s..1 h). IGD v1's "permanent" lease 0 becomes the maximum, so it expires like the rest.
- Rate limits: a token bucket per client (10/s, burst 40) over SSDP, HTTP connections and
  NAT-PMP/PCP datagrams, and one for the server (10x); at most 16 HTTP connections, 5 s each,
  headers ≤ 4 KiB, body ≤ 16 KiB, no chunked bodies.
- SOAP: the SOAPAction header is required and must match the body; the request must be XML
  (Content-Type) and the Host header the LAN address. A web page in a LAN browser can send neither
  without a CORS preflight, and DNS rebinding fails on the Host check: no CSRF port mappings.
- XML: a small strict reader (`src/xml.rs`): DOCTYPE is an error (so no entity definitions or
  expansion at all), only the five predefined entities and numeric references, depth ≤ 16,
  ≤ 256 elements, names ≤ 64 bytes, proper nesting; no XML crate.
- Descriptions: control and bidi characters removed, ≤ 64 characters, never put into nftables;
  JSON-escaped in the status file (rweb must HTML-escape them).

## The mappings in nftables: upnpd's own table

```
table ip rustino_upnp {
	map tcp_fwd {
		type inet_service : ipv4_addr . inet_service
		elements = { 8080 : 10.42.0.105 . 8080 }
	}
	map udp_fwd {
		type inet_service : ipv4_addr . inet_service
	}
	chain prerouting {
		type nat hook prerouting priority -90; policy accept;
		iifname "usb0" dnat ip to tcp dport map @tcp_fwd
		iifname "usb0" dnat ip to udp dport map @udp_fwd
	}
}
```

Every change rewrites this table in one `nft -f -` transaction (`table …; delete table …; table … {…}`),
so a refused update leaves the previous rules and the mapping is refused too (rolled back in
memory). rfw's tables (`inet rustino`, `ip rustino`) are never touched. Priority -90 runs after
rfw's own port forwards (dstnat = -100), which win on a clash. The interface follows the active WAN
(default route, rtnetlink events). Stop (or `enabled = false`) removes the table; a table left by a
crash is removed at the next start. `upnpd ruleset [WAN]` prints the empty table (for `nft -c -f -`);
the last applied one is in `/run/upnpd/upnp.nft`.

**Why the nft binary, not nf_tables netlink:** a ruleset over netlink is a batch of
NFT_MSG_NEWTABLE/NEWCHAIN/NEWSET/NEWSETELEM/NEWRULE whose rules are register-machine expression
lists (meta iifname + cmp, payload, lookup, nat with two registers); getting those byte-exact with
no kernel to test against is far riskier than text that nft parses and validates. rfw already does
the same; mappings change a few times an hour; the text is built only from typed values
(Ipv4Addr, u16, a validated interface name); no shell is involved (stdin of `/usr/sbin/nft -f -`).

## rfw integration (needed for mappings to work; rfw is not changed here)

The DNAT happens in upnpd's table; rfw's forward chain must then **accept DNATed connections from
the WAN to the LAN**. rfw generates exactly that rule today only when a `[[redirect]]` exists. It
needs a switch that emits it without one (config alone cannot express `ct status`):

Proposed `firewall.toml` key:

```toml
[upnp]
enabled = true    # accept connections upnpd DNATs from wan to lan (table ip rustino_upnp)
```

Generated line, in `chain forward_wan` before the zone's forwardings and the final reject (the same
place and form as the port-forward rule in `crates/rfw/tests/golden/port_forwards.nft`; emit it once
when both exist):

```
		ct status dnat jump accept_to_lan comment "rfw: upnpd mappings from wan to lan"
```

(In `crates/rfw/src/ruleset.rs`, where `dests` is collected from `cfg.redirects` for the zone's
forward chain: add `"lan"` for the `wan` zone when `[upnp] enabled`.) The fw4 equivalent is
`ct status dnat accept`; `jump accept_to_lan` keeps it to the LAN interface.

LAN input: nothing to add while the lan zone's input policy is `accept` (UDP 1900 incl. the
239.255.255.250 multicast, UDP 5351, TCP 5000). If it ever becomes `reject`:

```toml
[[rule]]
name = "Allow-UPnP-LAN"
src = "lan"
proto = "udp"
dest_port = [1900, 5351]

[[rule]]
name = "Allow-UPnP-HTTP-LAN"
src = "lan"
proto = "tcp"
dest_port = 5000
```

The guest zone (input reject) stays closed to upnpd, as intended; output (the announcements to
224.0.0.1:5350 and SSDP multicast) is accepted by the lan zone's output policy.

## Files

| Path | What |
|---|---|
| `/etc/rustino/upnp.toml` | config (0644); `upnp.toml.example`, `enabled = false` |
| `/run/upnpd/status.json` | status and mappings, as in `docs/status-files.md` |
| `/run/upnpd/upnp.nft` | the last table loaded (debugging) |
| `upnpd.service` | the systemd unit: DynamicUser, CAP_NET_ADMIN only (for nft) |

## Config (`/etc/rustino/upnp.toml`)

| Key | Default | |
|---|---|---|
| `enabled` | `false` | |
| `interfaces` | `["wlan0"]` | LAN interfaces served (a WAN interface is refused) |
| `wan_interfaces` | `["usb0", "enx*"]` | where the active WAN is looked for |
| `http_port` | `5000` | ≥ 1024 |
| `igd_version` | `1` | 1 or 2 |
| `upnp`, `natpmp`, `pcp` | `true` | protocols |
| `external_ip` | `""` | reported instead of the WAN address |
| `max_mappings`, `max_per_client` | `64`, `16` | |
| `min_lease_s`, `max_lease_s` | `120`, `3600` | |
| `external_ports`, `internal_ports` | `"1024-65535"` | |
| `deny_external_ports` | see above | the HTTP port is always added |
| `rate_limit_per_s`, `rate_limit_burst` | `10`, `40` | per client |
| `notify_interval_s` | `600` | SSDP alive interval (max-age 1800) |
| `friendly_name` | `"OSSC Router"` | |
| `uuid_seed` | `""` | default /etc/machine-id: stable device UUIDs |

## Commands

```sh
upnpd --check-config /etc/rustino/upnp.toml
upnpd status          # or: upnpd status --json
upnpd ruleset usb0 | sudo nft -c -f -
sudo systemctl reload upnpd      # starts over: mappings dropped, clients renew them
sudo nft list table ip rustino_upnp
```

## Deploy (on the board, as root) — proposed `deploy upnp` step

```sh
deploy_upnp() {
  need_root upnp; need_stage upnpd upnpd.service upnp.toml.example
  command -v nft >/dev/null || die "nft is missing"
  put_bin upnpd; put_unit upnpd.service
  put_conf upnp.toml.example "$ETC/upnp.toml"
  upnpd --check-config "$ETC/upnp.toml"
  upnpd ruleset usb0 | nft -c -f - || die "nft refuses upnpd's table"
  restart_checked upnpd.service 'upnpd .* starting' 10
  systemctl enable upnpd.service
  say "upnpd installed (enabled = false). Before enabling: rfw needs [upnp] enabled = true (see crates/upnpd/README.md)"
}
```

plus `upnp) deploy_upnp ;;`, `upnpd` in `deploy status` and the `rollback` list.

## Web page (rweb)

- Read `/run/upnpd/status.json`: state, WAN, external address, the mapping table (protocol,
  external port, LAN address:port, description **HTML-escaped**, source, expires_in), counters,
  `firewall`.
- Write `enabled` (optionally `igd_version`, `natpmp`, `pcp`) in `/etc/rustino/upnp.toml`
  (toml_edit, keeping comments), `upnpd --check-config`, then `systemctl reload upnpd`; turning it
  on should also make sure rfw has `[upnp] enabled = true`.

## Limitations

- **Private WAN:** the router's WAN (10.55.0.x) sits behind the server's NAT. Mappings make LAN
  devices reachable from the server's network; from the internet only if the server forwards the
  same ports to the router. Clients see a private external address (some warn about double NAT);
  set `external_ip` only if the server really forwards.
- IPv4 only (no IPv6 pinholes / WANIPv6FirewallControl, no PCP for IPv6 clients).
- No GENA eventing, no NewRemoteHost filtering (726 RemoteHostOnlySupportsWildcard), no hairpin NAT
  (LAN clients connecting to the external address).
- Mappings are not persisted (leases expire; clients renew); a reload drops them.
