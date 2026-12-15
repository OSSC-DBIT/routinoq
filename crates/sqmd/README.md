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
- Write `enabled`, `download_kbit`, `upload_kbit` (optionally `diffserv`) in `/etc/rustino/sqm.toml`
  keeping the comments (toml_edit, as wgd does), run `sqmd --check-config`, then
  `systemctl reload sqmd` through rweb's root apply step.

## Limitations

- Shaping the 480 Mbit/s USB link at 225 Mbit/s with cake costs CPU on the A53 (one core, softirq);
  not measured on the board yet. Upload shaping can be switched off with `upload_kbit = 0`.
- The rates are fixed; there is no autorate (cake's `autorate-ingress` is not used).
- htb in the fallback compensates overhead only as a positive per-packet size (no negative overhead).
- cake's `nat` needs conntrack in the kernel (it is there: rfw's masquerade uses it); without it
  cake would be refused and sqmd would fall back to htb + fq_codel.
