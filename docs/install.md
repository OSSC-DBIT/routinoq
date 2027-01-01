# Install with one command

> New, and not yet tried on a board fresh from the shop: see [the end of this page](#how-far-this-is-tested).

Turns an Arduino UNO Q as it comes from the shop into the OSSC router. You type one command **on the board**, answer a few
questions, and confirm the new router once. About ten minutes.

```sh
curl -fsSL https://github.com/OSSC-DBIT/routinoq/releases/latest/download/install.sh | bash
```

Only have a look first, nothing is changed: the same with `| bash -s -- check` at the end.

## Before you start

1. **The board has finished Arduino's own first start**: a password for the user `arduino`, and Wi-Fi with internet.
2. **A terminal on the board**: its own desktop with a screen and a keyboard, or `ssh arduino@ADDRESS` (App Lab can switch
   ssh on; over ssh give the command after you have logged in).
3. **Internet from a cable.** The board has one Wi-Fi radio, and that becomes the network your devices join. So the internet
   has to come in another way:

   | | What you need |
   |---|---|
   | A Linux computer | a USB cable **that carries data**, from the board's USB-C port. The installer shows the one command for the computer |
   | A Mac | the same cable, and *Internet Sharing* in its settings |
   | Your present router | a USB-C hub with a power input (PD) and an Ethernet socket, and a network cable. The board has one USB-C port, which is its power too |

   Windows 11 can share its internet too, but nobody has tried it with this yet.

## What happens

```mermaid
flowchart TD
    A["the command"] --> B["looks at the board<br/>STOP lines say what to do first"]
    B --> C["asks: Wi-Fi name and password, country,<br/>guests?, VPN?, password for the router's page"]
    C --> D["waits for internet on the cable<br/>and shows how to get it"]
    D --> E["asks: Start?<br/>until here nothing is switched"]
    E --> F["the switch, about a minute<br/>the board opens its own Wi-Fi"]
    F --> G{"within 15 minutes, from a new login:<br/>sudo routinoq keep"}
    G -- yes --> H["a router, also after a restart"]
    G -- "no, or something failed,<br/>or the power went" --> I["the stock system again,<br/>nothing of the router starts"]
```

The Wi-Fi you may be connected over ends at the switch, so your window stops. That is normal; the board goes on by itself. Then:

1. join the new Wi-Fi with your computer,
2. `ssh arduino@10.42.0.1`
3. `sudo routinoq keep`

The new login is the proof that you can get in. Without it the board goes back to how it was, so a mistake cannot lock you out.

What stays on the board after a trial that was not kept, or when you stop before the switch: your answers (`/etc/rustino`,
`/etc/routerd.toml`), the programs and their units (none of them starts), the release in `/var/lib/rustino`, the time zone, new ssh host keys
if there were none, and the network over the USB cable if you chose a computer for the internet (adb works beside it).

It installs: the firewall, the Wi-Fi with an optional guest network, addresses and names (DHCP, DNS) with ad blocking, the
internet connection with a second one as a reserve, the admin page (`http://router.lan`) and the dashboard that opens when you
log in over ssh. Line sharing (SQM), UPnP and dynamic DNS are there but switched off. The desktop, App Lab and Docker do not
start while the board is a router; nothing of them is deleted.

## If it stops

It says what is wrong and what to do. Then run the same command again: your answers are kept.

| It says | Do this |
|---|---|
| curl: Failed to connect to release-assets.githubusercontent.com | some networks cannot reach one of GitHub's four addresses. Type the command again a few minutes later. Always the same? `echo '185.199.110.133 release-assets.githubusercontent.com' \| sudo tee -a /etc/hosts`, type it again, and take that line out of `/etc/hosts` afterwards |
| This has to run on the Arduino UNO Q itself | you typed it on your computer; log in to the board first |
| The board's clock is wrong | wait a minute after connecting the board, it has no battery; `sudo timedatectl set-ntp true` |
| There is no terminal to ask you anything on | `ssh -t arduino@ADDRESS '...'`, or log in first and then type the command |
| Arduino's own first start is not finished | leave it on for a few minutes, then `sudo reboot`. Do not make the file by hand: it says whether the microcontroller has its loader |
| arduino has no password | `passwd` |
| port 53, 67 or 80 is in use by ... | stop that program: `sudo systemctl disable --now NAME` |
| has the addresses the router uses for its own Wi-Fi | the computer on the cable hands out 10.42.0.x, NetworkManager's default. The command for that computer is shown |
| no network card yet | the cable only charges, or is not plugged in on both sides |
| is there but gets no address | the sharing is not switched on over there |
| It did not work, and the board is as it was before | it says which step; the details are in `/var/log/routinoq.log`. Please [report it](https://github.com/OSSC-DBIT/routinoq/issues) with that file |

## Afterwards

```sh
sudo routinoq status           # router, on trial or stock
sudo routinoq update           # the newest release; your settings stay
sudo switch-mode desktop       # the normal Arduino desktop again, after a restart ...
sudo switch-mode router        # ... and back
sudo deploy status             # every part of the router
```

If ssh was off, it is on from `keep` on: it is the way into the router.

What the installer leaves to you, because it needs something of yours or changes more than the router:

- **`sudo routinoq modules`**: two kernel parts are built on the board: 5 GHz right after the start, and line sharing (SQM).
  Without them the router uses 2.4 GHz as long as it may not use 5 GHz, and SQM cannot be switched on. Some minutes, about 300 MB.
- **`sudo deploy vpn`**, then `sudo deploy firewall-commit` from a new login, if you said no to the VPN.
- **`sudo deploy alerts`** and **`sudo deploy bot`**: messages and commands over Telegram or Discord; they need a bot token of yours.
- **`sudo deploy harden`**: restart by itself when it hangs, and other safety settings; it asks for each.
- **The LED matrix** (Tux and the logo) needs a sketch on the microcontroller: [setup guide](setup.md#7-optional-hardware-extras).

## How far this is tested

The first release is v0.1.0 (2027-01-01).

- **On Arduino's own system image** (20261109-806) in a virtual machine, with simulated Wi-Fi and a simulated USB cable: the whole way to a
  router and a restart, with a Linux computer and with a USB Ethernet adapter, with guests and the VPN; a trial nobody keeps, a power cut in
  the switch, in the trial and in `keep`, a step that fails, a cable without internet; an update, back to the desktop and to the router again.
- **Only with stand-ins for the router's programs**: a power cut at every single step.
- **Not at all**: a real board fresh from the shop, a real adapter, a Mac or Windows on the other end, the building itself in
  `routinoq modules` (its downloads and steps were tried; the two scripts that build are the ones used on the club's board).

Details: `results/2027-01-01-installer-rehearsal.txt`. If you are the first to try one of these, please tell us how it went.
