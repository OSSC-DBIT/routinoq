. ./lib.sh; echo "== (after s4) newer programs, desktop and back"; [ -n "$(machinectl list --no-legend)" ] || ./lab on
timeout 40 ./lab phone <<< 'bash phone.sh "My Router" router-pass-1' > /dev/null
c() { r <<< 'sha256sum /etc/rustino/* /etc/routerd.toml | sha256sum; for u in rfw apd routerd wand rweb mdnsd wgd sqmd upnpd ddnsd; do systemctl is-enabled $u; done | sha256sum'; }
c0=$(c); o=$(ph 50 'sudo routinoq install --any-board'); has "$o" 'Everything is up to date' "the same release again: nothing to do"
r <<'X'
cp -r /var/lib/rustino/release/current/ /root/r2; cd /root/r2; echo v9 > VERSION; for f in rweb routerd rfw sqmd; do printf x >> $f; done; rm SHA256SUMS; sha256sum -- * > /tmp/s; mv /tmp/s SHA256SUMS
X
o=$(ph 75 'sudo bash /root/r2/routinoq install --any-board'); has "$o" '\(4 updated\)' "a newer one: the four programs that changed" 25; hasnt "$o" 'Name of the router' "  no question"; same "$c0" "$(c)" "  settings and start-up are the same"; router_ok "after the update"; has "$O" 'page=200' "  the page opens"
o=$(ph 20 'sudo routinoq undo' 'Restart now' n); has "$o" 'desktop mode is set' "undo"; ./lab cable none; r <<< sync; ./lab cut; ./lab on
o=$(online); has "$o" 'set to its desktop' "  status after the restart"; o=$(snap); for u in NetworkManager docker lightdm avahi-daemon; do has "$o" "^$u=active/enabled" "  $u runs"; done; hasnt "$o" '^(rfw|apd|routerd|wand|rweb)=active' "  nothing of the router runs"; has "$o" graphical.target "  the desktop starts"
has "$(r <<< 'for i in $(seq 20); do nmcli dev wifi connect "Home WiFi" password home-wifi-pass >/dev/null 2>&1 && break; sleep 1; done; curl -s -o /dev/null -m 9 -w "%{http_code}" https://github.com')" 200 "  online over the home Wi-Fi"
has "$(r <<< 'env -u SUDO_USER routinoq install --any-board < /dev/null')" 'set to its desktop now' "install on it says what to do"
r <<< 'switch-mode router < /dev/null' > /dev/null; r <<< sync; echo uno > /run/lab-cable; ./lab cut; ./lab on; sleep 5; router_ok "the router again"; has "$O" 'page=200' "  the page opens"; same "$c0" "$(c)" "  with the same settings"
endit
