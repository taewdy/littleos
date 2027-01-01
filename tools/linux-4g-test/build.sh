#!/bin/sh
# Builds the memory-only Linux images. It never talks to a phone.
#
#   build.sh fetch                          download the packages in packages.lock
#   build.sh backup                         out/backup.img
#   build.sh call RADIO_DIR FIRMWARE_APK    out/call.img, which holds the phone's identity
#   build.sh call-incomplete                out/call-incomplete.img, to test the build
set -eu
umask 077
here=$(cd "$(dirname "$0")" && pwd)
. "$here/versions.env"
out=$here/out
[ "$(uname -m)" = arm64 ] || [ "$(uname -m)" = aarch64 ] || { echo "This needs an arm64 computer" >&2; exit 1; }
git -C "$here" check-ignore -q "$out" || { echo "$out must be ignored by git" >&2; exit 1; }
mkdir -p "$out/packages"
chmod 700 "$out"

# The first argument is a network for the container.
container() {
	network=$1
	shift
	docker run --rm --network "$network" -e ALPINE="$ALPINE" -e NURA="$NURA" -e NURA_KEY="$NURA_KEY" \
		-v "$here/container:/container:ro" -v "$here/packages.lock:/lock:ro" "$@"
}

case ${1:-} in
fetch)
	container bridge -v "$out/packages:/packages" "$CONTAINER" sh /container/fetch.sh
	exit
	;;
backup) set -- backup backup ;;
call-incomplete) set -- call call-incomplete ;;
call)
	[ $# = 3 ] || { sed -n '4,7s/^# *//p' "$0" >&2; exit 1; }
	[ "$(basename "$3")" = "$FIRMWARE.apk" ] || { echo "Expected $FIRMWARE.apk" >&2; exit 1; }
	radio=$(cd "$2" && pwd)
	firmware=$(cd "$(dirname "$3")" && pwd)/$FIRMWARE.apk
	python3 -I "$here/check_package.py" "$firmware" "$FIRMWARE_CHECKSUM"
	(cd "$radio" && shasum -a 256 -c -s SHA256SUMS) || { echo "The radio copies have changed" >&2; exit 1; }
	set -- call call -v "$radio:/radio:ro" -v "$firmware:/firmware.apk:ro"
	;;
*)
	sed -n '4,7s/^# *//p' "$0" >&2
	exit 1
	;;
esac
variant=$1
name=$2
shift 2

# One key for these images only.
if [ ! -e "$out/keys/id" ]; then
	mkdir -p "$out/keys"
	ssh-keygen -q -t ed25519 -N '' -C littleos-4g-test -f "$out/keys/id"
fi
rm -f "$out/$name.img" "$out/$name.refused"
container none -v "$out/packages:/packages:ro" -v "$here/overlay:/overlay:ro" \
	-v "$out/keys/id.pub:/key.pub:ro" -v "$out:/out" "$@" \
	"$CONTAINER" sh /container/assemble.sh "$variant" "$name"
chmod 600 "$out/$name.img"
python3 -I "$here/check_image.py" "$variant" "$out/$name.img" || {
	mv "$out/$name.img" "$out/$name.refused"
	exit 1
}
{
	echo "container $CONTAINER"
	cat "$here/packages.lock"
	(cd "$out" && shasum -a 256 "$name.img" "$name.dtb" vmlinuz | awk '{ print $2, $1 }')
} > "$out/$name.versions"
echo "Versions and checksums: $out/$name.versions"
tail -n 3 "$out/$name.versions"
