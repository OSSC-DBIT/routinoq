pkill -f 'wpa_supplicant.*wlan2'; sleep .3; ip addr flush dev wlan2; ip link set wlan2 up
wpa_passphrase "$1" "$2" > /run/p.conf; wpa_supplicant -B -i wlan2 -c /run/p.conf > /dev/null
for i in $(seq 40); do iw dev wlan2 link | grep -q "^Connected" && break; sleep .5; done; iw dev wlan2 link | grep -E "SSID|freq"
busybox udhcpc -i wlan2 -n -q -t 8 -T 1 -s "$PWD/udhcpc.sh" 2>&1 | grep -E "lease of|No lease|no lease"
