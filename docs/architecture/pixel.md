# LittleOS on a Pixel phone (proposed)

- Status: Proposed. No phone has been bought, and nothing here has run on one.
- Origin: the project owner chose real phones over the Raspberry Pi 4B on 31 December 2026, naming the Pixel 3 and a Galaxy. The same day the owner agreed to the Pixel 3a instead and to starting step 0.
- Requirements: [TEL-001, MSG-001, UI-001, REL-001, SEC-001](../requirements/README.md). Refines step 5 of the [roadmap](../ROADMAP.md).

"Read" below means read in a pinned source, listed at the end. "Assumed" means nobody has checked it.

## Which phone

**The Pixel 3a, not the Pixel 3** (owner, 31 December 2026). The start-up, processor and modem steps are nearly the same for both.

| | Pixel 3a (`sargo`, SDM670) | Pixel 3 (`blueline`, SDM845) |
| --- | --- | --- |
| 4G calls in Australia | One developer reported in 2024 that they work on Optus and not on Telstra, under Linux with `81voltd` [1] | No report found |
| A system that isn't Linux | NeoSymbian makes calls and sends SMS on the 3a XL. Its 3a port is unconfirmed [2] | None found. NeoSymbian runs on the OnePlus 6T, which has the same chip [2] |
| Storage | eMMC through SDHCI | UFS, a larger driver |
| Linux distribution support | "community" | "testing" [2] |
| Asking price seen | From A$119 | From A$50 |

- **3a or 3a XL:** the 3a is the model in the Optus report. The XL is the one NeoSymbian is known to run on. They share the chip and differ in the panel.
- **A Galaxy adds a second port and no known route to calls.** Leave it until one Pixel works.
- **Verizon versions cannot be unlocked** [2]. Ask for proof that "OEM unlocking" can be switched on.

## What is different from the emulator

| Part | Today (QEMU `virt`) | Pixel 3a | Pixel 3 |
| --- | --- | --- | --- |
| Start | ELF at `0x40200000` | arm64 `Image`, loaded `0x80000` above the start of RAM, device tree appended | The same rule [3] |
| Exception level | EL1 | EL1 assumed. Observed on the OnePlus 6T [2] | EL1 assumed |
| Interrupts | GICv2 | GICv3: `0x17a00000`, `0x17a60000` | The same |
| Serial | PL011 | Qualcomm GENI, `0xa90000` | GENI, `0xa84000` |
| Screen | virtio | Left on by the bootloader: `0x9c000000`, 1080 x 2220, 32-bit | `0x9d400000`, 1080 x 2160, 32-bit |
| Touch | virtio | Synaptics RMI4 over I2C | ST FTS over I2C, marked only as a comment upstream |
| Storage | virtio | SDHCI, `0x7c4000` | UFS, `0x1d84000` |
| Modem | AT commands over a serial port | QMI messages through shared memory | The same family |
| RAM | One bank | Several banks with reserved holes | The same |

Consequences:

- **The modem code does not carry over.** Calls, texts and their rules in `crates/telephony` stay. The AT dialogue needs a QMI counterpart behind the same interface.
- **The 000 delay may go away.** QMI has separate services for calls and texts, so a text need not block a call. This is assumed until it is measured.
- **From the parked Pi work** we can reuse the board split, the frame buffer and the SD host controller half. Its start-up code and mailbox are not needed.
- **No emulator exists for these phones.** Host tests and QEMU cover the logic. Only a phone shows that a driver works.

## Steps

The design for step 0 is in [pixel-kernel.md](pixel-kernel.md). Each step ends with evidence from the place it names. A step does not start on the phone until its host tests pass.

| | Step | Where | Done when |
| --- | --- | --- | --- |
| 0 | GICv3, arm64 `Image` format, several RAM banks with holes, a plain frame buffer | QEMU, no phone needed | `kernel_boot.py` passes with `gic-version=2` and `3`, and the whole phone run still passes |
| 1 | Record the phone: exact model, firmware, unlock, backup of the radio partitions, restore tried once | Phone | The owner's record exists outside the repository, and stock Android runs again after a restore |
| 2 | First light: two `first-light` builds show text and restart the phone, one 20 s and one 40 s after the greeting | Phone, RAM start | A photo of the text, or a restart that comes 20 s later with the second build than with the first, three times with each ([how](pixel-kernel.md#each-try)). The delay counts from the greeting, not from the start. The restart counts even if the screen stays dark. Equal times with one build do not count: a watchdog does that too |
| 3 | Kernel greeting and self-tests drawn on the screen, watchdog handled, a way back to the bootloader | Phone, RAM start | The self-tests pass on the phone 10 times in a row |
| 4 | Keys and touch, then the real interface at this screen size | Phone, RAM start | The home screen works by touch. Nothing is stored yet |
| 5 | Storage, encrypted, in one agreed partition | Phone, first write | Power cuts lose nothing that was confirmed |
| 6 | Modem starts and registers, no calls | Phone with a SIM | Operator and signal shown |
| 7 | Texts, then calls over 4G, then call audio | Phone with a SIM | A two-way call to a phone the owner controls |
| 8 | Battery, charging limits, sleep, ringing while asleep | Phone | An overnight test |

**Stop and decide after step 6.** If 4G calls do not work on the owner's network, the phone is not a phone in Australia, because the 3G networks are gone. NeoSymbian's own calls use 3G, so they do not show that this will work.

## Safety rules

1. **Steps 2 to 4 only use `fastboot boot`.** It starts from RAM and writes no image, but **it may change the slot flags on the phone**: Qualcomm's public bootloader source clears one before the start, and if it cannot load or accept the file it marks the installed slot as unbootable and may switch to the other slot ([details](pixel-kernel.md#risk-fastboot-boot-can-change-the-slot-flags)). A OnePlus 6T lost a slot after a hang [2]. Therefore, for every try:
   - The way back from step 1 has been tested and is ready before the first try.
   - The owner has agreed to this risk in particular. Agreeing to "RAM start only" is not enough.
   - Record the slot flags before and after with `fastboot getvar all`. Hold volume-down during the restart and read them in the bootloader, before Android starts, because Android may change them too. Remove the serial number before keeping the output, and keep it outside the repository.
   - If a flag has changed, stop and tell the owner before the next try.
2. **Every write to the phone needs the owner's go-ahead** for that phone and that partition. This includes unlocking, which erases it.
3. **Never write** the bootloader, `persist`, or the modem's own partitions (`modem*`, `modemst1`, `modemst2`, `fsg`, `fsc`). They hold the radio's calibration and identity. The modem's writes stay in RAM until the owner decides otherwise.
4. **Never lock the bootloader again** while anything but complete stock software is installed.
5. **Never call 000 or 112 as a test.** Keep another working phone nearby.
6. **Nothing identifying in the repository or logs:** IMEI, IMSI, ICCID, phone numbers, device trees read from the phone, firmware.
7. **The charging hardware keeps its own limits** until step 8. Until then the phone is not left charging unattended with LittleOS running.

## Sources and licences

| Source | Licence | How we may use it |
| --- | --- | --- |
| Linux device trees and drivers | GPL-2.0 | Facts such as addresses. No copied code |
| `81voltd` | GPL-2.0 or later | Protocol facts. No copied code |
| NeoSymbian `neohw` (QMI, QRTR, call audio, in Rust) | Apache-2.0 | May be reused with attribution, after review. Prefer our own where it is small |
| NeoSymbian `kernel` | No licence file at the top level | Facts only |
| Qualcomm and Google firmware | Proprietary | Read from the owner's own phone when it runs. Never in the repository |

1. `temp/81voltd: new aport`, pmaports commit `5f68d24452`, 31 July 2024: "I tested this on my Pixel 3a and it works with Optus but not Telstra".
2. [NeoSymbian docs](https://github.com/NeoSymbian/docs) at `ac87e024f210`: `hardware/README.md`, `modem.md`, `devices/README.md`, `devices/fajita.md`. One project's own reports, not confirmed by anyone else we found.
3. [U-Boot patch](https://www.mail-archive.com/u-boot@lists.denx.de/msg551437.html) of 1 August 2025: a Pixel 3 with the Android 10 or 11 bootloader needs a text offset of `0x80000`.

Addresses are from Linux at `f69035c81d74`: `sdm670.dtsi`, `sdm670-google-common.dtsi`, `sdm670-google-sargo.dts`, `sdm845.dtsi`, `sdm845-google-common.dtsi` and `sdm845-google-blueline.dts`.

## Open questions

- **Can `fastboot boot` work without a write?** Qualcomm's public bootloader source refuses the upstream device tree unless `dtbo` is erased, which is a write. The proposed way round it is the phone's own device tree. See [the finding](pixel-kernel.md#finding-the-usual-device-tree-may-need-a-write-to-the-phone).
- Which network's SIM? The only report we have favours Optus.
- Does Optus still accept a Pixel 3a, and with changed software? Ask before relying on it.
- Can 000 be reached? Only an authorised test procedure can answer that.
- Which partition may hold LittleOS data, and is stock Android kept beside it?
- How do we get logs? The screen comes first. The serial port needs a special USB-C cable and `fastboot oem uart enable`, which is documented for the Pixel 3 and assumed for the 3a.
