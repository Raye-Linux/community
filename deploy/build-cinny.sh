#!/bin/sh
set -eu

if [ "$#" -lt 1 ] || [ "$#" -gt 2 ]; then
    echo "Usage: $0 NEW_OUTPUT_DIRECTORY [CINNY_GIT_CHECKOUT]" >&2
    exit 2
fi
deploy=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
output=$1
work=$(mktemp -d ./cinny-build.XXXXXXXX)
trap 'rm -rf -- "$work"' EXIT
trap 'exit 1' HUP INT TERM
source=${2:-$work/upstream}
commit=1e6412ed5b639607a8c7485f7d0b447f073fa09c
if [ "$#" -eq 1 ]; then
    git clone --depth 1 --branch v4.12.8 https://github.com/cinnyapp/cinny.git "$source"
fi
test "$(git -C "$source" rev-parse 'v4.12.8^{commit}')" = "$commit"
mkdir "$work/source"
git -C "$source" archive --output "$(realpath "$work")/source.tar" "$commit"
tar -xf "$work/source.tar" -C "$work/source"
(
    cd "$work/source"
    git init -q
    git apply --check "$deploy/cinny-raye.patch"
    git apply "$deploy/cinny-raye.patch"
    sed -i "s@base: '/',@base: '/cinny/',@" build.config.ts
    cp "$deploy/../web/logo.png" public/raye-logo.png
    HUSKY=0 npm ci --cache "$PWD/.npm-cache"
    npm run build
    cp "$deploy"/matrix-web/* dist/
    cp public/raye-logo.png dist/
    python3 "$deploy/brand-cinny.py" dist
)
mkdir -- "$output"
cp -a "$work/source/dist/." "$output/"
