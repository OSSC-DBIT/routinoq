# Rehearsal of the installer on Arduino's own system

Arduino's system image runs as a container in ONE Debian 13 virtual machine (1.5 GB, 2 processors are enough), with a simulated home Wi-Fi, a
phone, and a computer or an Ethernet adapter on a simulated USB cable. The installer is used over ssh and a terminal, like a person would.

In the VM: `sudo apt install --no-install-recommends systemd-container nftables iw hostapd dnsmasq-base busybox-static`, 15 GB free. Then in
one directory there: these files; `img/` with `disk-sdcard.img2` and `.img3` out of Arduino's image (`tar -xSf`); empty `low`, `lowhome`, `root`;
and in `/srv/lab` the release to try: `system/make-release v0.1.0-try1 DIR` (`install.sh`, `routinoq-aarch64.tar.gz`).

    sudo bash go.sh s1 s2 s3 s4 s5 s6 s7      # detached, about 15 minutes; results in log/, log/done at the end
    sudo ./lab end                            # takes the whole simulation away again

| | |
|---|---|
| s1 | "later", then a trial nobody keeps |
| s2 | the power goes in the switch, and in the trial |
| s3 | clash of addresses, a step that fails, no internet behind the cable |
| s4 | ssh was off, VPN, at the board's own screen, `keep` closed half way, a restart, a guest |
| s5 | (after s4) the same release, a newer one, `undo`, and the router again |
| s6 | a USB Ethernet adapter |
| s7 | the power goes in `keep`; `routinoq modules` without the compiling |

Not like a board: no microcontroller, no display (lightdm fails, which is the one FAIL in s5), the kernel is Debian's, and systemd in a container takes
up new devices only at a reload, so `lab` does one after every start.
