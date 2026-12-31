# sqmd: smart queue management for the UNO Q router

The OpenWrt `sqm-scripts` equivalent. When the link is full, the queue that builds up sits in the
upstream server (or modem) and every packet waits behind it: pings and calls stall while a download
runs. sqmd shapes both directions a little below the link's real speed, so the queue builds here,
where **cake** keeps it short and shares the bandwidth fairly between LAN hosts and flows.

- **Uploads:** cake as the root qdisc of the active WAN interface (`usb0`, or the USB Ethernet
  adapter after a failover), at `upload_kbit`.
- **Downloads:** an `ingress` qdisc on the WAN with a filter that redirects every packet
  (`matchall`, or `u32 match u32 0 0` when the kernel has no cls_matchall) with `mirred egress
  redirect` to an **ifb** device (`ifb4wan`), whose root qdisc is cake at `download_kbit`
  (`ingress` mode, `wash`).
- **Fallback:** when the kernel refuses cake (no sch_cake), the same rates with **htb + fq_codel**
  (sqm-scripts' `simple.qos`: one htb class, fq_codel under it, its target adapted to slow rates).
  Without ifb or act_mirred, downloads are not shaped (uploads still are). Either is logged and
  reported in `/run/sqmd/status.json` (`mode`, `fallback_reason`, `ingress_note`).
- **Follows the WAN:** the active WAN is the interface of the main table's default route with the
  lowest metric (IPv4 first), among `wan_interfaces`. rtnetlink link/route events trigger a check
  (plus every 30 s); a change that has been stable for 1.5 s moves the shaping (removed from the
  old interface, the ifb reused). Losing the default route keeps the shaping where it is.
- **Self-healing:** every 5 s the qdiscs are dumped for the counters and checked; if sqmd's root or
  ingress qdisc disappeared (`tc qdisc del`, interface re-created), it is applied again (at most
  every 30 s).
- **Cleanup:** SIGTERM removes the qdiscs and deletes the ifb. After a crash or SIGKILL the next
  start removes the leftovers (only sqmd's own root qdisc, handle `5351:`, and only an ifb carrying
  sqmd's ifalias).

## Automatic rates (`auto = true`)

A fixed rate is right only as long as the line keeps its speed: too high and the queue is back in the
server, too low and the line is wasted (79 Mbit/s set on 2026-12-15, a line of 900 on 2026-12-31). With
`auto = true` sqmd follows the line (the idea of OpenWrt's cake-autorate; `src/auto.rs`, no code from it):

- **Measure:** it pings `auto_ping` through the WAN: every 250 ms each while the line is busy (over 20 % of a
  rate, or over 1 Mbit/s), else every 10 s. The extra delay is the round trip minus the usual one of that address, the median
  over the addresses and the better of their last two answers: one slow address or one late answer is nothing.
  Answers that arrive all at once, each less late than the one before, are a line that was stuck for a moment and
  lets go, not a queue.
- **Up:** the traffic fills 75 % of the rate and the extra delay is under 70 % of the limit: 16 % more per second,
  but only 2 % per second around the speed the line had when it was last full (0.5 % when the last two cuts agree).
- **Down:** the extra delay is over `auto_delay_ms`: at once to 90 % of what really got through (75 % or 50 %
  when the delay is 3 or 10 times the limit), then it waits until the old queue is gone before it cuts again. How fast
  that queue drains tells the speed of the line, which is where the climb slows down.
  The direction that is full (or was within 5 s) is cut, else the one in use the most.
- **Did it help?** If the delay does not go down within 5 seconds (more when it is long), the cuts are undone and the
  other direction is tried; if that does not help either, the delay is not ours (someone else fills the line) and the
  rates stay for a minute. An undo never goes back over a rate at which the queue got shorter. So an upload of 3 Mbit/s that fills a home line is found behind a limit of 216.
- **Quiet:** after 5 minutes with little traffic the rate drifts back to `download_kbit`/`upload_kbit`.
- **No answers** (line dead, or pings blocked) or no permission to ping: the rates stay, the status says so.
- The rate is changed inside the running qdisc (only the rate goes to the kernel): no packet is lost, the
  counters go on. Rates that were found are kept when somebody deletes the qdisc, and start again at
  `download_kbit`/`upload_kbit` after a WAN change, a changed config or a restart.
- Pings are unprivileged ICMP sockets (`net.ipv4.ping_group_range`, open on the board): no new capability,
  only `AF_INET` in the unit. Cuts are logged at most every 10 minutes (eMMC).
- **Not seen:** delay in the Wi-Fi. The pings measure the line, so `*_max_kbit` must stay at what the Wi-Fi
  carries (about 250 Mbit/s here).

## Why rtnetlink and not the `tc` binary

The requests are small and fixed: RTM_NEWQDISC (cake, htb, fq_codel, ingress), RTM_NEWTCLASS (one
htb class), RTM_NEWTFILTER (matchall/u32 + mirred), RTM_NEWLINK/DELLINK (the ifb) and
RTM_DELQDISC. Building them is ~250 lines (`src/tc.rs`) that are tested byte for byte on the Mac
against the uapi headers (`pkt_sched.h`, `pkt_cls.h`, `tc_act/tc_mirred.h`, `gen_stats.h`,
`rtnetlink.h`), the units the kernel uses (cake: bytes/s and µs; htb: bytes/s and psched ticks of
64 ns; fq_codel: µs), the nesting iproute2 uses, and real captures (netlink-packet-route's
`tc filter show` / `tc qdisc show` bytes). No process is spawned, errors come back as errno plus the
kernel's extended-ACK text (`Specified qdisc kind is unknown`), and the daemon has no unsafe code
(nl80211's socket). The board test then checks the decoded result with iproute2's `tc -d`.

## Files

| Path | What |
|---|---|
| `/etc/rustino/sqm.toml` | config (0644); `sqm.toml.example`, `enabled = false` |
| `/run/sqmd/status.json` | status, as in `docs/status-files.md` |
| `sqmd.service` | the systemd unit: DynamicUser, CAP_NET_ADMIN only |

## Config (`/etc/rustino/sqm.toml`)

| Key | Default | Meaning |
|---|---|---|
| `enabled` | `false` | the web page switches it on |
| `wan_interfaces` | `["usb0", "enx*"]` | interfaces that can be the WAN (`NAME*` = prefix) |
| `download_kbit` | `76500` | 90 % of the measured 85 Mbit/s; 0 = no download shaping |
| `upload_kbit` | `225000` | 90 % of the measured 250 Mbit/s; 0 = no upload shaping |
| `qdisc` | `"cake"` | or `"fq_codel"` (always htb + fq_codel) |
| `diffserv` | `"diffserv4"` | `besteffort` (piece_of_cake), `diffserv3`, `diffserv4` (layer_cake), `diffserv8`, `precedence` |
| `nat` | `true` | cake looks up the real LAN hosts through conntrack |
| `per_host_fairness` | `true` | dual-srchost (up) / dual-dsthost (down); `false` = triple-isolate |
| `wash` | `true` | clear DSCP on downloads after classifying |
| `ack_filter` | `"off"` | uploads only: `off`, `on`, `aggressive` |
| `linklayer` | `"ethernet"` | `ethernet` (overhead 38, mpu 84), `none` (raw), `atm`, `ptm` |
| `overhead`, `mpu` | per linklayer | bytes (-64..256 / 0..256); htb cannot use a negative overhead |
| `rtt_ms` | `100` | cake's rtt |
| `auto` | `false` | follow the line; the two rates above are then where it starts |
| `download_min_kbit`, `upload_min_kbit` | `1000`, or a quarter of the rate if that is less | never slower than this |
| `download_max_kbit`, `upload_max_kbit` | `250000`, or the rate if that is more | never faster than this |
| `auto_delay_ms` | `30` | the extra delay that is too much (5 to 500) |
| `auto_ping` | `["1.1.1.1", "9.9.9.9", "8.8.8.8"]` | whom to ping: 1 to 8 IPv4 addresses |
| `ifb` | `"ifb4wan"` | the download device (a fixed name: `enx` + 12 hex digits leaves no room for a prefix) |

Rates are validated (64 kbit/s to 10 Gbit/s or 0); unknown keys are errors. A reload with a bad
config is refused and the running one kept.

## Commands

```sh
sqmd --check-config /etc/rustino/sqm.toml
sqmd status            # or: sqmd status --json
sqmd probe             # sch_cake, sch_htb, fq_codel, ingress, ifb, act_mirred, matchall, u32, conntrack
sudo systemctl reload sqmd
tc -s qdisc show dev usb0; tc -s qdisc show dev ifb4wan; tc filter show dev usb0 ingress
```

`probe` reads /sys/module, modules.builtin and modules.dep (advisory only: the daemon decides from
the kernel's answer to the real request, and the kernel loads missing modules on demand).

## Deploy (on the board, as root) — proposed `deploy sqm` step

```sh
deploy_sqm() {
  need_root sqm; need_stage sqmd sqmd.service sqm.toml.example
  put_bin sqmd; put_unit sqmd.service
  put_conf sqm.toml.example "$ETC/sqm.toml"
  sqmd --check-config "$ETC/sqm.toml"
  sqmd probe
  restart_checked sqmd.service 'sqmd .* starting' 10
  systemctl enable sqmd.service
  say "sqmd installed (enabled = false until switched on): set enabled = true in $ETC/sqm.toml, then systemctl reload sqmd"
}
```

plus `sqm) deploy_sqm ;;`, `sqmd` in `deploy status` and in the `rollback` list.

## Web page (rweb)

- Read `/run/sqmd/status.json`: state, interface, mode (+ `fallback_reason`), both rates, and per
  direction `sent_bytes`, `drops`, `backlog_bytes` (counters restart on WAN change/reload).
- Write `enabled`, `download_kbit`, `upload_kbit`, `auto` and the four `*_min_kbit`/`*_max_kbit` in `/etc/rustino/sqm.toml`
  keeping the comments (toml_edit, as wgd does), run `sqmd --check-config`, then
  `systemctl reload sqmd` through rweb's root apply step.

## Limitations

- CPU: 250 Mbit/s of downloads through cake took 43 % of the four cores on the board, traffic generator
  included, in a network namespace (2026-12-31; htb at the same speed: 47 %). Not measured yet over the
  real USB link, NAT and Wi-Fi, which need CPU of their own.
- The automatic rates need more than 1 Mbit/s of traffic to notice anything: a line with less upload than that is
  not helped (set `upload_kbit` by hand there).
- A slow spell of the line that is not the router's doing (seconds of delay whatever is cut) can take the automatic rate down to the
  lowest one before the cuts are undone; it climbs back at 16 % per second (2026-12-31: a download of 71 Mbit/s went down to 2.7).
- The automatic rates do not see a full Wi-Fi, only a full line (cake's `autorate-ingress` is not used).
- htb in the fallback compensates overhead only as a positive per-packet size (no negative overhead).
- cake's `nat` needs conntrack in the kernel (it is there: rfw's masquerade uses it); without it
  cake would be refused and sqmd would fall back to htb + fq_codel.
