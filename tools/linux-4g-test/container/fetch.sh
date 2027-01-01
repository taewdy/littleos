#!/bin/sh
# Runs in the container, with the network. Downloads to /packages what is in the
# lock and not there yet. With names as arguments it downloads those and all
# they need, in the newest version, to make a new lock.
set -eu
printf '%s\n' "$ALPINE/main" "$ALPINE/community" "$NURA" > /etc/apk/repositories
# The key has to come from the mirror itself, so it is trusted by its checksum.
cd /tmp
apk update -q --allow-untrusted
apk fetch -q --allow-untrusted postmarketos-keys
mkdir keys
tar xzf postmarketos-keys-*.apk -C keys 2> /dev/null
key=$(find keys -name build.postmarketos.org.rsa.pub | head -n 1)
echo "$NURA_KEY  $key" | sha256sum -c -s
cp "$key" /etc/apk/keys/
cp "$key" /packages/
apk update -q
if [ $# -gt 0 ]; then
	apk fetch -q --recursive -o /packages "$@"
	exit
fi
awk '!/^#/ { print $1 }' /lock | while read -r file; do
	[ -e "/packages/$file" ] || echo "$file" | sed 's/-\([^-]*-r[0-9]*\)\.apk$/=\1/'
done > wanted
xargs -r apk fetch -q -o /packages < wanted
awk '!/^#/ { print $2 "  /packages/" $1 }' /lock | sha256sum -c -s
echo "All packages are there and match the lock"
