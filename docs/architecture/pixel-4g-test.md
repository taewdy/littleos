# Can this phone make 4G calls? A Linux test before our own modem code (proposed)

- Status: Agreed by the owner on 1 January 2027 as the first modem work, with an Optus SIM. **Not run: there is no phone yet.** The images and the [runbook](../../tools/linux-4g-test/README.md) are ready and have been tried in a container only. Each part marked "go-ahead" still needs the owner's own yes at the time.
- Requirement: [TEL-001](../requirements/README.md). Comes before steps 3 to 7 of [modem-qmi.md](modem-qmi.md#9-order-of-work).

**Question.** On the owner's Pixel 3a, with the owner's Optus SIM, can open software make a 4G call with sound both ways? Australia has no 3G to fall back to. If Linux with `81voltd` cannot, our own code probably cannot either.

A yes proves only that. It says nothing about 000, and nothing about LittleOS.

## Part A: the phone as sold. Nothing is unlocked

1. Note the model and build number. Do not update, unlock or reset the phone. If the build is not `SP2A.220505.008`, ask the owner first: see [Firmware](#firmware).
2. Ask Optus in writing whether it accepts a Pixel 3a, and one running changed software. The Optus page we found names the Pixel 3 and 3 XL, not the 3a, and has no date.
3. Put the SIM in. Call the owner's second phone and have it call back, one minute each.
4. During a call, check that the phone still shows 4G or LTE, with Wi-Fi off. That is a 4G call.

**If this fails, stop.** The fault is then the network, the SIM or the model, and no software of ours will help. Finding out has cost nothing but the phone.

## Part B: unlock and back up (go-ahead)

1. Unlocking **erases the phone**. Before it: the exact factory image for the build is downloaded by the owner, and its checksum checked.
2. Start the `backup` image from memory, and read copies of `modemst1`, `modemst2`, `fsg`, `fsc` and `persist` to the Mac. Read each twice and compare.
3. The copies hold the phone's identity. They stay on the owner's Mac, outside the repository, and are never uploaded.
4. Restore stock once, and repeat part A with the Optus SIM, so that the way back is known to work.
5. Back up again. Part C uses this second copy, because Android has by then used 4G calling with the Optus SIM: see [Carrier profiles](#carrier-profiles).

## Part C: the test (go-ahead)

Method: Linux and all programs in one memory-only image, started with `fastboot boot`. NeoSymbian did this on a Pixel 3a XL on 8 November 2026 and made a 3G call with sound ([recipe](https://github.com/NeoSymbian/neohw/tree/0d163000a0cdf5a52bc2b462405b0500b297b306/c1-linux), Apache-2.0).

| Rule | How |
| --- | --- |
| No storage is written | In `call`, the device tree turns the storage controller off, so Linux has no storage device. In `backup`, the whole disk is set read-only before anyone can log in. Nothing mounts a partition |
| Radio settings stay as they are | `rmtfs -r -o` works on copies in memory |
| `fastboot boot` may still change slot flags | See [pixel.md](pixel.md#safety-rules). Record them before and after |
| It cannot get stuck | It restarts by itself after 2 hours |
| No emergency calls | The call script only takes the number the owner typed, 9 to 15 digits after a `+`. It refuses 000, 112, 911, 106 and every emergency number on the SIM, and does not dial if it cannot read those. Numbers that the network sends are not visible to it. Other tools in the image could still dial: D-Bus refuses them for the normal login, but not for somebody who changes the user. **Never dialled by hand either** |
| Nothing identifying is kept | IMEI, IMSI, ICCID, numbers and cell ids are masked before a log is saved. The `call` image itself holds the phone's identity: it stays private and is deleted after the last session |

What we add to that recipe: the Pixel 3a's own device tree, `81voltd`, choosing the carrier profile, and voice over 4G instead of its 3G setting.

Steps, each only after the one before works:

1. The modem starts, and the phone registers on 4G.
2. List the carrier profiles. Note which one is active. Choose the Optus one only if 4G calling does not register without it.
3. `81voltd` gets the modem's request, and the connection comes up.
4. The modem says that 4G calling is registered.
5. An outgoing and an incoming call to the owner's second phone, two minutes each, staying on 4G.
6. Sound both ways.
7. A text each way. Then a call dialled while a long text is being sent, with the time it took.
8. Thirty minutes on 4G without the modem restarting.

## What the result means

| Result | Next |
| --- | --- |
| Steps 1 to 6 work | Go on with our own modem code, and record the exact messages as test examples |
| Registered on 4G, but 4G calling is not | At most one more session, on the profile and connection settings. Then decide again |
| The modem does not start | Check firmware and image. Says nothing about 4G calls |
| 4G calls fail for good | Stop the modem work. LittleOS on this phone could still be a device without calls. The owner decides |

## What the sources say

Read in January 2027. Nothing here has been seen on a phone.

### Carrier profiles

- **Where they are.** Android keeps them as separate files on its `vendor` partition ([list for this model](https://github.com/TheMuppets/proprietary_vendor_google_sargo), at `c631f0f2aa24`). There is one for Optus. The Linux firmware package does not install them, and `tqftpserv` 1.3 does not offer that folder to the modem.
- **So Linux probably lists only what Android has already loaded into the radio settings.** That is why the backup for part C comes after Android has made an Optus call. That a loaded profile is in `modemst1` and `modemst2` is likely, not proved.
- **Listing and choosing:** `qmicli -d qrtr://0 --pdc-list-configs=software`, then `--pdc-activate-config=software,ID`. Debian's page says it is unclear whether this step is needed.
- **Do they last?** With `rmtfs -r` a choice stays in memory while `rmtfs` runs, also when the modem's connection drops. It is gone after the phone restarts. Whether it survives an orderly restart of the modem is unknown, so the runbook lists the profiles again.

### 81voltd 1.2.0

It needs ModemManager with a modem that has a QMI port named `qrtr0`, and may start before it. When the modem asks, it makes a connection with the requested name and type. It reports no error to the modem, so a failure shows only in its log. ModemManager 1.25.95 knows nothing of 4G calling. The state comes from `qmicli --imsa-get-ims-registration-status`.

### Firmware

- The Linux package `firmware-google-sargo` comes from Google's build `SP2A.220505.008`. NeoSymbian's phone ran that build. On another build, the radio settings could be older than the firmware that reads them. Whether that works is unknown, so the runbook stops there.
- **For the owner to decide:** the package has Google's terms. We did not download it, and the image built so far has no firmware and cannot start a modem.

### Sound on the 3a and the 3a XL

Linux 7.2.3 for this chip describes the sound card, amplifiers, microphone and voice link in one file for both phones. The sound settings are the same too. So we expect no difference. Only the phone can show it.

### Emergency numbers on the SIM

ModemManager reads them with an AT command, which this phone does not offer, so its list stays empty. Our script reads the SIM file itself.

### Storage that appears late

In this kernel, a read-only disk makes all its partitions read-only, also later ones (`bdev_read_only` in `include/linux/blkdev.h`). Writing, erasing and mapping from a program are refused. Writes from inside the kernel only give a warning, and raw commands to the chip are not checked. The image mounts nothing and has no tool for such commands.

### postmarketOS

It has been called Nura since September 2026. The packages come from its release v26.12 and from Alpine 3.25.

## Not known

- Whether the modem accepts settings from a phone with another firmware build.
- Whether the Optus profile is in the backup, and whether it lasts when the modem restarts.
- Whether the modem wants files from `persist`. `tqftpserv` has a script that copies them. NeoSymbian did without, and our image leaves the script out, because it mounts the partition.
- Whether the image starts on the 3a. NeoSymbian's ran on a 3a XL.
- Whether the Mac finds the phone over the cable by itself. The runbook has a second way.
- Whether Optus lets this phone register for 4G calling under Linux.
