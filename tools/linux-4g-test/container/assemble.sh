#!/bin/sh
# Runs in the container, without a network. The order of steps and the image
# layout follow c1-linux/build.sh of NeoSymbian neohw at 0d163000a0cd
# (Apache-2.0), changed for the Pixel 3a, two variants and key-only access.
set -eu
variant=$1
name=$2
dtb=qcom/sdm670-google-sargo.dtb
root=/image

# Only the files in the lock. fetch.sh got them through the signed indexes. The
# packages of Nura themselves are signed by a build machine, with another key.
mkdir -p /repo/aarch64
cp /packages/*.pub /etc/apk/keys/
awk '!/^#/ { print $2 "  /packages/" $1 }' /lock > sums
sha256sum -c -s sums
while read -r _ file; do ln -s "$file" /repo/aarch64/; done < sums
cd /repo/aarch64
apk index -q --allow-untrusted --rewrite-arch aarch64 -o APKINDEX.tar.gz ./*.apk 2> /dev/null
cd /
echo /repo > /etc/apk/repositories
# No scripts: those of the kernel and the base expect a full installation.
add() {
	where=$1
	shift
	mkdir -p "$where/etc/apk"
	apk add -q --no-network --allow-untrusted --root "$where" --initdb --no-scripts --no-logfile \
		--arch aarch64 --repositories-file /etc/apk/repositories "$@"
}
apk add -q --no-network --allow-untrusted mkbootimg-osm0sis cpio dtc

mkdir -p $root/usr/lib $root/usr/bin $root/usr/sbin
for folder in lib bin sbin; do [ -e $root/$folder ] || ln -s usr/$folder $root/$folder; done
add /kernel linux-postmarketos-qcom-sdm670
modules=$(ls /kernel/usr/lib/modules)
from=/kernel/usr/lib/modules/$modules
to=$root/usr/lib/modules/$modules

applets="cat chmod cut date dmesg echo grep head hostname id ip kill ln ls mkdir mount printf ps reboot \
	rm sed seq sha256sum sleep touch tr true uname wc"
if [ "$variant" = backup ]; then
	add $root busybox busybox-binsh kmod dropbear
	applets="$applets blockdev"
	# USB networking and nothing else. No part of the modem, sound or Wi-Fi.
	mkdir -p "$to"
	cp "$from"/modules.builtin* "$from/modules.order" "$to/"
	for module in libcomposite usb_f_ecm u_ether; do
		file=$(cd "$from" && find . -name "$module.ko*")
		mkdir -p "$to/$(dirname "$file")"
		cp "$from/$file" "$to/$file"
	done
else
	add $root busybox busybox-binsh kmod dropbear eudev dbus polkit modemmanager qmi-utils qrtr rmtfs \
		tqftpserv 81voltd q6voiced alsa-utils alsa-ucm-conf-qcom-sdm670
	applets="$applets awk su tail"
	mkdir -p "$to"
	cp -a "$from/." "$to/"
	# Drivers for storage, and file systems.
	for folder in block md mtd nvme scsi target usb/storage; do rm -rf "$to/kernel/drivers/$folder"; done
	for folder in "$to"/kernel/fs/*; do [ "${folder##*/}" = configfs ] || rm -rf "$folder"; done
	if [ -e /firmware.apk ]; then
		add $root /firmware.apk
		rm -f $root/usr/lib/firmware/qcom/sdm670/sargo/venus.mbn.zst \
			$root/usr/lib/firmware/qcom/sdm670/sargo/a615_zap.mbn.zst
		mkdir -p $root/var/lib/rmtfs
		for pair in modemst1:modem_fs1 modemst2:modem_fs2 fsg:modem_fsg fsc:modem_fsc; do
			cp "/radio/${pair%%:*}.img" "$root/var/lib/rmtfs/${pair##*:}"
		done
	fi
fi
chroot $root /sbin/depmod "$modules"

# Only the programs that are used. tqftpserv, for one, brings a script that
# mounts a partition of the phone. check_image.py has the same list.
programs="busybox sh kmod depmod modprobe dropbear dropbearkey"
[ "$variant" = backup ] || programs="$programs udevadm udevd dbus-daemon ModemManager mmcli qmicli qrtr-lookup \
	rmtfs tqftpserv 81voltd q6voiced amixer"
for file in $root/usr/bin/* $root/usr/sbin/*; do
	case " $programs " in *" ${file##*/} "*) ;; *) rm "$file" ;; esac
done
rm -rf $root/usr/libexec $root/usr/lib/polkit-1/polkit-agent-helper-1 $root/usr/lib/pam.d $root/usr/lib/security \
	$root/usr/lib/girepository-1.0 $root/usr/lib/engines-3 $root/usr/lib/apk $root/lib/apk $root/etc/apk \
	$root/etc/terminfo $root/etc/network $root/etc/udhcpc $root/etc/logrotate.d $root/var/cache \
	$root/usr/share/udhcpc $root/usr/share/pam $root/usr/share/sounds $root/usr/share/icons $root/usr/share/doc \
	$root/usr/share/man $root/usr/share/ModemManager/fcc-unlock* $root/usr/lib/ModemManager/fcc-unlock*
if [ "$variant" = call ]; then
	# Ours take their place. Nothing starts a service but start-modem.
	rm $root/usr/share/dbus-1/system.d/org.freedesktop.ModemManager1.conf
	rm -r $root/usr/share/dbus-1/system-services
	rm -rf "$to/kernel/drivers/net/wireless" "$to/kernel/drivers/bluetooth"
fi
for applet in $applets; do
	[ -e "$root/bin/$applet" ] || ln -s /bin/busybox "$root/bin/$applet"
done

mkdir -p $root/proc $root/sys $root/dev $root/run $root/tmp $root/root/.ssh $root/var/lib $root/var/log \
	$root/etc/dropbear
cp -a /overlay/common/. $root/
cp -a "/overlay/$variant/." $root/
chown -R 0:0 $root/etc $root/init $root/usr/local
chmod 755 $root/init $root/usr/local/bin/*
cat > $root/etc/passwd <<END
root:x:0:0:root:/root:/bin/sh
caller:x:990:990:caller:/tmp:/bin/sh
messagebus:x:100:101:messagebus:/run/dbus:/sbin/nologin
polkitd:x:102:102:polkitd:/var/lib/polkit:/sbin/nologin
END
printf 'root:x:0:\ncaller:x:990:\nmessagebus:x:101:\npolkitd:x:102:\n' > $root/etc/group
printf 'root:*:0:::::\ncaller:*:0:::::\nmessagebus:*:0:::::\npolkitd:*:0:::::\n' > $root/etc/shadow
echo /bin/sh > $root/etc/shells
chmod 600 $root/etc/shadow

cp /key.pub $root/root/.ssh/authorized_keys
chmod 700 $root/root $root/root/.ssh
chmod 600 $root/root/.ssh/authorized_keys
# The same host key in all images, so that the Mac can check it from the start.
if [ ! -e /out/keys/host ]; then
	chroot $root /usr/bin/dropbearkey -t ed25519 -f /tmp/host > /dev/null 2>&1
	cp $root/tmp/host /out/keys/host
fi
rm -f $root/tmp/host
cp /out/keys/host $root/etc/dropbear/host
chmod 600 $root/etc/dropbear/host
chroot $root /usr/bin/dropbearkey -y -f /etc/dropbear/host | sed -n 's/^\(ssh-ed25519 [^ ]*\).*/littleos-test \1/p' \
	> /out/keys/known_hosts
rm $root/usr/bin/dropbearkey

cp "/kernel/boot/dtbs/$dtb" "/out/$name.dtb"
if [ "$variant" = call ]; then
	# Without its controller there is no storage at all, whatever a program does.
	fdtput -t s "/out/$name.dtb" /soc@0/mmc@7c4000 status disabled
fi
cp /kernel/boot/vmlinuz /out/vmlinuz
cat /out/vmlinuz "/out/$name.dtb" > /kernel-dtb
rm -rf "${root:?}"/dev/* "${root:?}"/tmp/*
find $root -exec touch -h -d @0 {} +
(cd $root && find . | LC_ALL=C sort | cpio -o -H newc --reproducible 2> /dev/null | gzip -n -6 > /initramfs)
mkbootimg-osm0sis --header_version 0 --pagesize 4096 --base 0 --kernel_offset 0x8000 \
	--ramdisk_offset 0x1000000 --tags_offset 0x100 --kernel /kernel-dtb --ramdisk /initramfs \
	--cmdline "loglevel=4 panic=10" -o "/out/$name.img"
