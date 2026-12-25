# POC-001 handset research

Research snapshot from 17 December 2026 for [POC-001](https://github.com/taewdy/littleos/issues/1). No handset has been selected or tested. The working budget was A$60 for a spare development phone.

The first experiment needs a visible “Hello, LittleOS” and one physical button or touch event from independent userspace with Rust PID 1. It follows [ADR 0001](../adr/0001-independent-os.md) and [ADR 0002](../adr/0002-rust-first.md). Linux remains a [proposed kernel strategy](../adr/0003-kernel-strategy.md). A successful boot would leave the proposed [UI-001](../requirements/functional/user-interface.md) and [REL-001](../requirements/non-functional/reliability.md) unverified.

## Second-hand shortlist

These Australian asking prices may expire. Treat photos and seller descriptions as leads only.

| Candidate | Asking price | Assessment |
| --- | ---: | --- |
| [Pixel 3 with power bank](https://www.facebook.com/marketplace/item/1432787728949472/) | A$60 | Best lead. Photos showed a powered display and an apparently intact back. The listing was already 12 weeks old. Check availability and the exact model before offering A$50. |
| [Pixel 3, 64 GB](https://www.gumtree.com.au/web/listing/android-phones/1341971275) | A$50 | Seller reported working touch, a cracked screen and a missing back cover. Prefer an intact unit. |
| [Pixel 3a for parts](https://www.gumtree.com.au/web/listing/android-phones/1336563077) | A$50 | Skip this unit. The seller reported an intermittent USB-C connection, which could interrupt device testing. |
| [Pixel 3a, 64 GB](https://www.ebay.com.au/itm/336942933012) | A$119 | Above budget. Keep the model in mind because [Maemo Leste documents display and touch support on Linux 6.18](https://leste.maemo.org/Google_Pixel_3a). |

The Pixel 1 and 2 remain possible candidates. The search found no confirmed working unit within budget. Before buying either, check for a reproducible boot path and display and input support for the exact variant. Pixel 3a evidence does not establish Pixel 3 compatibility.

## When resuming

1. Ask for the model number and a screenshot showing whether **OEM unlocking** is selectable in Developer options. A SIM-unlocked listing alone is insufficient. Check [Google’s bootloader guidance](https://source.android.com/docs/setup/test/running). The seller can leave the setting unchanged.
2. At pickup, test USB-C data transfer with a computer, charging, touch and physical buttons. Inspect the enclosure and battery for damage or swelling. Confirm the seller can remove their Google account before reset.
3. Before unlocking or flashing, back up data and verify the variant’s unlock method, matching [factory image](https://developers.google.com/android/images) and restoration steps. Unlocking can erase data. Prefer temporary boot if supported.
4. Record the exact firmware, pinned kernel and device tree revisions, firmware provenance and licences before building. Capture build commands, hashes, boot logs, process tree, physical display and input evidence, and restoration results in [POC-001](https://github.com/taewdy/littleos/issues/1). Keep QEMU results separate.
