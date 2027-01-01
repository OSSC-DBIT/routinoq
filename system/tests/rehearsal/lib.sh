# (root, in the VM) helpers for the scenarios
export PATH=/usr/sbin:/usr/bin:/sbin:/bin LC_ALL=C; K=$PWD/key; P=0; F=0
S="ssh -i $K -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ServerAliveInterval=2 -o ServerAliveCountMax=2 -o ConnectTimeout=6"
ok() { P=$((P+1)); echo "ok    $1"; }; no() { F=$((F+1)); echo "FAIL  $1"; }
has() { if grep -qE -- "$2" <<< "$1"; then ok "$3"; else no "$3 [wanted: $2]"; tail -${4:-12} <<< "$1" | sed 's/^/      | /'; fi; }
hasnt() { if grep -qE -- "$2" <<< "$1"; then no "$3 [found: $(grep -E -m1 -- "$2" <<< "$1")]"; else ok "$3"; fi; }
same() { if [ "$1" = "$2" ]; then ok "$3"; else no "$3"; diff <(echo "$1") <(echo "$2") | head -12 | sed 's/^/      | /'; fi; }
r() { ./lab in 2>&1; }; w() { ./lab world 2>&1; }; p() { ./lab phone 2>&1; }
ip_() { r <<< "ip -4 -o a show wlan0 | grep -oE '192\.168\.50\.[0-9]+' | head -1"; }
snap() { r <<'X'
for u in NetworkManager docker containerd bluetooth ModemManager avahi-daemon arduino-app-cli lightdm udisks2 accounts-daemon ssh apd routerd wand rfw rweb mdnsd wgd; do echo "$u=$(systemctl is-active $u)/$(systemctl is-enabled $u 2>/dev/null)"; done | sed "s/activating/active/;s/not-found/disabled/"
systemctl get-default; nft list tables | grep rustino; iptables -S FORWARD | head -1; ls -la /etc/resolv.conf | cut -c1-10; ls /etc/profile.d/routinoq* /etc/systemd/system/routinoq* /etc/systemd/system/*.wants/routinoq* /run/NetworkManager/conf.d/90* /etc/NetworkManager/conf.d/90* /var/lib/rustino/setup/trial 2>/dev/null
X
}
online() { r <<'X'
for i in $(seq 40); do nmcli -t -f DEVICE,STATE dev | grep -qx wlan0:connected && curl -s -o /dev/null -m 5 https://github.com && echo ONLINE && break; sleep 1; done; /usr/local/sbin/routinoq status 2>/dev/null
for i in $(seq 40); do systemctl is-active -q docker && break; sleep 1; done; sleep 2
X
}
prep() { # prep [no-ssh]: a board whose owner has done Arduino's first start: password, home Wi-Fi, ssh on unless no-ssh
  ./lab new; ./lab on; [ -s $K ] || ssh-keygen -q -t ed25519 -N '' -f $K
  { echo "echo arduino:practice | chpasswd; touch /var/lib/arduino-unoq-config/bootloader_burned.flag; chown arduino:arduino /home/arduino; install -d -o arduino -g arduino -m 700 /home/arduino/.ssh; echo '$(cat $K.pub)' > /home/arduino/.ssh/authorized_keys; chown arduino /home/arduino/.ssh/authorized_keys"
    echo 'for i in $(seq 20); do nmcli dev wifi connect "Home WiFi" password home-wifi-pass >/dev/null 2>&1 && break; sleep 1; done'
    [ "$1" = no-ssh ] || echo 'ssh-keygen -A > /dev/null; systemctl enable --now ssh 2>/dev/null'; } | r; online > /dev/null; ip_ > /run/lab-ip; STOCK=$(snap); }
QA=('password for' practice "Name of the router" 'My Router' 'Its password' 'short' 'Its password' 'router-pass-1' 'same again' 'router-pass-1' 'Country' '' 'Country' in 'for guests' y 'guest Wi-Fi' '' 'Password for guests' guest-pass-1 'same again' guest-pass-1)
QB=('New admin' tooshort 'New admin' admin-pass-123 'Repeat' admin-pass-123)
ONE='curl -fsSL http://192.168.50.1:8000/install.sh | ROUTINOQ_URL=http://192.168.50.1:8000 bash -s -- --any-board'
inst() { ip netns exec world python3 drive.py $1 $S -tt arduino@$(cat /run/lab-ip) "$ONE" -- "${QA[@]}" 'VPN server' ${VPN:-n} "${QB[@]}" "${@:2}" 2>&1; }   # inst SECONDS PATTERN ANSWER ...
again() { ip netns exec world python3 drive.py $1 $S -tt arduino@$(cat /run/lab-ip) "sudo ROUTINOQ_TRIAL_MIN=$2 routinoq install --any-board" -- 'password for' practice 'Keep those' y "${@:3}" 2>&1; }
ph() { ip netns exec phone python3 drive.py $1 $S -tt arduino@10.42.0.1 "$2" -- 'password for' practice "${@:3}" 2>&1; }   # over the router's own Wi-Fi
waitup() { [ -n "$o" ] && grep -q 'Start?' <<< "$o" || { echo "      (the set-up did not get to Start?)"; tail -8 <<< "$o" | sed 's/^/      | /'; cat log/plug; }; r <<< 'for i in $(seq 90); do [ -e /var/lib/rustino/setup/trial/up ] && echo UP && break; [ -s /var/lib/rustino/setup/last ] && break; sleep 1; done; tail -5 /var/log/routinoq.log'; }
router_ok() { local o; o=$(p <<X
timeout 40 bash phone.sh "${2:-My Router}" ${3:-router-pass-1}; curl -s -m 5 -o /dev/null -w "page=%{http_code}\n" http://10.42.0.1/login; curl -s -m 8 -o /dev/null -w "net=%{http_code}\n" http://1.1.1.1
X
); has "$o" 'lease of 10.4[23]' "$1: a device joins and gets an address"; has "$o" 'net=30' "  and the internet"; O=$o; }
stock_ok() { local o; o=$(online); has "$o" ONLINE "$1: in the home Wi-Fi and online"; same "$STOCK" "$(snap)" "  services, firewall, start-up and files are as before"; O=$o; ip_ > /run/lab-ip; }
plug() { ( if [ $2 = uno ]; then for i in $(seq 600); do [ -e root/etc/udev/rules.d/90-usb-wan-hotplug.rules ] && break; sleep .2; done; sleep 4; else sleep $1; fi; ./lab cable $2 ) > log/plug 2>&1 & }   # the cable goes in while the set-up waits
endit() { echo "== $(basename $0): $P ok, $F failed"; exit $F; }
