# /etc/profile.d/rtui.sh: the dashboard (rtui) opens when somebody logs in to the router over ssh; q gives the shell.
# Installed by `deploy terminal`, taken away by `deploy terminal-off`. Every login shell reads this file, and ssh is the
# only way into the board: nothing in here may end the shell, whatever goes wrong with the dashboard.
# Not opened for scp, sftp, rsync and remote commands, inside tmux or screen, and while the board is a desktop.
# Without it for once: ssh -t HOST bash     never for this user: touch ~/.no-rtui
case $- in
*i*)
  if [ -t 0 ] && [ -t 1 ] && [ -n "${SSH_TTY:-}" ] && [ -z "${RTUI_LOGIN:-}${TMUX:-}${STY:-}" ] && [ "${TERM:-dumb}" != dumb ] &&
    [ ! -e "$HOME/.no-rtui" ] && [ -x /usr/local/bin/rtui ] && ! systemctl is-active -q graphical.target 2>/dev/null; then
    export RTUI_LOGIN=1 # not again in a shell inside this one
    /usr/local/bin/rtui || echo "(the dashboard ended with an error; this is the normal shell)"
  fi
  ;;
esac
