# Network design

## Topology

The router gets its internet from an **upstream host** over the UNO Q's USB-C port (the board presents a USB
network device), or from a USB Ethernet adapter as a failover WAN. It serves Wi-Fi to clients.

```mermaid
flowchart LR
    NET((Internet)) --- SRV["Upstream host<br/>(club server, or a Mac with<br/>Internet Sharing)<br/>10.55.0.1"]
    SRV -- "USB-C cable<br/>usb0 = WAN<br/>10.55.0.2" --- R["OSSC Router<br/>(UNO Q)"]
    R -. "optional failover<br/>USB Ethernet (enx*)" .- NET
    R -- "Wi-Fi 'ossc router'<br/>wlan0 10.42.0.1/24" --- LAN["LAN devices<br/>phones, laptops"]
    R -- "Wi-Fi 'ossc router guest'<br/>wlan0g 10.43.0.1/24<br/>(isolated)" --- GUEST["guest devices"]
    R -- "WireGuard wg0<br/>10.44.0.1/24" --- VPN["remote VPN clients"]
```

| Network | Interface | Addresses | Notes |
|---|---|---|---|
| WAN (USB link) | `usb0` | DHCP from the host: `10.55.0.2` on the club server, `192.168.2.x` behind a Mac | the host NATs to the internet |
| WAN failover | `enx*` | DHCP | used when `usb0` probes fail |
| LAN | `wlan0` | `10.42.0.1/24`, DHCP pool `.100`-`.199`, IPv6 ULA `fd…::/64` | admin page at `http://router.lan/` |
| Guest | `wlan0g` | `10.43.0.1/24`, isolated | internet only: no LAN, no admin page |
| VPN server | `wg0` | `10.44.0.1/24`, UDP 51820 | phones with WireGuard configs |
| VPN client | `wgc0` | from the imported `.conf` | split or full tunnel |

### The upstream host (club server)

The server shares its connection to the board with a NetworkManager profile (`unoq-usb`, `ipv4.method shared`,
`10.55.0.1/24`). The profile matches the board **by MAC address** (`02:55:4E:4F:51:02`), so any USB port works; a
fixed DHCP lease gives the board `10.55.0.2`. Setup: `system/server/setup-server-for-router`.

## Firewall zones

```mermaid
flowchart LR
    LAN["lan<br/>wlan0"] -- "allow" --> WAN["wan<br/>usb0, enx*<br/>(masquerade)"]
    GUEST["guest<br/>wlan0g"] -- "allow" --> WAN
    VPN["vpn<br/>wg0"] -- "allow" --> LAN
    VPN -- "allow" --> WAN
    LAN -- "allow (full tunnel)" --> VPNC["vpnc<br/>wgc0<br/>(masquerade)"]
    GUEST -. "blocked" .-> LAN
    WAN -. "blocked unless<br/>port forward / DMZ / UPnP" .-> LAN
```

- **Input to the router**: the LAN zone accepts everything (DHCP, DNS, the admin page, SSH); guest only DHCP, DNS,
  ICMP and DHCPv6; WAN only what is opened: DHCP renewals, ping, IGMP/MLD and ICMPv6, SSH (`Allow-SSH-WAN`: the
  upstream host manages the board over the USB link), with the VPN, WireGuard (UDP 51820), and, with the dashboard,
  TCP 8088 from 10.55.0.1 only (`Allow-Dashboard-Server`; read-only, no names or addresses in it).
- **Device policies** run before the "established connection" accept, so blocking a device also cuts its running
  connections: access control (block/allow list), parental schedules and pause, IP & MAC binding.
- **Apply with rollback**: `rfw apply --confirm 120` loads a new ruleset and restores the old one after 120 s unless
  `rfw confirm` arrives (from the admin page's Confirm button or a new SSH session).

## A packet's path (LAN device to the internet)

```mermaid
sequenceDiagram
    participant P as Phone (10.42.0.120)
    participant R as Router
    participant H as Upstream host
    participant I as Internet
    P->>R: DHCP discover (routerd answers: IP, gateway, DNS 10.42.0.1)
    P->>R: DNS query example.com
    R->>R: blocklist / parental filter / cache
    R->>I: forward to AdGuard DNS (94.140.14.14), via the host
    I-->>R: answer
    R-->>P: answer (cached)
    P->>R: TCP to example.com
    R->>R: rfw forwards lan to wan, applies policies, masquerades to the usb0 address
    R->>R: sqmd: cake shaping on usb0 (upload) / ifb (download)
    R->>H: packet from 10.55.0.2
    H->>I: NAT again to the server's public address
```

## DNS

```mermaid
flowchart LR
    C[client] --> RD["routerd 10.42.0.1:53"]
    RD --> L{local name?<br/>router.lan, leases}
    L -- yes --> A1[answer]
    L -- no --> B{blocklist<br/>90k domains}
    B -- blocked --> NX[NXDOMAIN]
    B -- no --> F{device in a<br/>parental profile?}
    F -- "category / blocked site" --> NX
    F -- "SafeSearch domain" --> SS[forced SafeSearch address]
    F -- no --> CA{cache}
    CA -- hit --> A2[answer ~1 ms]
    CA -- miss --> UP["upstream: AdGuard DNS<br/>94.140.14.14 / 94.140.15.15"]
```

Devices with **Private DNS** (Android) or DNS-over-HTTPS in the browser bypass the router's DNS: blocking,
parental filters and `router.lan` do not apply to them until that is switched off.

## IPv6

- `wand` takes the WAN's IPv6 by SLAAC and asks for a delegated prefix (DHCPv6-PD).
- `routerd` announces a /64 to each LAN: the delegated prefix when there is one, otherwise a stable **ULA**
  (`fd4d:9e7e:a3ae::/48`), with RDNSS and stateless DHCPv6.
- With only a ULA, the router does **not** advertise itself as the default router (`default_router = "auto"`),
  because there is no IPv6 route to the internet; `"always"` plus rfw `masq6` gives NAT66 instead.

## VPN

```mermaid
flowchart LR
    subgraph server["VPN server (wg0)"]
        PH[phone with WireGuard app] -- "UDP 51820 via the WAN<br/>(needs a port forward upstream)" --> WG0[wgd wg0 10.44.0.1]
        WG0 --> LANS[LAN 10.42.0.0/24 + internet]
    end
    subgraph client["VPN client (wgc0)"]
        LANC[LAN device] --> M{mode}
        M -- split --> RS[only the remote subnets<br/>via wgc0]
        M -- full --> FT["all internet via wgc0<br/>(DSCP-marked, tos route)"]
        FT -- "tunnel down + kill switch" --> X[dropped, no leak]
    end
```

The board's kernel has no policy routing, so full-tunnel mode marks LAN-originated packets with a DSCP value in
rfw and routes only marked packets through the tunnel; the router's own traffic and port-forward replies keep the
WAN.

## QoS (SQM)

`sqmd` puts **cake** on the active WAN: on `usb0` for upload and on an `ifb` device for download (a redirect of
incoming traffic). Set the rates to about 90 % of the measured line: on the club line 79 / 216 Mbit/s (measured
86-90 down, 240 up). At home (6 Mbit/s up) it cut the ping during an upload from 313 ms to 40 ms.
