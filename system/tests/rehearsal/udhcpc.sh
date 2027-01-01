#!/bin/sh
case "$1" in bound|renew) ip addr flush dev $interface; ip addr add $ip/24 dev $interface; ip route replace default via $router dev $interface;; esac
