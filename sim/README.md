# LittleOS phone simulator

Play with the [virtual phone](../docs/architecture/virtual-phone.md) on a computer. It needs Python 3.10+, QEMU with the `virt-11.1` machine and a prebuilt kernel ELF. It uses only the Python standard library.

```sh
python3 sim/phone.py --image ELF --disk ~/littleos-phone.img
```

A window opens with the phone. The terminal is the network and everyone else: type `help`, then for example `ring +15550100` or `sms +15550100 안녕`. The disk image is created if missing and keeps contacts, messages and settings between runs. Closing the window is like removing the battery.

| Computer | Phone |
| --- | --- |
| Mouse | Touch |
| Digits, arrows, Enter, Backspace | Keypad digits, direction keys, select, delete |
| Esc | Back |
| F1, F2 | Green call key, red end key |
| F3, F4 | Left and right soft keys |
| Keypad `*`, F5 | `*`, `#` |

On a Mac keyboard the F keys may need Fn.

**This is a simulator. It never contacts a network, and calling an emergency number here reaches nobody.** Results are not evidence about a carrier, a modem or a handset.

## Parts

- [gsm.py](gsm.py): SMS coding from the network side, from 3GPP TS 23.038 V18.0.0 and TS 23.040 V18.0.0
- [modem.py](modem.py): AT commands and call, SMS and registration state, from TS 27.007 V18.6.0, TS 27.005 V18.0.0 and [the modem dialogue](../docs/architecture/modem.md)
- [server.py](server.py): the Unix socket, plus delay, splitting, garbling, silence and link loss
- [record.py](record.py): everything the phone did, for tests to assert on
- [console.py](console.py) and [phone.py](phone.py): the prompt and the launcher

The specifications were read as ETSI publications of the same 3GPP versions. No code is shared with the guest.

Run the simulator's own checks from this directory with `python3 -m unittest`.
