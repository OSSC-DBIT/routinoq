. ./lib.sh; echo "== ssh off, a VPN, at the board's own screen; and keep"
own() { python3 drive.py $1 machinectl -q shell arduino@board /bin/bash -c "$2" -- 'password for' practice "${@:3}" 2>&1; }
prep no-ssh; plug 16 uno; o=$(own 80 "$ONE" "${QA[@]:2}" 'VPN server' y "${QB[@]}" 'Which one' 1 'Start\?' y); has "$o" 'The router runs. Now' "set up at the board's own screen" 30
has "$(r <<< 'echo "ssh $(systemctl is-active ssh)/$(systemctl is-enabled ssh)"')" 'ssh active/disabled' "  ssh was off: it runs, for the trial only"
has "$(own 8 'sudo routinoq keep')" 'no device has joined' "keep there wants a device on the Wi-Fi first"
router_ok "on trial"
ip netns exec phone timeout 9 python3 drive.py 8 $S -tt arduino@10.42.0.1 'sudo routinoq keep' -- 'password for' practice > log/keep1 2>&1   # the window closes after 8 s
o=$(ph 75 'sudo routinoq keep'); has "$o" 'is a router now|kept already' "keep, closed half way, goes on from another login" 30; hasnt "$o" 'did not work' "  every part worked"; echo "$o" | grep -A3 "did not work"
echo "-- restart"; r <<< sync; ./lab cut; ./lab on; sleep 5
o=$(r <<< 'for u in rfw apd routerd wand rweb mdnsd wgd ssh NetworkManager docker lightdm; do echo "$u=$(systemctl is-active $u)/$(systemctl is-enabled $u)"; done; systemctl get-default; ls /var/lib/rustino/setup; systemctl --failed --no-legend; routinoq status'); for u in rfw apd routerd wand rweb mdnsd wgd ssh; do has "$o" "^$u=active/enabled" "  $u runs" 1; done; has "$o" 'NetworkManager=inactive/disabled' "  NetworkManager is off"; has "$o" '^router, version' "  status"
router_ok "after the restart"; has "$O" 'page=200' "  the router's page opens"
router_ok "a guest" "My Router guest" guest-pass-1; has "$(p <<< 'curl -s -m 4 -o /dev/null -w "%{http_code}" http://10.42.0.1/login; curl -s -m 4 -o /dev/null -w "%{http_code}" http://10.43.0.1/login')" 000000 "  and cannot open the router's page"
endit
