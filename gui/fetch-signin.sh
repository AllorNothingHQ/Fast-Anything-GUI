#!/bin/sh
# Copy the shared sign-in module into gui/vendor. It lives in a private
# repository, so only people with access to it can build the web GUI.
set -eu
TAG=v2.2.0
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
url=https://github.com/AllorNothingHQ/aon-signin.git
if [ -n "${AON_SIGNIN_TOKEN:-}" ]; then
  git -c "http.extraheader=AUTHORIZATION: basic $(printf 'x-access-token:%s' "$AON_SIGNIN_TOKEN" | base64 | tr -d '\n')" \
    clone -q --depth 1 --branch "$TAG" "$url" "$tmp/signin"
else
  git clone -q --depth 1 --branch "$TAG" "$url" "$tmp/signin"
fi
rm -rf "$here/vendor/aon-signin"
mkdir -p "$here/vendor"
cp -r "$tmp/signin/rust" "$here/vendor/aon-signin"
echo "aon-signin $TAG copied to gui/vendor/aon-signin"
