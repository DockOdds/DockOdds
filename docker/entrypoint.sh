#!/bin/sh
set -eu
if [ "$(id -u)" = "0" ]; then
    chown -R 10001:10001 "${APP_DATA_DIR:-/data}" 2>/dev/null || true
    exec setpriv --reuid=10001 --regid=10001 --clear-groups /usr/local/bin/dockodds "$@"
fi
exec /usr/local/bin/dockodds "$@"
