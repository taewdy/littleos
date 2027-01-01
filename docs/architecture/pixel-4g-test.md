# Can this phone make 4G calls? A Linux test before our own modem code (proposed)

- Status: Agreed by the owner on 1 January 2027 as the first modem work, with an Optus SIM. **Not run: there is no phone yet.** Each part marked "go-ahead" still needs the owner's own yes at the time.
- Requirement: [TEL-001](../requirements/README.md). Comes before steps 3 to 7 of [modem-qmi.md](modem-qmi.md#9-order-of-work).

**Question.** On the owner's Pixel 3a, with the owner's Optus SIM, can open software make a 4G call with sound both ways? Australia has no 3G to fall back to. If Linux with `81voltd` cannot, our own code probably cannot either.

A yes proves only that. It says nothing about 000, and nothing about LittleOS.

## Part A: the phone as sold. Nothing is unlocked

1. Note the model and build number. Do not update, unlock or reset the phone.
2. Ask Optus in writing whether it accepts a Pixel 3a, and one running changed software. The Optus page we found names the Pixel 3 and 3 XL, not the 3a, and has no date.
3. Put the SIM in. Call the owner's second phone and have it call back, one minute each.
4. During a call, check that the phone still shows 4G or LTE, with Wi-Fi off. That is a 4G call.

**If this fails, stop.** The fault is then the network, the SIM or the model, and no software of ours will help. Finding out has cost nothing but the phone.

## Part B: unlock and back up (go-ahead)

1. Unlocking **erases the phone**. Before it: the exact factory image for the build is downloaded by the owner, and its checksum checked.
2. Start the test Linux from memory, without its modem service, and read copies of `modemst1`, `modemst2`, `fsg`, `fsc` and `persist` to the Mac. Read each twice and compare.
3. The copies hold the phone's identity. They stay on the owner's Mac, outside the repository, and are never uploaded.
4. Restore stock once, and repeat part A, so that the way back is known to work.

## Part C: the test (go-ahead)

Method: Linux and all programs in one memory-only image, started with `fastboot boot`. NeoSymbian did this on a Pixel 3a XL on 8 November 2026 and made a 3G call with sound ([recipe](https://github.com/NeoSymbian/neohw/tree/0d163000a0cdf5a52bc2b462405b0500b297b306/c1-linux), Apache-2.0).

| Rule | How |
| --- | --- |
| No storage is written | The image contains no program that mounts or writes the phone's storage, and the partitions are set read-only first |
| Radio settings stay as they are | `rmtfs -r -o` works on copies in memory |
| `fastboot boot` may still change slot flags | See [pixel.md](pixel.md#safety-rules). Record them before and after |
| It cannot get stuck | It restarts by itself after 2 hours |
| No emergency calls | 000, 112, 911 and every number the SIM or network lists are blocked in the call script. **Never dialled by hand either** |
| Nothing identifying is kept | IMEI, IMSI, ICCID, numbers and cell ids are masked before a log is saved |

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

## Not known

- Whether the firmware on the owner's phone and the Linux package's firmware must match.
- Whether carrier profiles last when the radio settings live in memory.
- Whether the 3a needs anything different from the 3a XL to make sound.
