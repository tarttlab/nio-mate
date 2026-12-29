#!/bin/sh
# Run only on a trusted local build, without live credentials.
set -eu
tmp=$(mktemp -d)
pid=
cleanup() {
  if [ -n "$pid" ]; then kill "$pid" 2>/dev/null || true; wait "$pid" || true; fi
  rm -rf "$tmp"
}
trap cleanup EXIT
if tar -tf "$1" | grep -qx content.tar.gz; then
  tar -xOf "$1" content.tar.gz > "$tmp/content.tar.gz"
  gzip -dc "$tmp/content.tar.gz" > "$tmp/content.tar"
else
  tar -xOf "$1" content.tar > "$tmp/content.tar"
fi
tar -xf "$tmp/content.tar" -C "$tmp"
export NIO_DATA_DIR="$tmp/data" NIO_KEYS_DIR="$tmp/keys" NIO_WEB_DIR="$tmp/web"
export NIO_PORT=27861 NIO_WEB_PASSWORD=''
mkdir "$tmp/data" "$tmp/keys"
"$tmp/nio-mated" >"$tmp/daemon.log" 2>&1 &
pid=$!
sleep 1
kill -0 "$pid" || { cat "$tmp/daemon.log"; exit 1; }
for path in health '' react/modules.js react/modules.css; do
  curl -fsS --max-time 10 -o "$tmp/result" "http://127.0.0.1:$NIO_PORT/$path"
  case "$path" in
    health) head -c 160 "$tmp/result"; echo ;;
    '') cmp "$tmp/result" "$tmp/web/index.html" ;;
    *) cmp "$tmp/result" "$tmp/web/$path" ;;
  esac
done
