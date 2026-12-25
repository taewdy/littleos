# Virtio drivers

Original `no_std` drivers for the virtio-mmio devices of the [virtual phone](../../docs/architecture/virtual-phone.md): display, keyboard and tablet, disk, and the modem port. No allocation, no unsafe code, no dependencies. Related: proposed UI-001, REL-001 and SEC-001, and [ADR-0005](../../docs/adr/0005-process-and-driver-model.md).

Results here are from an emulator. They are not evidence about any handset.

## What the kernel supplies

| Trait | Contract |
| --- | --- |
| `Mmio` | One transport's 0x200-byte window, mapped as device memory. Each call is one access of exactly that width. The 8 and 16-bit calls exist because the specification requires them for narrow configuration fields. |
| `Dma` | One physically contiguous region, normal cacheable memory, aligned to `DMA_ALIGN` (4096). Accesses are volatile and bounds-checked. `read16` and `write16` must be single copies. |
| `Barrier` | `release` = `dmb oshst`, `acquire` = `dmb oshld`, `full` = `dsb osh`. |
| `Wait` | Used by the blocking helpers only. Never wait while an interrupt is being served. Sleep until the device may have progressed and return true, or return false once your deadline has passed. |

| Driver | DMA region | Also needed |
| --- | --- | --- |
| `Block` | `block::DMA_BYTES` = 266240 | |
| `Gpu` | `gpu::DMA_BYTES` = 4096 | Framebuffer of `gpu::FRAMEBUFFER_BYTES` = 1536000, contiguous and page aligned |
| `Input`, one per device | `input::DMA_BYTES` = 4096 | Display size for scaling |
| `Serial` | `serial::DMA_BYTES` = 45056 | |

Give every device its own region and never reuse it for anything else, even after an error from a constructor: a device that has not confirmed a reset may still write to it. Regions need not be zeroed.

## Wiring

1. QEMU `virt` has 32 transports at `0x0a000000`, 0x200 apart, with interrupts SPI 16 to 47 (GIC IDs 48 to 79), described as edge triggered. Call `probe` on each. `Ok(None)` is an empty slot. The order of devices is not fixed, so tell keyboard and tablet apart with `Input::kind`.
2. Construct the drivers, then enable their interrupts. A constructor may leave an interrupt pending; that is harmless.
3. On an interrupt, call that driver's `handle_interrupt`. It reads and acknowledges the device before looking at the rings, so later completions always raise a new interrupt. End the interrupt at the GIC as usual. Calling it without an interrupt is harmless. Bits the driver does not know are acknowledged as well, so that the line falls.
4. Serialise all calls to one driver, for example by masking interrupts.

| Result of `handle_interrupt` | Kernel action |
| --- | --- |
| `Block`: true | Wake whoever waits, then `poll` its token |
| `Gpu`: `flushed` | `poll_flush` outstanding tickets |
| `Input`: true | Notify `INPUT` |
| `Serial`: `readable`, `writable`, `changed` | Notify `PORT_READABLE`, `PORT_WRITABLE`, `PORT_CHANGED` |
| `Err(Failed)` | Call `restart`, after ending the interrupt |

No `restart` waits for an answer to a request. It only polls briefly for the reset itself, up to 100,000 reads. The `Driver` trait covers what recovery needs from any driver: `restart`, `stop`, which leaves the device reset and quiet, and `completions`, which tells a busy device from a line that fires for nothing.

### Block

Read: `submit_read`, wait, `poll`, `copy_out`, `release`. Write: `begin_write`, `append` in any pieces (so user pages can be copied directly), `commit`, wait, `poll`, `release`. There are four slots; `Busy` means wait for one.

Release a token exactly when finished with it, including when the calling process dies. If the device still owns the request, its slot stays reserved until the device returns it, and a write may still happen.

`submit_flush` covers only writes that had already **completed** when it was submitted. A device that does not offer flushing gives `Unsupported`, because it promises no durability at all.

### GPU

`new` and `restart` only begin to set the display up; `handle_interrupt` does the rest. `request_flush` never blocks and may be called before that is done. Requests made during a flush are merged into one following flush and share its ticket. Rectangles outside 480 x 800 are refused, so user values can be passed straight in. Pixels are `0x00RRGGBB`. After `restart`, flush the whole display.

### Input

Events match `abi::InputEvent` field for field. Unknown events, key values other than 0 to 2, and malformed ones are dropped. Axes are scaled to pixels. 192 raw events can wait (128 buffered, 64 in the ring); past that QEMU discards whole reports, which can include a key release.

### Serial

The driver answers port announcements and opens only `littleos.modem`, which must have a port number below 8. QEMU numbers ports from 1 in command-line order. `write` accepts up to 2048 bytes at a time and nothing while `link_up` is false. Accepted bytes are lost if the host hangs up first.

After each `handle_interrupt` and `read`, call `restart` if `needs_restart` says so. QEMU 11.1 never returns a transmit buffer it was half-way through when the host hung up; after eight of those, nothing could be sent. A restart also discards received bytes, so `needs_restart` waits until they have been read. It runs the handshake again, so `changed` is reported when the link returns.

## Untrusted devices

The driver keeps its own record of which requests the device owns and never reads a descriptor back. A used index that runs ahead, an ID that is not an outstanding request, or a length larger than the buffer stops the driver: it sets the FAILED status, returns `Failed` from then on, and touches the shared memory again only after `restart` has seen the device confirm a reset. An error answer to one request (`Device`, `Short`) affects only that request. Capacities, port numbers, axis ranges, names and reply types are checked before use.

This does not protect the rest of memory. A malicious device can write anywhere through DMA, because this board has no IOMMU.

## Tests

Host tests run each driver against a scripted device in [tests/fake](tests/fake/mod.rs). It fails the test if the driver touches memory a device owns, offers a request twice, skips a barrier before publishing or notifying, or configures things out of order.

```sh
cargo test -p littleos-virtio --release --target-dir target/virtio
```

The [QEMU harness](qemu-harness/run.py) boots a bare-metal program with caches on and uses real interrupts. It compares a screendump pixel by pixel, injects input through QMP, checks the disk image from the host, provokes a disk read error, echoes 2 MB through the modem socket, hangs up mid-transfer, wraps the disk and display ring indices past 65536, and repeats the display, input and disk checks after a driver restart. It needs the `aarch64-unknown-none-softfloat` target and Python 3.

```sh
python3 crates/virtio/qemu-harness/run.py
```

It emulates the CPU (TCG), because this board's GICv2 is not available under Apple's hypervisor. Memory ordering on a real CPU is therefore untested.

## Limits

One display output, no cursor or 3D, no keyboard lights, no discard, one named port. The host cannot be told to stop sending input. Transfers use bounce buffers, one copy each way.

## Sources

| Source | Revision |
| --- | --- |
| [OASIS virtio specification](https://github.com/oasis-tcs/virtio-spec/tree/v1.4-cs01) | 1.4 cs01, commit `917e900e0246b7fe21cdde795b0e566dd4f57d8d` |
| [QEMU](https://gitlab.com/qemu-project/qemu/-/tree/v11.1.4) | v11.1.4, commit `d82d183997549b1c62836a19621dad1cb48fbaf5` |

From QEMU, `hw/virtio/virtio-mmio.c`, `hw/char/virtio-serial-bus.c`, `hw/char/virtio-console.c`, `hw/input/virtio-input.c`, `hw/display/virtio-gpu.c`, `hw/block/virtio-blk.c` and `hw/arm/virt.c` were read for behaviour. No code was copied.

Where QEMU and the specification differ, both are accepted: QEMU ends port and device names with a NUL.
