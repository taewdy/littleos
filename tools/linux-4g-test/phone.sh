#!/bin/sh
# Runs a command on the phone, over the USB cable only: phone.sh COMMAND...
set -eu
[ $# -gt 0 ] || { sed -n '2s/^# *//p' "$0" >&2; exit 1; }
keys=$(cd "$(dirname "$0")" && pwd)/out/keys
address=${PHONE_ADDRESS:-}
if [ -z "$address" ]; then
	port=$(ifconfig | awk '/^[a-z]/ { sub(":.*", ""); port = $0 } $1 == "ether" && $2 == "02:1d:05:00:00:02" { print port; exit }')
	[ -n "$port" ] || { echo "The phone is not there. Wait a minute, then check the cable." >&2; exit 1; }
	address=fe80::1d5%$port
fi
exec ssh -F /dev/null -p "${PHONE_PORT:-22}" -i "$keys/id" -o IdentitiesOnly=yes -o BatchMode=yes -o ConnectTimeout=10 \
	-o StrictHostKeyChecking=yes -o UserKnownHostsFile="$keys/known_hosts" -o HostKeyAlias=littleos-test \
	-o UpdateHostKeys=no "root@$address" "export PATH=/usr/local/bin:/usr/sbin:/usr/bin; $*"
