#!/bin/sh
# Copies the radio partitions to a new folder: backup.sh FOLDER
set -eu
umask 077
here=$(cd "$(dirname "$0")" && pwd)
phone=${PHONE:-$here/phone.sh}
[ $# = 1 ] || { sed -n '2s/^# *//p' "$0" >&2; exit 1; }
[ ! -e "$1" ] || { echo "$1 exists. Give the name of a new folder." >&2; exit 1; }
mkdir -p "$1"
cd "$1"
if git rev-parse --git-dir > /dev/null 2>&1; then
	echo "This folder is inside a git repository. The copies hold the phone's identity." >&2
	exit 1
fi
for name in modemst1 modemst2 fsg fsc persist; do
	size=$("$phone" partition size "$name")
	"$phone" partition read "$name" > "$name.img"
	"$phone" partition read "$name" > "$name.second"
	[ "$(($(wc -c < "$name.img")))" = "$size" ] || { echo "FAILED: $name is not complete" >&2; exit 1; }
	cmp "$name.img" "$name.second" || { echo "FAILED: $name differs between two reads" >&2; exit 1; }
	there=$("$phone" partition sum "$name" | cut -d ' ' -f 1)
	here_sum=$(shasum -a 256 < "$name.img" | cut -d ' ' -f 1)
	[ "$here_sum" = "$there" ] || { echo "FAILED: $name differs from the phone" >&2; exit 1; }
	rm "$name.second"
	if [ -z "$(LC_ALL=C tr -d '\000\377' < "$name.img" | head -c 1)" ]; then
		echo "$name: $size bytes, same twice, EMPTY"
	else
		echo "$name: $size bytes, same twice"
	fi
done
shasum -a 256 ./*.img > SHA256SUMS
chmod 400 ./*.img SHA256SUMS
echo "Done. Keep this folder private and make a second copy of it."
