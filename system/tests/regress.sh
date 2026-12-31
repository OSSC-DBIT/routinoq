#!/bin/bash
# full board regression with the binaries in $1 (default ~/bin/rc3)
D=${1:-$HOME/bin/rc3}; ONLY=${2:-}; cd ~/bin/tests || exit 1
run() { local name=$1; shift; [ -n "$ONLY" ] && ! [[ " $ONLY " == *" $name "* ]] && return; local t0=$SECONDS
  timeout 900 bash "$@" > /tmp/suite-$name.log 2>&1; local rc=$?
  printf "%-16s rc=%-3s pass=%-3s fail=%-3s skip=%-3s %ss\n" "$name" "$rc" "$(grep -c ^PASS /tmp/suite-$name.log)" "$(grep -c ^FAIL /tmp/suite-$name.log)" "$(grep -c ^SKIP /tmp/suite-$name.log)" "$((SECONDS-t0))"; }
run rfw          rfw-netns-test.sh "$D/rfw"
run rfw-devices  rfw-devices-netns-test.sh "$D/rfw"
run wand         wand-netns-test.sh "$D/wand"
run router       router-netns-test.sh "$D"
run routerd-prof routerd-profiles-netns-test.sh "$D/routerd" "$D/netbench"
run rweb         rweb-netns-test.sh "$D/rweb"
run srv-access   server-access-netns-test.sh "$D/rweb" "$D/rfw" "$D/access-check"
run berserk      berserk-netns-test.sh "$D/rweb" "$D/rfw" "$D/routerd" "$D/netbench"
run wgd          wgd-netns-test.sh "$D/wgd" "$D/rfw" "$D/firewall.toml.example" "$D/firewall-vpn.toml" "$D/routerd" "$D/netbench"
run mdnsd        mdnsd-netns-test.sh "$D/mdnsd" "$D/netbench"
run ipv6         ipv6-netns-test.sh "$D"
run sqmd         sqmd-netns-test.sh "$D/sqmd" "$D/netbench"
run sqmd-auto    sqmd-auto-netns-test.sh "$D/sqmd"
run upnpd        upnpd-netns-test.sh "$D/upnpd" "$D/netbench"
run deployvpn    deploy-vpn-test.sh "$D/deploy" "$D"
run wgd-client   wgd-client-netns-test.sh "$D/wgd" "$D/rfw" "$D/firewall.toml.example" "$D/firewall-vpn.toml" "$D/firewall-vpnc.toml"
run ddnsd        ddnsd-netns-test.sh "$D/ddnsd"
run rdash        rdash-netns-test.sh "$D/rdash" "$D/rfw" "$D/firewall.toml.example" "$D/firewall-dashboard.toml"
run deploydash   deploy-dashboard-test.sh "$D/deploy" "$D"
run deployterm   deploy-terminal-test.sh "$D/deploy" "$D"
run powercut     deploy-powercut-test.sh "$D/deploy"
run switchmode   switch-mode-test.sh ~/bin/switch-mode
run debloatundo  debloat-undo-test.sh ~/bin/debloat
run backup       board-backup-test.sh ~/bin/board-backup
echo "leftovers: $(pgrep -u "$(id -u)" -f "bin/rc3/|unshare|netbench|dnsmasq" | grep -vc "^$$\$")"
cat /tmp/suite-*.log | grep -E "^(PASS|FAIL|SKIP)" | awk '{c[$1]++} END {printf "total: %d PASS, %d FAIL, %d SKIP\n", c["PASS"], c["FAIL"], c["SKIP"]}'
