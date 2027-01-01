# Used by the commands of this image.
qmi=qrtr://0
number_file=/run/test/number

fail() {
	echo "STOP: $*" >&2
	exit 1
}

# value KEY: one value out of the output of mmcli -K.
value() {
	awk -v key="$1" '$1 == key && $3 != "--" { sub(/^[^:]*: /, ""); print; exit }'
}

# The emergency numbers on the SIM: EF_ECC, 3GPP TS 31.102 section 4.2.21.
# ModemManager reads it with an AT command only, which this phone does not have.
sim_emergency_numbers() {
	file=0x3F00,0x7FFF,0x6FB7
	about=$(qmicli -d $qmi --uim-get-file-attributes=$file) || return 1
	size=$(echo "$about" | awk '/Record size:/ { print $3 }')
	count=$(echo "$about" | awk '/Record count:/ { print $3 }')
	[ "${size:-0}" -ge 3 ] && [ "${count:-0}" -ge 1 ] || return 1
	for record in $(seq "$count"); do
		answer=$(qmicli -d $qmi \
			--uim-read-record="record-number=$record,record-length=$size,file=0x3F00-0x7FFF-0x6FB7") || return 1
		echo "$answer" | awk '
			/Read result:/ { getline; gsub(/[ \t]/, ""); split(toupper($0), byte, ":"); found = 1
				for (i = 1; i <= 3; i++) number = number substr(byte[i], 2, 1) substr(byte[i], 1, 1)
				sub(/F.*/, "", number); if (number != "") print number }
			END { exit !found }' || return 1
	done
}

# Australia's numbers, and the ones a SIM or phone may add (3GPP TS 22.101).
emergency_numbers() {
	echo "000 112 911 106 08 110 118 119 999"
	sim_emergency_numbers || return 1
	sim=$(mmcli -m any -K | value modem.generic.sim)
	[ -n "$sim" ] || return 1
	mmcli -i "$sim" -K | awk '$1 ~ /^sim.properties.emergency-numbers.value/ { print $3 }'
}

# Sets "number", or ends the program. An emergency number is too short for the
# first rule. The second covers an unusual entry of the SIM.
allowed_number() {
	[ -r $number_file ] || fail "no number. Run set-number first."
	read -r number < $number_file
	digits=${number#+}
	case $digits in '' | 0* | *[!0-9]*) fail "not an international number" ;; esac
	[ "$number" = "+$digits" ] && [ ${#digits} -ge 9 ] && [ ${#digits} -le 15 ] || fail "not an international number"
	emergency=$(emergency_numbers) || fail "the emergency numbers of the SIM cannot be read, so nothing is dialled"
	for one in $emergency; do
		rest=${digits%"$one"}
		[ "$rest" = "$digits" ] || [ ${#rest} -gt 3 ] || fail "REFUSED: an emergency number"
	done
}

# Only this user may dial or send: see ModemManager's D-Bus rules in this image.
as_caller() {
	su caller -c "$*"
}

seconds() {
	cut -d ' ' -f 1 /proc/uptime
}

# follow PATH: shows a call until it ends, for two minutes at most.
follow() {
	trap 'mmcli -m any --voice-hangup-all > /dev/null 2>&1' EXIT
	trap 'exit 1' INT TERM HUP PIPE
	before=
	for _ in $(seq 120); do
		call=$(mmcli -o "$1" -K) || break
		now="$(echo "$call" | value call.properties.state) $(mmcli -m any -K | value modem.generic.access-technologies.value[1])"
		[ "$now" = "$before" ] || echo "$(seconds) $now"
		before=$now
		case $now in terminated*)
			echo "Ended: $(echo "$call" | value call.properties.state-reason)"
			break
			;;
		esac
		sleep 1
	done
}
