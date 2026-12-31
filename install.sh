#!/usr/bin/env bash
# install.sh: routinoq (the OSSC Router) on an Arduino UNO Q, with one command typed ON THE BOARD:
#
#   curl -fsSL https://github.com/OSSC-DBIT/routinoq/releases/latest/download/install.sh | bash
#
# It downloads one release, checks it, and starts its set-up program (system/routinoq), which looks at the board first,
# asks its questions, and switches nothing until you say yes. Only look, change nothing:  ... | bash -s -- check
#
# The release job fills in the three values below, so this file and what it downloads always belong together.
set -euo pipefail

VERSION='@VERSION@'
SHA256='@SHA256@'      # of routinoq-aarch64.tar.gz
BUILT='@BUILT@'        # when it was made (unix seconds): a clock that is behind this one is wrong
REPO=https://github.com/OSSC-DBIT/routinoq

say() { printf '%s\n' "$*"; }
stop() { printf '\n%s\n' "$1" >&2; shift; if [ $# -gt 0 ]; then printf '  %s\n' "$@" >&2; fi; exit 1; }

# get URL FILE: every try asks DNS again (from some networks one of GitHub's addresses does not answer)
get() {
  local i
  for i in 1 2 3 4 5; do
    if curl -fsSL --connect-timeout 10 --max-time 600 -o "$2" "$1" && [ -s "$2" ]; then return 0; fi
    [ "$i" = 5 ] || { say "   that did not work, trying again ($i of 4)"; sleep 2; }
  done
  return 1
}

# everything is in here, and called on the last line: a download that broke off half way does nothing
main() {
  local board="" arg tmp url model
  for arg in "$@"; do if [ "$arg" = --any-board ]; then board=any; fi; done
  case "$VERSION" in *@*) stop "This is the source of install.sh, not a released one." "Use the command in the README: $REPO" ;; esac

  if [ "$(uname -s)" != Linux ] || [ "$(uname -m)" != aarch64 ]; then
    stop "This has to run on the Arduino UNO Q itself, not on this computer." \
      "Open a terminal on the board first:  ssh arduino@ADDRESS-OF-THE-BOARD" \
      "or the terminal of its own desktop, with a screen and a keyboard. Then type the same command there."
  fi
  model=$(cat /proc/device-tree/model 2>/dev/null | tr -d '\0') || model=nothing
  if [ "$board" != any ] && ! echo "$model" | grep -iE 'uno ?q' > /dev/null; then
    stop "This is not an Arduino UNO Q (it says: $model)." \
      "routinoq is made for that board only. Nothing was changed."
  fi
  if ! command -v curl > /dev/null || ! command -v tar > /dev/null; then
    stop "curl or tar is missing." "Install them first:  sudo apt install curl tar"
  fi
  # the questions are asked on the terminal: standard input is this script when it comes through a pipe
  if ! (: < /dev/tty) 2>/dev/null; then
    stop "There is no terminal to ask you anything on." \
      "Over ssh, log in first and then type the command, or use:  ssh -t arduino@ADDRESS 'the command'"
  fi
  if [ "$(id -u)" -ne 0 ] && ! command -v sudo > /dev/null; then stop "This needs root and there is no sudo." "Log in as root and run it again."; fi
  if [ "$(date +%s)" -lt "$BUILT" ]; then
    stop "The board's clock is wrong: it says $(date '+%d %B %Y, %H:%M')." \
      "It has no battery, so it gets the time from the internet, a minute or so after it is connected." \
      "Wait a little and run this again. If it stays wrong:  sudo timedatectl set-ntp true"
  fi

  tmp=$(mktemp -d /var/tmp/routinoq.XXXXXX)
  # shellcheck disable=SC2064
  trap "rm -rf '$tmp'" EXIT
  url=${ROUTINOQ_URL:-$REPO/releases/download/$VERSION}/routinoq-aarch64.tar.gz
  say "routinoq $VERSION: downloading"
  get "$url" "$tmp/r.tar.gz" || stop "The download did not work, five times." \
    "Is the board on the internet?  curl -I https://github.com" \
    "If that answers, wait a minute and run the same command again. Nothing was changed."
  echo "$SHA256  $tmp/r.tar.gz" | sha256sum -c --quiet > /dev/null 2>&1 || stop "What arrived is not what was released (the checksum is different)." \
    "Usually a page of the network itself (a login page, a filter) or a broken download. Run the same command again." "Nothing was changed."
  mkdir "$tmp/release"; tar -xzf "$tmp/r.tar.gz" -C "$tmp/release" --no-same-owner
  if [ $# = 0 ] || [ "$1" = --any-board ]; then set -- install "$@"; fi
  if [ "$(id -u)" -eq 0 ]; then
    bash "$tmp/release/routinoq" "$@" < /dev/tty
  else
    say "It needs root from here on: sudo may ask for the password of $(id -un)."
    sudo bash "$tmp/release/routinoq" "$@" < /dev/tty
  fi
}

main "$@"
