# Testing

Three layers, from fast to real.

```mermaid
flowchart LR
    U["Unit tests<br/>cargo test --workspace<br/>~990 tests, host, seconds"] --> N["Namespace suites<br/>system/tests/*.sh<br/>~650 checks, the board's real kernel"]
    N --> L["Live tests<br/>real phone + admin page<br/>(results/)"]
    CI["GitHub Actions<br/>clippy + unit tests<br/>every push and PR"] -.-> U
```

## Unit tests

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

They cover config parsing (old configs must keep loading), rule generation (checked against golden rulesets in
`crates/rfw/tests/golden/`), protocol encoders and parsers (DHCP, DNS, RA, WireGuard, 802.11 handshakes, UPnP,
DDNS providers), the admin page's routes (valid input, invalid input, missing CSRF token, no session) and the root
apply path (with an injected fake system).

## Namespace suites (on the board)

Each suite builds throwaway user + network + mount + PID namespaces with veth pairs, fake upstreams and fake clients,
runs the real binaries on the board's real kernel, and checks behaviour from the outside. They need no root and
never touch the router's own network.

```mermaid
flowchart LR
    subgraph ns["test namespaces (unprivileged)"]
        UP["fake upstream<br/>DHCP, DNS, IPv6 RA/PD,<br/>a fake internet"] --- RT["router namespace<br/>rfw, routerd, wand, wgd, ..."]
        RT --- LC["LAN client"]
        RT --- GC["guest client"]
    end
```

```sh
bash system/tests/regress.sh ~/bin/stage            # all suites
bash system/tests/regress.sh ~/bin/stage "rfw ipv6" # some
```

| Suite | Checks | What |
|---|---|---|
| rfw | 20 | zones, NAT, forwards, rollback |
| rfw-devices | 60 | access control, parental schedules, IP-MAC binding, DMZ |
| wand | 30 | WAN DHCP, failover, a jammed line told from a dead one, clock files |
| router | 26 | the whole router: DHCP, DNS, guest isolation |
| routerd-profiles | 32 | per-device DNS filtering, SafeSearch |
| rweb | 69 | admin page and the root apply path |
| wgd | 39 | WireGuard server, firewall zone |
| wgd-client | 81 | VPN client: split, full tunnel, kill switch, re-resolution |
| mdnsd | 39 | mDNS / DNS-SD |
| ipv6 | 55 | RA, DHCPv6-PD, ULA fallback, NAT66 |
| sqmd | 43 | cake shaping, ifb |
| upnpd | 70 | UPnP IGD, NAT-PMP, PCP |
| deploy-vpn | 59 | the deploy tool's VPN steps on a fake root |
| deploy-dashboard | 35 | the deploy tool's dashboard steps on a fake root; switching it off closes its port and nothing brings it back |
| deploy-terminal | 34 | `deploy terminal` and then logins through a real sshd: the dashboard opens, and nothing (scp, commands, a broken program) is in anybody's way |
| router-screen | 56 | on a desktop Linux, not through `regress.sh`: `router-screen-test.sh ROUTER-SCREEN RTUI`; the server's window, as a terminal and as a web page, and what its key cannot do |
| deploy-powercut | 30 | a power cut at every step of `deploy web` and `deploy rollback`: no empty file, no lost `.prev` |
| switch-mode | 23 | router to desktop and back with the board's real units; a cut at every step |
| debloat-undo | 25 | the desktop's packages come back; refused if apt would remove, upgrade or touch how the board boots; the old start-up files are put back, with a cut at every step |
| deploy-blocklists | 11 | not through `regress.sh`: `deploy-blocklists-test.sh DEPLOY`; downloads that break off, never arrive or arrive empty, a list that moved to its mirror |
| routinoq | 51 | not through `regress.sh`: `routinoq-test.sh DIR` (DIR: `install.sh` and the files of a release); the installer with stand-ins for the programs, a power cut at every step of the switch and of `keep` |
| rehearsal | 96 | the installer on Arduino's own system in a virtual machine, seven scenarios, about 15 minutes: [how](../system/tests/rehearsal/README.md) |
| board-backup | 19 | the encrypted backup: what comes out is what was there; damage, a wrong passphrase and a cut are noticed |
| backup-to-server | 14 | on any Linux with user namespaces, not through `regress.sh`: `backup-to-server-test.sh SCRIPT BOARD-BACKUP`; broken connections, damage, no disk, no rights |
| ddnsd | 40 | DDNS against a fake provider |

Run long suites detached (`setsid nohup ...`) when working over a tunnel. Results of each run are kept in
`results/`.

## Live tests

Done with a real phone on the router: address reservation, block/unblock, parental schedule, pause and content filter,
SafeSearch, IP & MAC binding, guest isolation, guest time limit, Wi-Fi schedules, the native Rust access point,
static routes, DMZ, scheduled reboot. See `results/2026-12-15-live-phone-tests.txt`.
