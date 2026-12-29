#!/bin/sh
set -eu
umask 077
install -d -o 10001 -g 10001 -m 700 "$NIO_DATA_DIR" "$NIO_KEYS_DIR"
exec setpriv --reuid=10001 --regid=10001 --clear-groups --no-new-privs /lzcapp/pkg/content/nio-mated
