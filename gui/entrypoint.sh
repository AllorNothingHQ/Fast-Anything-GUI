#!/bin/sh
# Start as root only to hand the data folder to PUID:PGID, then drop root.
set -eu
if [ "$(id -u)" = 0 ]; then
  mkdir -p /data
  chown -R "$PUID:$PGID" /data
  exec setpriv --reuid="$PUID" --regid="$PGID" --clear-groups "$0" "$@"
fi
exec "$@"
