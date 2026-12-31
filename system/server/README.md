# Server (Precision 7820 "tower", Ubuntu 24.04) side of the USB-C link to the OSSC router

- Access from the Mac: `system/server/tower 'CMD'` (as the login user) and `system/server/tower --sudo 'CMD'` (root).
  Login and sudo use the password in `sudo.txt` (repo root, mode 0600, git-ignored) through `askpass-sudotxt`
  (SSH_ASKPASS for ssh; stdin for `sudo -S`). The value is never printed or stored elsewhere. The ssh alias `tower`
  goes through cloudflared (`~/.ssh/config`).
- NetworkManager profile `unoq-usb` (made 2026-12-13): ipv4.method shared, 10.55.0.1/24, interface `enx02554e4f5102`
  (the board's USB gadget presents host MAC 02:55:4e:4f:51:02, so the profile finds it by that; the name was `usb0` on 2026-12-30), IPv6 off, autoconnect.
- `setup-server-for-router` (run 2026-12-14): a fixed lease for the board, **10.55.0.2**
  (`/etc/NetworkManager/dnsmasq-shared.d/90-ossc-router.conf`). Undo: delete that file.
- Firewall: ufw is active (deny incoming, deny routed) and Docker's FORWARD policy is DROP (68 containers). NM's
  shared mode (firewall-backend=iptables) inserts its own `nm-sh-*` INPUT/FORWARD/NAT rules when `unoq-usb` comes
  up, which lets DHCP/DNS from the board and its forwarded traffic through without ufw changes. **Verified
  2026-12-14 08:02** (board on a rear USB 3.0 port, USB-A to C cable): lease 10.55.0.2, internet from the board.
- The board's USB function is ECM (`/etc/rustino/usb-wan.conf` FUNC=ecm), which both macOS and Linux (cdc_ether)
  drive, so it can move between the Mac and the server without changes.
- Reaching the board through the server once it is plugged in there: `ssh -J tower arduino@10.55.0.2`.
- The router's dashboard on this server's monitor: copy `router-screen` here and run `./router-screen install` as the
  desktop user (no root; it only writes to that user's home, `remove` undoes it). The window then opens and closes by
  itself as the router is plugged in and out. It is a terminal window with `rtui`; needs `deploy terminal` on the board, and
  `rtui-x86_64` and `router-screen.png` in `~/bin` there. It logs in once with your login and leaves a key on the board that
  can only fetch the numbers (one line in `~/.ssh/authorized_keys`, ending in `router-screen`; `remove` does not take that line
  away). The web page instead: `install --web` (needs `deploy dashboard`).
- A full backup of the board on this server's big disk: `backup-to-server`, run here with the board plugged in. It is on the
  board too, so nothing else is needed: `ssh arduino@10.55.0.2 cat bin/backup-to-server > b.sh && bash b.sh`. It creates the
  folder (asks for the administrator password), makes a backup if there is none, copies it, goes on after an interruption,
  and opens it with the passphrase as a proof. Run the same line again after any problem.

sudo.txt also holds `telegram_bot=` (the @OSSCRTBot token, 2026-12-14): used only through pipes (never printed); on the
board it lives in /etc/rustino/telegram.token (root 0600), installed by `deploy alerts`.
