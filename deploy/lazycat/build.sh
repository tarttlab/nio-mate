#!/bin/sh
# Run from a clean Git checkout on Debian 13 amd64.
set -eu
cd "$(dirname "$0")/../.."
test "$(uname -sm)" = 'Linux x86_64'
command -v lzc-cli >/dev/null
npm ci --no-audit --no-fund
npm run typecheck
npm test
CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 \
  CARGO_PROFILE_RELEASE_OPT_LEVEL=1 cargo build --locked --release -p nio-mated
out=deploy/lazycat/dist
mkdir -p "$out"
stage=$(mktemp -d "$out/stage.XXXXXX")
trap 'rm -rf "$stage"' EXIT
cp -R apps/web "$stage/web"
node_modules/.bin/esbuild src/modules.tsx --jsx=automatic --bundle --minify --splitting \
  --format=esm --target=es2022 --loader:.png=file --loader:.webp=file --outdir="$stage/web/react"
cp LICENSE NOTICE deploy/lazycat/start.sh target/release/nio-mated "$stage/"
git archive --format=tar.gz HEAD > "$stage/source.tar.gz"
cp src-tauri/icons/icon.png "$out/"
rm -rf "$out/content"
chmod 755 "$stage"
mv "$stage" "$out/content"
(cd deploy/lazycat && lzc-cli project build -o dist/nio-mate-tarttlab-2.7.2-amd64.lpk)
python3 deploy/lazycat/verify.py "$out/nio-mate-tarttlab-2.7.2-amd64.lpk"
