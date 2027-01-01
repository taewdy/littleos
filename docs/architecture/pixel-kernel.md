# Kernel support for the Pixel 3a, without a phone (proposed)

- Status: Proposed to the owner. The coordinator approved it as the design for step 0 on 31 December 2026. **Nothing here has run on a phone.**
- Covers step 0 of the [Pixel plan](pixel.md).
- Requirements: [REL-001, SEC-001, UI-001, TEL-001](../requirements/README.md).

"Read" means read in a pinned source, listed at the end. "Assumed" means nobody has checked it. "Tried" means built here as an experiment and thrown away.

## Result

Two boards from one kernel:

| | `virt` | `pixel3a` |
| --- | --- | --- |
| Files | ELF and arm64 `Image`, from the same link | arm64 `Image` |
| Interrupts | GICv2 or GICv3, whichever the device tree names | GICv3 |
| Text output | PL011, unchanged | The bootloader's frame buffer |
| Devices | virtio, unchanged | None. Every device call returns `Unavailable` |
| Evidence | QEMU | Host tests, and QEMU for the parts it shares with `virt` |

The normal `virt` image still prints exactly `Hello, LittleOS kernel!`.

## 1. Board split

From `feature/pi4` I take the split in `dcaadde`, the frame buffer in `a2e9d74` with its later fixes, and three fixes from `cc351f1` and `efcb755`: the time limit on serial output, the guard for a fault while a fault is being reported, and the unmasking of system errors. I leave out the Pi's start-up code, mailbox, GPIO, keypad and lights.

A board supplies constants (registers, timer interrupt, frame buffer) and small traits. Shared code names no address.

## 2. Start

### One relocatable kernel

The kernel is linked as a position-independent executable. A few instructions at the start add the load offset to the addresses stored in the image. Then everything runs where it was loaded.

- **Why not a fixed address?** QEMU loads the ELF at `0x40200000` and an `Image` at `0x40080000` [8]. The phone should use `0x80080000`, but Qualcomm's bootloader asks its firmware for the base [4], so it can differ. A fixed address would need three links and could fail before anything is visible.
- **Tried:** today's kernel links this way with Rust 1.94. It needs 96 fixups, all of type `R_AARCH64_RELATIVE`. The prebuilt `core` library keeps addresses in read-only data, so the linker needs `-z notext`. That is safe because the fixups run before memory protection is turned on.
- The build fails if any other fixup type appears.

### Header

| Field | Value |
| --- | --- |
| `text_offset` | `0x80000`. Some Pixel bootloaders refuse any other value [5] |
| `image_size` | Everything up to the end of the stacks, including memory that is not in the file |
| `flags` | Little endian, 4 KiB pages, placement anywhere (bit 3) |
| Magic | `ARM\x64` at byte 56 |

`tools/build.py` writes the `Image` from the ELF with the Python standard library.

### What we accept

| At entry | Handling |
| --- | --- |
| EL1 | Required. At EL2 the kernel prints one line, if it can, and stops. The only register of EL2 it touches is `SCTLR_EL2`, read at EL2 to see whether the MMU is on. It makes no hypervisor or firmware call, apart from `first-light` |
| MMU and data cache off | Required by the protocol [6]. If the MMU of the level we start at, EL1 or EL2, is on, stop and show nothing. At EL3 it is not looked at: no loader we know of starts a kernel there |
| Instruction cache on or off | Both work. It is invalidated before use |
| Stale lines in the data cache | The file part is clean, by the protocol. The rest is not. Memory that is not in the file is invalidated before the first write, and everything written with the MMU off is invalidated again before the MMU goes on |
| `x0` | Device tree, 8-byte aligned, at most 2 MiB. The protocol does not promise that it is in memory and not only in a cache, so it is written back before it is read. If `x0` is 0, `virt` looks at the start of RAM, because the ELF start sets no `x0`. `pixel3a` stops |
| Load address | Must be a multiple of 4 KiB, or stop |

## 3. Memory

The device tree is untrusted. All of it is read into a fixed-size plan before any page is allocated, and it is not read again.

1. **Banks:** every `reg` entry of every `memory` node. Up to 16. Rounded inward to 4 KiB. Empty entries are skipped.
2. **Reserved:** the header's reserve list and every `reg` under `/reserved-memory`. Up to 64 with our own. Rounded outward.
3. **Always reserved, whatever the tree says:** the kernel, the device tree and the board's own list.
4. **Usable** is what is left. Pages come only from there.

| Kind | Allocated | Mapped |
| --- | --- | --- |
| Usable RAM | Yes | Yes |
| Kernel image | No | By section, never writable and executable |
| Device tree, `no-map` | No | **Never**, also not inside a 2 MiB block |
| Reserved without `no-map` | No | Not mapped either. Nothing needs it, and one rule is simpler |
| Frame buffer | No | Only the visible rows, only for a board that draws on it |

The frame buffer is the one exception to "`no-map` is never mapped", because upstream marks it `no-map` and its purpose is to be drawn on. The address is a board constant, so a device tree cannot use this exception to open another region.

**Stop with a message** when: a size or address overflows, a limit above is exceeded, cell sizes are not 1 or 2, `ranges` under `/reserved-memory` is not empty, a bank ends above the kernel's half of the address space, no bank holds the kernel, or the kernel overlaps a reserved region. Ignoring extra banks would be safe, but ignoring extra reservations would not, so both stop.

The device tree itself may lie in a reserved region. A bootloader may list it there, and we never allocate or map it, so the overlap does no harm.

A reservation without a fixed address (`size` only) is ignored. It asks the kernel to pick memory for a driver we do not have.

### Regions on the Pixel 3a that must be known

The trees disagree about small things, so the board lists the firmware's own regions itself:

| Region | Upstream Linux [1] | Google's 4.9 kernel [2] | Board list |
| --- | --- | --- | --- |
| Hypervisor, boot, secure firmware | `0x85700000` to `0x85f00000`, `0x85fc0000` to `0x88f00000` | The same | Yes |
| Secure applications | `0x9e400000` to `0x9f800000` | The same | Yes |
| Modem | `0x8b000000`, `0x9800000` long | The same, set by Google's own overlay for this phone [9] | No, from the tree |
| Audio processor | `0x95800000` | The same, from that overlay [9] | No, from the tree |
| Debug and crash logs | `0xa1800000`, `0x411000` long, `no-map`, in one region (`sdm670-google-common.dtsi`, line 130) | The same range, in four regions, only in that overlay [9] | No, from the tree |
| Frame buffer | `0x9c000000`, `0x2400000` long, `no-map` | The same address, not `no-map` | Yes |

## 4. GICv3

- **Which one:** the device tree's `compatible` chooses between two sets of constants in the board. Addresses in the tree must match them, or the kernel stops. The tree cannot send register writes anywhere else.
- **Our redistributor** is found by comparing this CPU's affinity with `GICR_TYPER`. The search ends at the last frame or at the end of the window. Only that frame is mapped.
- **Set-up at EL1:** turn on the system registers with `ICC_SRE_EL1` and read it back. Turn group 1 off, set affinity routing, then turn group 1 on, because changing the routing while the group is on is not allowed [3]. Put our interrupts in group 1, route shared ones to this CPU, and disable and clear everything the bootloader left enabled, pending or active.
- **Waking the redistributor:** cleared and waited for on QEMU. On a phone with secure firmware that register reads as zero and ignores writes [3], so the same code works.
- **Priority mask:** secure firmware may have left it below `0x80`. Then it reads as 0 to us and ignores writes, and no interrupt of ours would ever arrive. So it is read back, and the kernel stops with a message if our priority does not get through.
- Every wait has a 100 ms limit. After that the kernel stops with a message.
- Interrupt numbers 1020 to 1023 are ignored and not acknowledged.
- **Timer:** the virtual timer is interrupt 27 on `virt` and **19 on the Pixel** (read: the third timer entry is PPI 3, in both trees).

## 5. Text on the frame buffer

- **Read:** `0x9c000000`, 1080 x 2220, 32-bit `a8r8g8b8`, 4320 bytes a row. If the tree has a `simple-framebuffer` node that differs, the kernel stops drawing and uses no other address.
- **Mapping:** normal memory, not cached, not executable, kernel only. The display reads it directly, so our own writes need no cache cleaning.
- **Lines the bootloader left:** dirty lines for this memory could be written back over our text later. The visible rows are cleaned and invalidated once, before the first drawing. The same is done for any other memory we map uncached.
- **Font:** our own 5 x 7 dots for printable ASCII, each dot 4 x 4 pixels: 45 columns, 61 rows. At the bottom it starts again at the top and clears the line below. It never reads the screen back.
- **Corners:** the panel's round corners may hide a few characters of the first and last lines.
- **When:** also before the MMU is on, so an early stop is visible. Drawing goes through one bounds-checked type.
- The panel must still be on after the bootloader leaves. This is **assumed**. If it is off, we see nothing.
- **The panel may not show what we draw.** It is a command-mode panel [10]: it has its own copy of the picture, and the display hardware must send every change. It is **assumed** that the bootloader leaves that refreshing on. If not, a working kernel looks dead. That is why there are `first-light` builds (section 6a).
- **Too early for text:** if the kernel lies at a wrong address, or something faults before Rust can run, a white band appears across the top. If the MMU is on at the start, at EL1 or EL2, nothing is shown, because a store could then go anywhere.
- The 480 x 800 interface is not drawn here. That is step 4.

## 6. Watchdog

- **Read:** Google's kernel for this phone has a watchdog at `0x17980000`, with an 11 s warning time and a reset every 9.36 s [2]. Upstream has no node for the SDM670, only for the SDM845 at the same address [1]. The register layout is in the Linux driver [1].
- **Unknown:** whether the bootloader leaves it running.

Proposed:

1. Read whether it is on. If it is off, leave it off.
2. If it is on, keep it on, and reset it from the timer at the shorter of 2 s and a quarter of its own limit. A hung kernel then restarts into the phone's installed system by itself.
3. After a fatal error, keep resetting it for 60 s so the message can be read, then let it restart the phone.

It wakes the processor every 2 s, which costs battery. That is acceptable until step 8. If the watchdog is off, a hang needs a long press on the power key (assumed).

## 6a. First light

Two builds restart the phone after the greeting: `--features first-light` after 20 seconds and `--features first-light-40` after 40. Nothing else differs.

**If the restart comes 20 s later with the second build, this kernel ran**, with a working timer and interrupt controller, whatever the screen shows. Equal times with one build prove nothing: a watchdog the bootloader left on also restarts the phone after the same time every time.

- Only the timer's interrupt can trigger it.
- It uses the standard firmware call PSCI `SYSTEM_RESET` (Arm DEN 0022), with the instruction that the device tree's `psci` node names. Google's tree names `smc` [2].
- If there is no such node, or the call returns, the kernel says so and runs on.
- These are the only builds that call firmware. `tools/build.py` counts the `HVC` and `SMC` instructions in every kernel and refuses any other build that has one. A plain `cargo build` skips that check, so nothing built that way goes on a phone.

**The call may not work on this phone.** Google's kernel has the `psci` node, but it restarts the phone in its own way: it replaces the PSCI restart (`msm-poweroff.c`, line 808 [11]), sets or clears the dump mode, and then lowers the power chip's hold signal. So nobody we know of has shown that `SYSTEM_RESET` restarts this phone. It may return, hang, or end in a crash-dump mode. The way out of the last two is to hold the power key until the phone restarts (assumed, to be tried in step 1).

**A dark screen with no restart tells nothing.** A call that hangs or is refused then looks the same as a kernel that never ran.

### Each try

The [safety rules](pixel.md#safety-rules) come first: the way back tested, the owner's agreement, and a stop if a flag changed.

1. In the bootloader, read the slot flags with `fastboot getvar all`.
2. Run `fastboot boot` with the first-light image, and start the clock when it reports that it is done. The greeting cannot be seen on a dark screen, and it comes an unknown but short time later.
3. Well before the restart is due, **hold volume-down**, and keep holding it until the bootloader appears. Otherwise Android starts and may change the slot flags itself, and then nobody can tell who changed them.
4. Note the time when the phone restarts, which is when the screen changes or USB disconnects. Use the same sign every time.
5. Read the slot flags again, **before Android starts**. If Android did start, this try says nothing about the flags.
6. If nothing has happened after 90 s, hold the power key, with volume-down when the phone restarts. Write down what the screen and USB showed.

Do this three times with each build. It counts if the times of one build agree within 2 s and the two builds differ by 20 s, give or take 2 s.

## 7. Packaging for `fastboot boot`

`tools/build.py --board pixel3a --device-tree FILE` writes one boot image. It never runs `fastboot`, and it has no option to write to a phone. Without `--device-tree` it writes only the `Image`.

- Header version 0 with 4096-byte pages, as postmarketOS uses for this phone [7], then the kernel compressed with gzip and the device tree directly after it.
- **Gzip is needed, not just smaller.** In Qualcomm's public source, the position of the device tree comes from the decompressor. For an uncompressed 64-bit kernel it is never set [4].
- The device tree is given by the owner and stays outside the repository. A tree from Linux is GPL-2.0, and one from the phone must not be published.

### Risk: `fastboot boot` can change the slot flags

It writes no image, but it is not free of writes. In Qualcomm's public source [4]:

- `CmdBoot` calls `ClearUnbootable` before it loads the file (`FastbootCmds.c`, line 2509).
- If loading or verification fails, `HandleActiveSlotUnbootable` marks the installed slot as unbootable. If the other slot is bootable and has started successfully before, it becomes the active one and the phone restarts (`VerifiedBoot.c`, line 1159; `PartitionTableUpdate.c`, line 1440).

So a file the bootloader does not like can stop the installed system from starting. The [safety rules](pixel.md#safety-rules) say what must be done around each try.

### Finding: the usual device tree may need a write to the phone

In Qualcomm's public source [4], if the phone has a valid `dtbo` partition, the bootloader only accepts a device tree with a matching `qcom,msm-id`. The upstream tree for the Pixel 3a has none. The usual answer is to erase `dtbo`, which writes to a partition. Steps 2 to 4 must not do that.

Decided on 31 December 2026: use the device tree from stock software, and never erase `dtbo`.

1. **First source:** Google's factory image for the phone's exact build. Nothing is read from the phone, and it needs no root. The owner downloads it and accepts Google's terms.
2. **Second source:** the phone's own boot image.

The file stays outside the repository either way. The tree the kernel gets is **not the same as the file**: the bootloader merges `dtbo` into it and adds the memory banks. The stock tree has no `simple-framebuffer` node, so the kernel does not need one.

Google's own bootloader may differ from the public source. Step 1 should record what it accepts.

## 8. Not in this step

- **A picture for programs.** Only the kernel's text is drawn, so the part of the Pi work that let a program own the frame buffer was not brought over.
- **Wall clock:** there is no driver, so `WallClock` answers `Unavailable` and the interface says "Time unknown". Until the rest of the [clock proposal](clock.md) is built, the kernel refuses to write to a disk on a board without a clock.
- Serial, touch, keys, storage, modem, more than one CPU. Restarting through the firmware, apart from `first-light`.

## 9. Tests

Each is written to fail first.

**Host:** header fields. Banks and holes: adjoining, overlapping, unordered, at a block edge, over every limit, truncated or random trees. No page is ever given out or mapped from a hole. Affinity search, with no match and no last frame. GICv3 register order, stuck waits, false interrupts. Screen text at each edge. Watchdog off, on, with a very short or zero limit, and after a fatal error. Boot image layout. `pixel3a` constants against the facts above.

**QEMU, `tests/kernel_boot.py`:**

| Start | GICv2 | GICv3 |
| --- | --- | --- |
| ELF | Every existing test | Every existing test |
| `Image` through `-kernel` | Greeting, self-tests | Greeting, self-tests |

And, once each:

- **The Pixel's memory layout.** 3 GiB of QEMU RAM covers the Pixel's addresses. The `Image` is placed at `0x80080000` with a device tree written by the test: two separate banks, the regions above, and the frame buffer at `0x9c000000`. A few instructions made by the test set `x0`. The test puts a pattern in the holes first, runs the self-tests, then checks that the holes are unchanged and the greeting is on the screen.
- The `first-light` builds restart QEMU by `HVC` and by `SMC`, 20 s and 40 s after the greeting, and the two differ by 20 s. A call that returns, and a tree without the node, are reported.
- The self-tests in a build with text on the picture and no clock, as on the Pixel.
- An `Image` at an unusual address, to show that relocation works.
- Damaged device trees: the kernel stops with its message and no guest error.
- A start at EL2: the kernel stops with its message.
- A start with the MMU on, at EL1 and at EL2: the kernel sleeps, and neither the picture nor the serial port gets a byte.

The two GIC versions run side by side, so there are at most two QEMUs. The full phone run comes last, by the tester.

**QEMU cannot show:** cache faults, because it does not model caches. That includes a start with the MMU off but a data cache left dirty. What a real loader at EL2 would leave in its tables: the test maps every address to itself, so that a wrong store would be seen. The hypervisor above us, secure firmware's hold on the GIC, the watchdog, the bootloader, or the panel.

### For the reviewer

These parts run in QEMU, but QEMU cannot show whether they are right:

1. **Stale cache lines at the start** (`entry.rs`): `DC IVAC` on memory after the file, before the first store. Then again on the image, the allocator's bitmap and the tables, before the MMU goes on. A hypervisor may turn it into clean and invalidate. That is why the first pass matters.
2. **The device tree** (`main.rs`): `DC CIVAC` before it is read with the MMU off.
3. **The picture** (`picture.rs`): `DC CIVAC` on the visible rows before the first drawing. After that it is only mapped uncached. It is the only memory we map uncached. On `virt`, memory shared with devices is mapped cached, and the Pixel has none yet.
4. **GICv3 order** (`gicv3.rs`, `gic.rs`): routing changed only with the groups off, waits for `RWP`, `ISB` before `DSB` after system register writes, and what the non-secure view ignores.
5. **Fixups with the MMU off**: 101 addresses, all outside the code. The instruction cache is invalidated when the MMU goes on.
6. **The watchdog** (`watchdog.rs`): only `RST` is ever written. Its layout is Linux's for the same family.
7. **The first instructions** (`entry.rs`): the stack pointer, the look at the MMU of EL1 or EL2, the early vectors and the white band, all before there is a stack. The early vectors do not catch a fault at EL2.
8. **The priority mask** (`gicv3.rs`): what it reads if secure firmware keeps it low. Only the host tests show this case.
9. **The firmware call** (`light.rs`): which registers it may change, and that only the `first-light` builds have it.

## 10. Order of work

One commit or more for each: board split, relocation and `Image`, RAM banks, GICv3, screen text, `pixel3a` with watchdog and packaging, documents.

## Decisions

By the coordinator, 31 December 2026:

1. The device tree comes from stock software (section 7).
2. If the watchdog is running, it stays running (section 6).
3. At EL2, stopping is enough.

## What the first phone run must confirm

The kernel prints what it can. It never prints a serial number, the command line, or anything else from the device tree that could identify the phone.

| Fact | Expected | Printed |
| --- | --- | --- |
| The bootloader accepts the boot image and its device tree | Yes | Any text at all |
| The panel is still on | Yes | Any text at all |
| Exception level | 1 | Yes |
| Load address | `0x80080000` | Yes |
| Device tree address and size | 8-byte aligned, at most 2 MiB | Yes |
| RAM banks and how much is usable | Several banks | Yes |
| Interrupt controller answers | GICv3, our redistributor found | Yes |
| Timer interrupt number | 19 | Yes, once it has fired |
| Timer frequency | 19.2 MHz | Yes |
| Watchdog left running, and its limit | Unknown | Yes |
| The panel keeps showing what is drawn | Unknown | Any text at all. If there is none, `first-light` can show that the kernel ran, but not that it did not (section 6a) |
| The priority mask lets our interrupts through | Yes | Only if not |
| The restart comes 20 s later with `first-light-40` than with `first-light` | Yes, if the next line holds | "restart in 20 s" or "40 s", then the restart itself |
| PSCI `SYSTEM_RESET` restarts this phone | Unknown. Google's kernel does not use it. It may return, hang or end in a dump mode | "restarting", and "the restart failed" if it returns |
| Slot flags the same before and after | Unknown | No. `fastboot getvar all` in the bootloader, before Android starts, without the serial number |

## Sources

Linux and Google's kernel are GPL-2.0: facts only, no copied code. SHA-256 of what I read is given where a source has no commit.

1. Linux `f69035c81d74`: `sdm670.dtsi`, `sdm670-google-common.dtsi`, `sdm845.dtsi`, `drivers/watchdog/qcom-wdt.c`.
2. Google's kernel for the Pixel 3a, `kernel/msm` at `ab4493f31457`: `arch/arm64/boot/dts/qcom/sdm670.dtsi`.
3. Arm IHI 0069G, GICv3 and GICv4. Sections 12.9.4 (`GICD_CTLR`), 12.11 (`GICR_TYPER`, `GICR_WAKER`). SHA-256 `f5461ced0b908141c87f655e602ff6340a90f14028ea009239c388ed69b78ac6`.
4. Qualcomm's bootloader, `abl/tianocore/edk2` at `07555f476b29`: `BootLinux.c`, `LocateDeviceTree.c`, `ShutdownServices.c`, `FastbootCmds.c`, `VerifiedBoot.c`, `PartitionTableUpdate.c`. It is a public branch for the same family of chips, not shown to be the one in this phone.
5. [Linux patch discussion](https://lkml.iu.edu/2510.0/05893.html), 6 October 2025: "Kernel TextOffset does not match". Reported for the Pixel 3 and 3 XL. Assumed for the 3a.
6. Linux `f69035c81d74`: `Documentation/arch/arm64/booting.rst`, `arch/arm64/include/asm/image.h`.
7. postmarketOS `pmaports` at `67bc6ac0d3db`: `device/community/device-google-sargo/deviceinfo`. Read on 31 December 2026 from `gitlab.nura.eco`, where the project's old address now redirects.
8. QEMU `v11.1.0`: `hw/arm/virt.c`, `hw/arm/boot.c`.
9. As 2: `arch/arm64/boot/dts/google/sdm670-b4s4-memory.dtsi`. SHA-256 `6da11b460efcb717953cf9b46c8c2d4525563e09af95dd7b77d570a5f6abf996`.
10. As 2: `arch/arm64/boot/dts/google/dsi-panel-s6e3fa7-1080p-cmd.dtsi`, `qcom,mdss-dsi-panel-type = "dsi_cmd_mode"`. SHA-256 `61e52e1141ccc4bc38fb2a0660a401df317cb94e47e80ed0af52b4478802bdfe`.
11. As 2: `drivers/power/reset/msm-poweroff.c`, lines 357 to 516 and 808. SHA-256 `666e887817ca6cb2063a424736fcb7a626868818686ba3e6c9d920e32e8113e7`. The `psci` node is in `sdm670.dtsi`, line 433.
