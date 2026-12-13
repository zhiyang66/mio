#!/bin/sh
set -e

export PATH="/usr/sbin:/sbin:/usr/bin:/bin:$PATH"

case "${1:-configure}" in
  configure)
    SETCAP=""
    for cand in /usr/sbin/setcap /sbin/setcap /usr/bin/setcap; do
      if [ -x "$cand" ]; then
        SETCAP="$cand"
        break
      fi
    done
    if [ -z "$SETCAP" ]; then
      SETCAP="$(command -v setcap 2>/dev/null || true)"
    fi

    # Restore TUN capability automatically on package upgrade when the user has
    # previously authorized TUN (indicated by Mio's marker or polkit rule).
    if [ -n "$SETCAP" ] && [ -f /usr/bin/mihomo ] && { [ -f /etc/mio-tun-authorized ] || [ -f /etc/polkit-1/rules.d/49-mihomo-tun-resolved.rules ]; }; then
      "$SETCAP" cap_net_admin,cap_net_bind_service=+ep /usr/bin/mihomo 2>/dev/null || true
    fi

    if command -v update-desktop-database >/dev/null 2>&1; then
      update-desktop-database /usr/share/applications 2>/dev/null || true
    fi
    if command -v gtk-update-icon-cache >/dev/null 2>&1; then
      gtk-update-icon-cache -f /usr/share/icons/hicolor 2>/dev/null || true
    fi
    ;;
esac

exit 0
