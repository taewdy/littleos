# Used by both images. The USB part follows c1-linux/overlay/init of NeoSymbian
# neohw at 0d163000a0cd (Apache-2.0).
export PATH=/usr/local/bin:/usr/sbin:/usr/bin

# On the screen of the phone, if it shows anything, and in the log.
say() {
	echo "$*" > /dev/tty0
	echo "$*"
}

stop() {
	say "STOPPED: $*"
	say "Restarting in one minute"
	sleep 60
	reboot -f
}

start_system() {
	mount -t proc proc /proc
	mount -t sysfs sys /sys
	mount -t devtmpfs dev /dev
	mount -t tmpfs tmpfs /run
	mkdir -p /run/log /run/test
	exec < /dev/null > /run/log/init.log 2>&1
	hostname littleos-test
	(
		sleep 7200
		reboot -f
	) &
}

# Every storage device but the kernel's own memory disks.
storage() {
	for device in /sys/class/block/*; do
		case ${device##*/} in
		loop* | ram* | zram* | '*') ;;
		*) echo "${device##*/}" ;;
		esac
	done
}

start_usb() {
	mount -t configfs configfs /sys/kernel/config
	modprobe libcomposite
	modprobe usb_f_ecm
	for _ in $(seq 30); do
		port=$(ls /sys/class/udc)
		[ -z "$port" ] || break
		sleep 1
	done
	[ -n "$port" ] || stop "no USB port"
	gadget=/sys/kernel/config/usb_gadget/test
	mkdir -p $gadget/strings/0x409 $gadget/configs/c.1/strings/0x409 $gadget/functions/ecm.usb0
	echo 0x18d1 > $gadget/idVendor
	echo 0xd001 > $gadget/idProduct
	echo LittleOS > $gadget/strings/0x409/manufacturer
	echo "LittleOS 4G test" > $gadget/strings/0x409/product
	echo network > $gadget/configs/c.1/strings/0x409/configuration
	# phone.sh finds the Mac's side of the cable by the first address.
	echo 02:1d:05:00:00:02 > $gadget/functions/ecm.usb0/host_addr
	echo 02:1d:05:00:00:01 > $gadget/functions/ecm.usb0/dev_addr
	ln -s $gadget/functions/ecm.usb0 $gadget/configs/c.1/
	echo "$port" > $gadget/UDC
	ip link set usb0 up
	ip -6 addr add fe80::1d5/64 dev usb0
	ip addr add 172.16.42.1/24 dev usb0
	# Keys only, no forwarding, and only over the cable.
	dropbear -E -s -j -k -l usb0 -r /etc/dropbear/host -P /run/dropbear.pid
}
