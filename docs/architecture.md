# Architecture

routinoq turns an Arduino UNO Q into a router by replacing the usual C/Python/Go router stack with a set of small
Rust daemons, each sandboxed by systemd and each owning one job. They share no memory and talk through three
mechanisms only: **config files** in `/etc/rustino/` (and `/etc/routerd.toml`), **JSON status files** in `/run/<daemon>/`,
and the **kernel** (netlink, nftables, nl80211).

## The board

```mermaid
flowchart LR
    subgraph UNOQ["Arduino UNO Q"]
        direction LR
        subgraph MPU["Qualcomm QRB2210 (Debian 13, Linux 7.2)"]
            D["Rust daemons<br/>rfw, routerd, apd, wand, wgd,<br/>rweb, sqmd, upnpd, mdnsd, ddnsd,<br/>alertd, botd, ledd, rdash"]
            R["arduino-router<br/>(MessagePack-RPC bridge)"]
        end
        subgraph MCU["STM32U585 (Zephyr)"]
            S["ossc_matrix sketch<br/>8x13 LED matrix"]
        end
        WIFI["Wi-Fi radio<br/>(ath10k, 5 / 2.4 GHz)"]
        USB["USB-C<br/>(network gadget)"]
    end
    D -- "unix socket" --> R
    R -- "UART /dev/ttyHS1" --> S
    D --- WIFI
    D --- USB
```

## Components

| Daemon | Replaces | Job | Talks to |
|---|---|---|---|
| `rfw` | iptables scripts, fw4 | nftables firewall: zones, NAT, port forwards, device policies, apply with rollback | kernel (nftables, sysctl) |
| `routerd` | dnsmasq, odhcpd | DHCPv4, DNS cache/forwarder, local names, ad blocking, per-device filtering, IPv6 RA/DHCPv6, static routes | kernel (sockets, rtnetlink), wand's status |
| `apd` | hostapd / NetworkManager AP | Wi-Fi access points (main + guest), channel choice, schedules; wpa_supplicant or native Rust AP | kernel (nl80211) |
| `wand` | NetworkManager, odhcp6c, timesyncd | WAN DHCP/static, failover, IPv6 SLAAC/PD, routes, resolv.conf, time sync | kernel (rtnetlink) |
| `wgd` | wireguard-tools | user-space WireGuard server (`wg0`) and client (`wgc0`) | kernel (TUN, rtnetlink) |
| `sqmd` | sqm-scripts | cake shaping on the active WAN (egress + ingress via ifb) | kernel (tc) |
| `upnpd` | miniupnpd | UPnP IGD, NAT-PMP, PCP for LAN devices | its own nftables table |
| `mdnsd` | avahi | `OSSC.local` and DNS-SD services | multicast sockets |
| `ddnsd` | ddns-scripts | publishes the public address to a DDNS provider | HTTPS |
| `rweb` | LuCI | admin page (unprivileged); queues changes | status files, queue directory |
| `rweb apply` | (LuCI apply) | root side: checks and applies queued changes | configs, systemd, rfw |
| `alertd`, `botd` | (none) | temperature alerts; Telegram/Discord bot | status files, HTTPS |
| `ledd` | (none) | LED brightness and night mode | arduino-router socket |
| `rdash` | (none) | read-only dashboard for the server's monitor (no names, no addresses) | status files, `/sys` counters |

```mermaid
flowchart TB
    subgraph root["root (systemd)"]
        RFW[rfw]
        ROUTERD[routerd]
        APD[apd]
        WAND[wand]
        WGD[wgd]
        SQMD[sqmd]
        APPLY["rweb apply<br/>(rweb-apply.path)"]
    end
    subgraph unpriv["dynamic users (no root)"]
        RWEB[rweb admin page]
        DIAG[rweb-diag]
        LOG[rweb-log]
        UPNPD[upnpd]
        MDNSD[mdnsd]
        DDNSD[ddnsd]
        ALERTD[alertd]
        BOTD[botd]
        LEDD[ledd]
        RDASH[rdash dashboard]
    end
    ST[("/run/*/status.json")]
    CFG[("/etc/rustino/*.toml<br/>/etc/routerd.toml")]
    Q[("/var/lib/private/rweb/pending")]

    ROUTERD & APD & WAND & WGD & SQMD & UPNPD & DDNSD & LEDD -- write --> ST
    RWEB & ALERTD & BOTD & RDASH -- read --> ST
    RWEB -- queue a change --> Q
    Q -- path unit wakes --> APPLY
    APPLY -- check, write, restart --> CFG
    CFG --> RFW & ROUTERD & APD & WAND & WGD
    RWEB -- socket --> DIAG
    RWEB -- socket --> LOG
```

## How a change from the admin page is applied

The admin page never has root. It writes a request file; a separate root service validates and applies it.
Firewall changes need a **Confirm** within 120 seconds or they roll back by themselves, so a bad rule cannot lock
the admin out.

```mermaid
sequenceDiagram
    actor Admin
    participant W as rweb (unprivileged)
    participant Q as pending/ queue
    participant A as rweb apply (root)
    participant D as daemon (e.g. rfw, routerd)
    Admin->>W: Save (form + CSRF token)
    W->>W: validate, refuse lock-outs
    W->>Q: write request (secrets only here, 0600)
    W-->>Admin: "Change queued"
    Q-->>A: rweb-apply.path triggers
    A->>A: edit the CURRENT config, run the daemon's check-config
    A->>D: install config, restart or reload
    alt firewall change
        A->>D: rfw apply --confirm 120
        Admin->>W: Confirm
        W->>Q: firewall-confirm
        Q-->>A: trigger
        A->>D: rfw confirm (otherwise rollback after 120 s)
    end
    A->>Q: delete request, write result (no secrets)
    W-->>Admin: result on the Changes page
```

## Boot order

```mermaid
flowchart LR
    K["kernel and modules<br/>ath.ko, kmods"] --> RFW["rfw<br/>firewall first"]
    RFW --> WAND[wand<br/>WAN up]
    RFW --> APD[apd<br/>Wi-Fi up ~17 s]
    APD --> ROUTERD[routerd<br/>DHCP/DNS]
    WAND --> SQMD[sqmd]
    WAND --> WGD[wgd]
    ROUTERD --> RWEB[rweb]
    AR[arduino-router] --> LEDD[ledd]
    WAND --> ALERTD[alertd / botd]
```

Measured: about 23 s from power to a running router (firmware 4.5 s, loader 1.4 s, kernel 3.7 s, userspace 13 s);
the Wi-Fi is up about 17 s after boot.

## Status files

Every daemon publishes its state as JSON in `/run/<daemon>/status.json` (contracts in
[`status-files.md`](status-files.md)). The admin page, the bots and the alerts only read these files, never the
daemons' internals, so each daemon can be restarted or replaced independently.

## Security model in one paragraph

Each daemon runs with the least privilege systemd can give it (`DynamicUser`, `ProtectSystem=strict`, no
capabilities unless needed); secrets are root-only files passed as systemd credentials and never logged; the web page
is unprivileged and reachable only from the LAN; every privileged change goes through `rweb apply`, which re-checks
it; firewall and WAN changes roll back unless confirmed. Details: [`OSSC-ROUTER.md` §7](OSSC-ROUTER.md).
