# Admin page guide

Open **http://router.lan/** (or `http://10.42.0.1/`) from a device on the main Wi-Fi "ossc router" and log in with
the admin password. The page is not reachable from the guest network or from the WAN. It works on phones (bottom
tab bar, "More" for everything else), tablets and desktops, in light or dark mode, and without JavaScript.

```mermaid
flowchart LR
    subgraph Router
        O[Overview]
        D[Devices]
        S[Statistics]
    end
    subgraph Network
        W[Wi-Fi]
        WS[Wi-Fi schedule]
        N[Network]
        AR[Address reservation]
        SR[Static routes]
        FW[Firewall]
        DNS[DNS blocking]
        SQM[SQM]
        UP[UPnP]
        V[VPN]
        DD[Dynamic DNS]
    end
    subgraph Security
        AC[Access control]
        PC[Parental controls]
        IM["IP and MAC binding"]
        DMZ[DMZ]
    end
    subgraph System
        SY[System]
        T[Time]
        L[System log]
        AD[Administration]
        LED[LED matrix]
        DG[Diagnostics]
        B[Backup]
        CH[Changes]
        TG[Telegram access]
    end
```

## How saving works

Every **Save** queues a change; the router applies it within a few seconds. You stay on the page: it says "Applying the
change", then what happened, and shows the new state by itself (the **Changes** page keeps the history). Changes to the
firewall show a bar with the time left at the bottom of every page: **press Confirm within two minutes**, otherwise the
router rolls the change back by itself (so a mistake cannot lock you out). The page also refuses changes that would lock out the
device you are using (blocking yourself, binding your IP to another MAC, an allow list without you).

## Pages

| Page | What you can do |
|---|---|
| **Overview** | internet status, CPU temperature, clients, live traffic |
| **Devices** | every device (name, IP, MAC, signal); the three dots: details, let it reach the server, **Block / Unblock** |
| **Statistics** | traffic per device: last 10 minutes, 24 hours, 30 days |
| **Wi-Fi** | network names and passwords, guest network on/off, **2.4 / 5 GHz switch**, channel |
| **Wi-Fi schedule** | switch the guest network or all Wi-Fi off at set times; **guest Wi-Fi for N hours** |
| **Network** | LAN addresses, DHCP pool, the routing table |
| **Address reservation** | always give a device the same IP |
| **Static routes** | routes to networks behind a LAN device (add the network to the lan zone's subnets too) |
| **Firewall** | port forwards, zones, Confirm / apply again |
| **DNS blocking** | ad and tracker blocking (90k domains, weekly refresh), allow/deny lists |
| **SQM** | traffic shaping: on/off and the line's download/upload rates (set about 90 % of a speed test) |
| **UPnP** | let games and apps open ports automatically (off by default) |
| **VPN** | WireGuard server peers (QR codes) and the **VPN client**: import a provider's `.conf`, split or full tunnel, kill switch |
| **Dynamic DNS** | DuckDNS, Cloudflare, No-IP/dyndns2 or a custom URL; Update now |
| **Access control** | block list (keep listed devices out) or allow list (only listed devices) |
| **Parental controls** | profiles of devices with allowed times per weekday, **Pause / Resume**, daily limits, website categories, blocked sites, **SafeSearch** |
| **IP & MAC binding** | pin an IP to a device so nothing else can use it; import current devices |
| **DMZ** | send all unsolicited WAN traffic (TCP/UDP) to one device (the router's own ports stay) |
| **System** | temperature, uptime, reboot, **scheduled reboot** |
| **Time** | time zone (schedules use local time) and time servers |
| **System log** | recent log lines per service and priority |
| **Administration** | change the admin password (the current one is required), session timeout |
| **LED matrix** | brightness and **night mode** for the OSSC logo on the board |
| **Diagnostics** | Check internet, ping, traceroute, DNS lookup, run from the router itself |
| **Backup** | download all settings (optionally with secrets, password-protected); restore, checked first |
| **Changes** | the result of every queued change |
| **Telegram access** | allow or remove Telegram chats for the bot; choose the alert chat |

## Parental controls: an example

```mermaid
flowchart TD
    P["Profile 'kids'<br/>devices: 2 phones"] --> S{time now}
    S -- "inside Mon-Fri 07:00-21:00" --> OK[internet allowed]
    S -- "outside" --> BLK[no internet<br/>router and LAN still reachable]
    OK --> PZ{paused?}
    PZ -- yes --> BLK
    PZ -- no --> DNS{website}
    DNS -- "adult / gambling / social category<br/>or a blocked site" --> NO[blocked by DNS]
    DNS -- "Google / Bing / YouTube" --> SAFE[SafeSearch forced]
    DNS -- other --> YES[loads]
```

Set the **time zone** first (System > Time): schedules use the router's local time. Content filtering works through
the router's DNS, so it does not reach a phone whose Private DNS is set to an outside provider.

## Tips

- Phones use a random MAC per network; block or reserve the MAC shown in **Devices** for "ossc router".
- After a change of Wi-Fi settings the access point restarts: devices reconnect within a few seconds.
- Lost the admin password? On the board: `sudo rweb passwd`.
