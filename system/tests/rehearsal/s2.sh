. ./lib.sh; echo "== the power goes: in the middle of the switch, then in the trial"
prep; ./lab cable none; plug 14 uno; ( for i in $(seq 400); do grep -q "== the Wi-Fi" root/var/log/routinoq.log 2>/dev/null && break; sleep .1; done; sleep 1; ./lab cut ) & c=$!
o=$(inst 75 'Which one' 1 'Start\?' y); wait $c; has "$(cat root/var/log/routinoq.log)" '== the Wi-Fi' "the cut came in the switch"; echo none > /run/lab-cable; ./lab on
stock_ok "cut in the switch"; has "$O" 'went back: the board was switched off' "  and it says why"
./lab cable uno; o=$(again 60 9 'Start\?' y); waitup > log/w; router_ok "on trial again"; r <<< sync; ./lab cut; echo none > /run/lab-cable; ./lab on
stock_ok "cut in the trial"; has "$O" 'went back: the board was switched off' "  and it says why"
endit
