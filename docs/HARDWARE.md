# Hardware research
Initial target: QEMU; ARM64 physical device TBD. Evaluate bootloader access, Linux driver support, modem firmware, VoLTE, call audio, suspend, battery, GNSS and affordable keypad hardware. Australian deployment requires carrier compatibility and validated emergency calling; do not place test calls to emergency services without an authorised test procedure. Record exact device and firmware, carrier, test results and limitations. Study postmarketOS, PINE64 and ModemManager.

See the [POC-001 handset shortlist and buying checks](reference/poc-001-handsets.md).

On 31 December 2026 the owner chose a Pixel 3a as the first hardware. The [plan for a Pixel phone](architecture/pixel.md) is proposed. An earlier [study of a Raspberry Pi 4B with a 4G modem board](reference/hardware-platform.md) is parked.

## Optional E Ink experiment (idea only)

The priority is a distraction-free phone that parents can give their children. An older Kindle could help us explore a readable E Ink interface and physical button navigation, but it cannot validate phone calls under proposed [TEL-001](requirements/functional/telephony.md).

Keep this idea outside [POC-001](https://github.com/taewdy/littleos/issues/1). Revisit it if a specific phone interface question would benefit from an E Ink prototype. No Kindle purchase or port is planned.
