# Raspberry Pi 4B as a first platform (parked)

**Superseded on 31 December 2026:** the owner chose a [Pixel 3a](../architecture/pixel.md) instead. Buy nothing from this page. It is kept for its findings on modules and Australian networks; its advice against handsets, its choice and its plan no longer apply.

Research snapshot from 26 December 2026 for roadmap step 5. Nothing has been bought or tested. Emulator and document evidence only.

**Decision at the time:** the project owner approved the Raspberry Pi 4B with a SIM7600G-H board as the first hardware on 26 December 2026. Nothing is to be bought until steps 1 and 2 of the plan pass.

## Choice

Build the first real LittleOS phone on a desk, from a **Raspberry Pi 4B** and a **SIM7600G-H 4G modem board**, before choosing a handset. Do not buy a Pixel 3 or PinePhone to test calls.

It is not pocketable. It answers the hardest questions first: does our kernel run on real silicon, and does a certified modem make and receive calls and texts with it on an Australian network?

## What a platform must have

1. **Calls over 4G (VoLTE) in Australia.** There is no 3G to fall back on: Telstra closed its network on 28 October 2024 [1].
2. **Access to 000.** Providers must not supply service to a mobile phone that is not configured to reach the emergency call service, on their own network or by camping on another [2]. An unsuitable modem may therefore be refused by the network, not only fail at calls.
3. **Two command channels**, so that a text being sent cannot delay a call: see the [modem dialogue](../architecture/modem.md).
4. **Hardware our kernel can drive**, with public documentation.

## Candidates

| Candidate | Australian 4G calls | Two command channels | Our kernel | Result |
| --- | --- | --- | --- | --- |
| SIM7600G-H board on a Pi 4B | Module listed by Telstra with VoLTE [1] | Yes, over one serial line: `AT+CMUX=0` gives four ports, two for AT [3] | Serial only | **Recommended** |
| Quectel EG25-GL or EC25-AUX board on a Pi 4B | Listed by Telstra with VoLTE [1] | `AT+CMUX` on the main serial line, not on USB, according to a Quectel reply about the related EG25-G [4] | Serial only | Second choice |
| PinePhone (Quectel EG25-G) | Listed by Telstra **without** VoLTE [1]. A user reported calls failing on Telstra with a module of this name [5] | Several USB ports, which need a USB driver | Allwinner A64 | Not for calls. Production is halted; only remaining stock is sold [6] |
| Pixel 3 (Snapdragon 845) | Unknown under our own software | No AT port found. Linux uses Qualcomm's QMI protocol, which our phone service does not speak | Large driver effort. A search summary of the postmarketOS wiki says calls and SMS are broken there; the page itself could not be opened | Not for calls. Still possible for the display experiment in [POC-001](poc-001-handsets.md) |

## Why the Pi 4B

- It has a GICv2 interrupt controller, ARM generic timer and PL011 serial ports: the same kinds of device our kernel drives now, at other addresses.
- The installed QEMU 11.1.4 has a `raspi4b` machine with serial, frame buffer and SD card [7]. Most of the port can be tested before anything is bought.
- New drivers are still needed: start-up at the board's load address, the firmware mailbox and frame buffer, SD card, and keypad or touch input. `virtio` does not exist there.

The board's power use is far too high for a pocket phone. BAT-001 cannot be tested on it.

## Not verified

- The multiplexer statement comes from a 2016 SIMCom note for the SIM7X00 series. It must be confirmed on the SIM7600G-H firmware actually supplied.
- **The central question:** whether the second channel really accepts `ATD` and `AT+CHUP` while the first is waiting for a text to be sent. No document found says so.
- Telstra requires the certified firmware version of a module [1]. The version on a shop-bought board is unknown. Optus and TPG were not checked.
- Certification of the module does not certify our device. Whether a provider would treat it as a phone that can reach 000 is unknown. Ask the provider before relying on a SIM.
- Call audio: the Waveshare board has its own audio jack for calls [8], so a first call may need no audio driver. Not tested.

## Plan

1. **No purchase:** port the kernel to QEMU `raspi4b`: start-up, serial, timer, interrupts, frame buffer, SD card.
2. **No purchase:** add the multiplexer (3GPP TS 27.010, basic mode) to the phone service and the simulator, and test that a call is never held up by a text.
3. **Buy after steps 1 and 2 pass**, and after checking current prices: a Pi 4B, a SIM7600G-H board with audio jack, power supply, SD card and a USB serial cable. A search summary on 26 December 2026 showed the modem board at about A$140 to A$186; the shop pages were not opened. Prices for the rest were not checked.
4. On the bench: identify the module's firmware, test the two channels, then a call and a text to a consenting person's phone.
5. **Never dial 000 or 112 as a test** without an authorised procedure.

A pocket device comes after this, probably with one of the modules that passed.

## Sources

Read on 26 December 2026.

1. [Telstra IoT/M2M certified modules](https://www.telstra.com.au/content/dam/shared-component-assets/tecom/iot/capabilities/certified-devices/telstra-m2m-certified-devices-modules.pdf), published 28 October 2026. SHA-256 `ea936fa3cb4e9d9cb8c2a8f91faf19cbcf9f1a2cf7f468311da9afd3ddfcfe2f`.
2. [Explanatory statement F2024L01353](https://legislation.gov.au/F2024L01353/asmade/2024-10-24/es/original/pdf), sections 64 to 67. SHA-256 `5e9ff234db4df012cf15d36d82f68a3b9654dd5f143e6d8ab8318d2c33b03398`. Later amendments exist and were not reviewed. This is not legal advice.
3. [SIM7X00 UART application note 1.00](https://files.waveshare.com/upload/7/79/SIM7X00_Series_UART_Application_Note_V1.00.pdf), chapter 6. SHA-256 `d0f05dd47db9d5bfec04e2f97818edc0ea9acf6c6f78fdeaa22dbcda84a93826`.
4. [Quectel forum, CMUX over USB](https://forums.quectel.com/t/can-eg25-g-support-at-cmux-over-usb-with-raspberry-pi/52307), December 2025.
5. [Quectel forum, VoLTE not registering on Australian carriers](https://forums.quectel.com/t/eg25-g-firmware-request-volte-not-registering-on-australian-carriers/56633), April 2026. The firmware named there is `EG25GLGDR07A02M1G`, so the module may be the GL version, which Telstra lists with VoLTE. One user's report, but a warning for the second choice too.
6. [PINE64, FOSDEM 2026 update](https://pine64.org/2026/03/24/march_2026_fosdem/), 24 March 2026.
7. [QEMU Raspberry Pi boards](https://qemu.googlesource.com/qemu/+/refs/heads/master/docs/system/arm/raspi.rst), current development version; `raspi4b` confirmed in the installed 11.1.4.
8. [Waveshare SIM7600 4G HAT wiki](https://www.waveshare.com/wiki/SIM7600G-H_4G_HAT).
