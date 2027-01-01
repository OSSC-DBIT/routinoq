. ./lib.sh; prep; has "$(r <<< 'curl -s -o /dev/null -w "%{http_code}" https://github.com')" 200 "the stock board is online over the home Wi-Fi"
o=$(inst 70 'Which one' 5); has "$o" 'Run the same command again when the cable is ready' "choice 5 stops and keeps the answers" 30
plug 12 uno; o=$(again 60 1 'Which one' 1 'Start\?' y); has "$o" 'My Router"' "the second time it does not ask again" 20; hasnt "$o" 'Name of the router' "  no question about the name"
waitup; router_ok "on trial"; has "$O" 'page=000' "  the page comes with keep"
has "$(ph 9 'sudo routinoq install --any-board')" 'on trial right now' "install during the trial says what to do"
sleep 55; stock_ok "nobody kept it"; has "$O" "went back: nobody ran" "  and it says why"
endit
