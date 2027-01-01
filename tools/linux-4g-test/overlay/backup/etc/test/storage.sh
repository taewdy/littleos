# Keeps all storage read-only. A disk that is read-only makes all its partitions
# read-only, also those that the kernel finds later (bdev_read_only in
# include/linux/blkdev.h, Linux 7.2.3). So disks come first.

# Fails if something was writable until now.
lock_storage() {
	late=0
	for device in $(storage); do
		read -r locked < "/sys/class/block/$device/ro" || continue
		[ "$locked" = 1 ] && continue
		late=1
		blockdev --setro "/dev/$device"
		say "$device is now read-only"
	done
	return $late
}

lock_all_storage() {
	for _ in $(seq 30); do
		[ -e /sys/class/block/mmcblk0 ] && break
		sleep 1
	done
	[ -e /sys/class/block/mmcblk0 ] || stop "no storage found"
	blockdev --setro /dev/mmcblk0
	# The kernel attaches no further MMC device from here on.
	echo 0 > /sys/bus/mmc/drivers_autoprobe
	sleep 2
	lock_storage || lock_storage || stop "storage is not read-only"
}

# For anything that appears in spite of that.
keep_storage_locked() {
	while sleep 1; do
		lock_storage || say "UNEXPECTED: storage appeared late"
	done
}
