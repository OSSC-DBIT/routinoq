# Troubleshooting

Real problems met while running the router, and their fixes.

```mermaid
flowchart TD
    Q{What do you see?}
    Q -- "LED: infinity animation<br/>for more than a minute" --> L1["Linux is not up<br/>see: The board does not boot"]
    Q -- "LED: Tux standing in the middle,<br/>Wi-Fi works, no internet" --> L2["Uplink problem<br/>see: Power but no internet"]
    Q -- "Wi-Fi missing" --> L3["apd, see: Wi-Fi does not appear"]
    Q -- "Admin page does not open" --> L4["see: Admin page"]
    Q -- "One phone has no internet" --> L5["see: One device"]
```

The LED matrix tells you where the board is: the **infinity animation** plays until Linux has started and released
the MCU; **Tux running across** means the router services are still starting; **Tux standing in the middle** (with now and then an animation) means they are running (dark at night if night mode is on).

## The board has power but no internet

Check the **Diagnostics** page (Check internet) from a phone on the Wi-Fi. If the router has a default route but
cannot reach its gateway, the USB link is the problem.

1. **Cable and port.** Many USB-A to USB-C cables carry no data, or are too weak: on the host, `journalctl -k`
   shows nothing at all (charge-only cable) or `device not accepting address, error -71` (bad signal). Use a short
   data cable, preferably USB-C to USB-C, or a powered hub.
2. **The host.** On a Linux host the board appears as `enx02554e4f5102` (or `usb0`) with `10.55.0.1/24`
   (`nmcli device`). The `unoq-usb` profile matches by MAC, so any working port is fine.
3. **A Mac with Internet Sharing** can stall the link (both sides keep running, nothing passes): unplug and replug,
   or move the board to a Linux host.

## The board does not boot (infinity animation forever)

Something stops Linux early. Get the logs without a console:

```mermaid
sequenceDiagram
    actor You
    participant B as Board
    participant H as Host (qdl)
    You->>B: unplug, then short JCTL GND and USB_BOOT (rightmost pins, by the Qualcomm chip)
    You->>B: plug USB while shorted (LED shows a USB symbol)
    B-->>H: appears as Qualcomm 05c6:9008 (EDL)
    H->>B: qdl --storage emmc prog_firehose_ddr.elf read rootfs rootfs.img
    H->>H: debugfs reads /var/log/journal and fixes files, then e2fsck
    You->>B: re-enter EDL (qdl resets the board after each run)
    H->>B: qdl ... write rootfs rootfs.img
    You->>B: unplug, replug WITHOUT the short
```

- `prog_firehose_ddr.elf` comes from Arduino's image (`arduino-flasher-cli download unoq`), in `flash/`.
- `qdl` (Linaro) and `e2fsprogs` are in Homebrew and Debian.
- If nothing can be saved, `arduino-flasher-cli flash unoq` reinstalls Debian; then redeploy from this repository.

**Known cause, fixed:** the board has no RTC, so its clock starts in the past and jumps forward when the time is
synced. A calendar timer (the scheduled reboot) then fired again a few seconds into every boot: a reboot loop. The
reboot service now refuses to run in the first 15 minutes after boot.

## Wi-Fi does not appear

- `journalctl -u apd -n 50`: look for `AP up on ch ...` or an error. `sudo deploy apd` restarts it.
- A Wi-Fi schedule or the guest time limit may have switched a network off (Wi-Fi schedule page).
- The 5 GHz band needs the rebuilt `ath.ko` (`system/ath-userhints status`), otherwise it starts on 2.4 GHz.

## Admin page

- Only from the main Wi-Fi: `http://10.42.0.1/` (not from the guest network or the WAN).
- `router.lan` does not resolve: the device uses Private DNS / DNS-over-HTTPS; use the IP or switch that off.
- `systemctl status rweb`: a failed start after an update usually means the new `deploy` was not installed first.

## One device has no internet

- Blocked? Devices page, Access control, Parental controls (outside its time or paused), IP & MAC binding.
- Android may keep a "no internet" mark after an outage: toggle Wi-Fi off and on.

## A firewall change locked me out

Do nothing for two minutes: unless it was confirmed, the old ruleset comes back by itself. From the USB host,
SSH to the board always stays allowed (`Allow-SSH-WAN`).

## Useful commands on the board

```sh
deploy status                      # what is installed and running
systemctl --failed                 # anything broken
journalctl -u <unit> -n 50         # a daemon's log
rfw status                         # firewall rules with packet counters
sudo deploy rollback <name>        # previous binary and unit of one daemon
```
