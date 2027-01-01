. ./lib.sh; echo "== the computer hands out the router's own addresses"
prep; echo 10.42.0 > /run/lab-net; plug 14 uno
o=$(inst 60 'Which one' 1); has "$o" 'has the addresses the router uses' "it sees the clash"; has "$o" 'ipv4.addresses 10.55.0.1/24' "  and gives the command"; hasnt "$o" 'Start\?' "  and does not go on"
echo "== a step that fails: the access point cannot start"
rm /run/lab-net; ./lab cable none; ./lab cable uno; sleep 5
r <<'X'
mv /usr/sbin/wpa_supplicant /usr/sbin/w.away; printf '#!/bin/sh\ncase "$*" in *-u*) exec /usr/sbin/w.away "$@";; esac\nexit 1\n' > /usr/sbin/wpa_supplicant; chmod 755 /usr/sbin/wpa_supplicant
X
o=$(again 50 9 'Start\?' y); has "$(r <<< 'for i in $(seq 110); do [ -s /var/lib/rustino/setup/last ] && break; sleep 1; done; cat /var/log/routinoq.log')" 'the Wi-Fi did not work' "it goes back at once"
r <<< 'mv -f /usr/sbin/w.away /usr/sbin/wpa_supplicant'; stock_ok "after the failed step"
echo "== no internet behind the cable: Ctrl-C, and again"
ip netns exec world nft add rule ip w post ip saddr 10.55.0.0/24 drop 2>/dev/null; ip netns exec world nft add chain ip w f '{ type filter hook forward priority 0; }'; ip netns exec world nft add rule ip w f ip saddr 10.55.0.0/24 drop
o=$(again 100 9 'Which one' 1 'has an address but no internet' '^C'); has "$o" 'is the other side online itself' "it says what is missing"; ip netns exec world nft delete chain ip w f
o=$(again 60 9 'Start\?' n); has "$o" 'Nothing was switched' "with internet it goes on; no at the end switches nothing"; stock_ok "nothing happened"
endit
