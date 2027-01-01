. ./lib.sh; echo "== the power goes in keep"
prep; ./lab cable none; plug 14 uno; o=$(inst 75 'Which one' 1 'Start\?' y); waitup > log/w; router_ok "on trial"
( for i in $(seq 300); do [ -e root/var/lib/rustino/setup/todo ] && break; sleep .05; done; sleep 2; r <<< sync; ./lab cut ) & c=$!
o=$(ph 30 'sudo routinoq keep'); wait $c; hasnt "$o" 'is a router now' "the cut came in keep"; cat root/var/lib/rustino/setup/todo | tr '\n' ' '; echo; ./lab on; sleep 5; router_ok "after the restart"
o=$(ph 75 'sudo routinoq status; sudo routinoq keep'); has "$o" 'still to be put in place' "status says that parts are missing"; has "$o" 'is a router now' "keep goes on"; hasnt "$o" 'did not work' "  every part worked"; router_ok "then"; has "$O" 'page=200' "  the page opens"
echo "== modules, without the compiling (stand-ins for the two scripts that build)"
r <<'X' > log/modules
mkdir -p /root/b; printf '#!/bin/sh\n[ "$1" = -r ] && echo 7.2.11-arduino1+ || exec /usr/bin/uname "$@"\n' > /root/b/uname; printf '#!/bin/sh\n' > /root/b/gcc-14; cp /root/b/gcc-14 /root/b/make; chmod 755 /root/b/*
cp -r /var/lib/rustino/release/current/ /root/r3
printf '#!/bin/bash\necho "ath-userhints $1 as $(id -un): $(ls $ATH_BUILD/src | wc -l) sources, $(ls $ATH_BUILD/*.deb | sed s,.*/,,)"\n' > /root/r3/ath-userhints; printf '#!/bin/bash\necho "kmods $1 as $(id -un): $(ls $KMODS/src | tr "\\n" " ")"\n' > /root/r3/kmods; chmod 755 /root/r3/*
dpkg-query -W 'linux-image-7*'; ls /var/lib/apt/lists | wc -l
echo y | PATH=/root/b:$PATH SUDO_USER=arduino bash /root/r3/routinoq modules; echo "exit $?"
X
cat log/modules; m=$(cat log/modules); has "$m" '^ath-userhints build as arduino: 17 sources, linux-headers' "headers and source are fetched, building is not done as root"; has "$m" '^kmods install as root' "  installing is"; has "$m" '^exit 0' "  it ends well"
endit
