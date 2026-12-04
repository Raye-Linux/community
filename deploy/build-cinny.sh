#!/bin/sh
set -eu

if [ "$#" -lt 1 ] || [ "$#" -gt 2 ]; then
    echo "Usage: $0 NEW_OUTPUT_DIRECTORY [cinny-v4.12.8.tar.gz]" >&2
    exit 2
fi
deploy=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
output=$1
work=$(mktemp -d ./cinny-build.XXXXXXXX)
trap 'rm -rf -- "$work"' EXIT
trap 'exit 1' HUP INT TERM
archive=$work/cinny.tar.gz
if [ "$#" -eq 2 ]; then
    cp -- "$2" "$archive"
else
    curl --fail --silent --show-error --location \
        https://github.com/cinnyapp/cinny/releases/download/v4.12.8/cinny-v4.12.8.tar.gz \
        --output "$archive"
fi
printf '%s  %s\n' 70784a4d52b83183b30e79d5cf40cf8c7ce973bf4181cacfa361d8633bb619b5 "$archive" |
    sha256sum --check -
tar -xf "$archive" -C "$work"
test -f "$work/dist/index.html"
cp "$deploy"/matrix-web/* "$work/dist/"
cp "$deploy/../web/logo.png" "$work/dist/raye-logo.png"
python3 "$deploy/brand-cinny.py" "$work/dist"
mkdir -- "$output"
cp -a "$work/dist/." "$output/"
