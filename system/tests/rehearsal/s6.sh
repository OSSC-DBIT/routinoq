. ./lib.sh; echo "== a USB Ethernet adapter"
prep; plug 14 adapter; o=$(inst 75 'Which one' 4 'Start\?' y); has "$o" 'internet through a cable: enx' "it finds the adapter" 20; waitup > log/w; router_ok "on trial"
o=$(ph 75 'sudo routinoq keep'); has "$o" 'is a router now' "keep"; hasnt "$o" 'did not work' "  every part worked"; r <<< sync; ./lab cut; ./lab on; sleep 5; router_ok "after a restart"; has "$O" 'page=200' "  the page opens"
endit
