# Linux for the 4G call test

Two Linux images for the Pixel 3a that run from memory: `backup` copies the radio settings, `call` tests calls. They belong to parts B and C of [the plan](../../docs/architecture/pixel-4g-test.md). **No phone has run them yet.**

Both follow NeoSymbian's [c1-linux](https://github.com/NeoSymbian/neohw/tree/0d163000a0cdf5a52bc2b462405b0500b297b306/c1-linux) (Apache-2.0). The files that reuse it say so.

## Commands on the Mac

Needs Docker, `ssh` and `python3`.

| Command | What it does |
| --- | --- |
| `./build.sh fetch` | Downloads the packages in `packages.lock` (66 MB) and compares their checksums |
| `./build.sh backup` | Builds `out/backup.img` |
| `./build.sh call RADIO_DIR FIRMWARE_APK` | Builds `out/call.img`. **It holds the phone's identity** |
| `./build.sh call-incomplete` | The same without settings and firmware, to test the build. Its modem stays off |
| `python3 -m unittest` | All tests. Those in a container are skipped if an image is missing |
| `./phone.sh COMMAND` | Runs a command on the phone, over the cable |
| `./backup.sh FOLDER` | Copies the radio settings to a new folder |
| `./collect_log.py NAME` | Saves the phone's log, masked, to `out/logs/NAME.txt` |

Each build runs without a network, checks the image, and refuses it if the check fails. `out/*.versions` lists every version and checksum. Git ignores `out/`. Keep `out/packages`: old versions disappear from the servers.

To change a package, run `container/fetch.sh` with the package names, and write a new lock.

## What protects the phone

| Risk | `backup` | `call` |
| --- | --- | --- |
| Writing to storage | All storage is made read-only before the cable connection starts. A partition that appears later is read-only too, because the whole disk is. The kernel attaches no new storage chip, and a loop looks every second | Linux sees no storage: the device tree turns the controller off |
| Changing the radio settings | There is no modem software | The modem works on copies in memory (`rmtfs -r`) |
| Dialling by mistake | There is no modem software | `call` and `text` use only the number you typed. They refuse 000, 112, 911, 106 and the SIM's emergency numbers, and do nothing if those cannot be read |
| Somebody else logging in | One key, made at build time, over the cable only | The same |
| Getting stuck | Restarts after 2 hours | The same |

What this does **not** cover:

- In `backup`, the kernel refuses ordinary writes. It would not refuse its own (no file system is mounted, so there should be none), or raw commands to the storage chip (no tool for that is in the image). Somebody logged in could undo the lock. Storage is unprotected for the first seconds, until our first program has run; nothing writes then.
- `fastboot boot` itself can change the slot flags. The boot program and the modem are outside Linux.
- **Other tools could still dial.** `mmcli` is in the image. D-Bus refuses it for the normal login, but somebody could switch to the user `caller`. Never do that, and never run `mmcli` by hand.
- Emergency numbers that the *network* sends are not visible to us. They are short, and the scripts only take 9 to 15 digits after a `+`.
- The masks know the usual forms only. Read a log before you share it.

`check_image.py` proves the parts that are in our scripts, settings and device tree. It prints what it cannot prove.

---

# Runbook

Go through it in order. **Stop** means: hold the power button until the phone restarts, and ask.

> **Go-ahead:** the owner says yes at that moment. An earlier yes does not count.

**Never, in any step:** `fastboot flash`, `erase`, `format`, `flashing`, `set_active` or `update`, except in section 2, which marks each one. Never call 000, 112, 911 or 106, on any software.

## 1. Before anything is unlocked

Do part A of the plan: a call on 4G with the phone as sold and the Optus SIM. If that fails, stop here.

1. Write down the build number (Settings, About phone).
   - `SP2A.220505.008`: matches the modem firmware that we would use.
   - Anything else: stop and ask. An update may be needed, and that is the owner's decision.
2. Run `./build.sh fetch`, `./build.sh backup` and `python3 -m unittest`. All must pass.

## 2. Unlock and restore (writes to the phone)

**This is the only section that writes. Each numbered step needs its own go-ahead.**

1. The owner downloads the factory image for exactly this build from Google, accepts its terms, and compares the checksum. Do this *before* unlocking.
2. In Android, switch on "OEM unlocking" in the developer options. Then `fastboot flashing unlock`, and confirm on the phone. **This erases the phone.**
3. Do section 3 now, for a first backup.
4. Restore stock with the script inside Google's image. It writes to most of the phone. Then repeat part A.
5. Do section 3 again. This second backup is the one to use: the phone has used 4G calling with the Optus SIM since the restore.

Do not lock the phone again. A locked phone with unusual software may not start.

## 3. Back up (go-ahead)

1. Start the phone with power and volume down. Connect the cable.
2. Write down what these show. They only read:
   ```
   fastboot getvar current-slot
   fastboot getvar slot-successful:a
   fastboot getvar slot-successful:b
   fastboot getvar slot-retry-count:a
   fastboot getvar slot-retry-count:b
   ```
3. `fastboot boot out/backup.img`
   - Expect, within a minute: "Storage is read-only" and "Ready" on the screen. The screen may stay black.
   - **Stop** if it says STOPPED or UNEXPECTED, or if nothing answers step 4 after three minutes.
4. `./phone.sh true` prints nothing when the connection works. If it says the phone is not there, set the Mac's new network port to 172.16.42.2 by hand and try `PHONE_ADDRESS=172.16.42.1 ./phone.sh true`.
5. `./backup.sh ~/pixel-radio-1` (use a new name each time).
   - Expect five lines with "same twice", then "Done".
   - "EMPTY" is normal for `fsc`. For any other, **stop**.
   - "FAILED": run it once more with a new name. If it fails again, **stop**.
6. Copy the folder to a second private place. Never upload it, and never add it to git.
7. `./phone.sh reboot -f`. Android starts. Repeat step 2 and compare.

## 4. Build the call image

1. The modem firmware comes from Google and has Google's terms. **The owner decides** whether to accept them, then downloads [this package](https://mirror.nura.eco/postmarketos/v26.12/aarch64/firmware-google-sargo-220505.008-r11.apk). The build checks it.
2. `./build.sh call ~/pixel-radio-2 PATH/firmware-google-sargo-220505.008-r11.apk`
   - Expect "PRIVATE" and "All checks passed".
3. After the last session, delete `out/call.img`.

## 5. Test calls (go-ahead for each session)

Have the second phone ready. Note the slot values as in section 3, before and after. Save a log after each step that fails: `./collect_log.py NAME`.

| Step | Command | Expect | If not |
| --- | --- | --- | --- |
| Start | `fastboot boot out/call.img` | "No storage device", "Ready" | **Stop** |
| 1. Network | `./phone.sh start-modem` | State `registered`, access technology `lte`, registration `home` | Wait two minutes, run `./phone.sh status`. Then **stop** |
| 2. Profile | `./phone.sh profiles` | A list. Note the one that says Active | Go on without |
| 3. Connection | `./phone.sh start-ims` | "Connections" is 1 or more | Go on to step 4 once, then stop |
| 4. 4G calling | `./phone.sh status` | IMS registration "registered", Voice service available | See below |
| 5. Number | `./phone.sh set-number` | "This number may be called" | **Stop** |
| 6. Sound | `./phone.sh start-sound` | Settings listed, 0 failed | Calls may be silent. Note it |
| 7. Call out | `./phone.sh call` | The second phone rings. `active lte`. Sound both ways. Ends after 2 minutes | If it says anything but `lte`, hang up |
| 8. Call in | `./phone.sh answer`, then call it | The same | |
| 9. Texts | `./phone.sh text`, send one back, `./phone.sh text received` | It arrives. "1 received" | |
| 10. Both | `./phone.sh call during-text` | The times of the text and the call | |
| 11. Half an hour | `./phone.sh watch-modem` | 0 crashes, 0 checks without 4G | |

`./phone.sh hangup` ends every call. `./phone.sh reboot -f` ends the session.

**If 4G calling does not register (step 4):** with a **go-ahead**, choose the Optus profile from the list: `./phone.sh profiles choose ID`. Wait a minute, run `start-ims` if it is not running, then `status` and `profiles`. The choice is in memory and is gone after a restart. If no Optus profile is listed, stop: see "Carrier profiles" in the plan.

**If the phone is warm, or anything is unclear: stop.** Restarting loses nothing.
