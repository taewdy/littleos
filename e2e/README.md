# LittleOS black-box tests

Copy this directory, [sim](../sim/README.md) beside it and a prebuilt ARM64 kernel ELF to a machine with Python 3.10+ and QEMU supporting `virt-11.1`. The tester uses the Python standard library. It never calls Cargo, imports kernel code, reads guest memory or uses guest symbols.

## Run an image

From this directory, supply the image path. For example, after a local kernel release build use

```sh
python3 run.py --image ../kernel/target/aarch64-unknown-none-softfloat/release/littleos-kernel
```

Use `--dataset datasets/boot.json` to select another dataset with the same schema. Use `--results PATH` to choose a log directory. Concurrent runs need separate directories. Each machine gets its own serial, exception and emulator logs under `results/<cpu>-<size>MiB/` by default, with `-phone` added when the phone's devices are attached. A rerun overwrites those logs. QEMU may report signal 15 in qemu.log during normal teardown.

Exit codes are 0 for all cases passing, 1 for a failed case and 2 for invalid arguments or data. The runner continues through remaining machines after a case fails. Run the tester's own checks with `python3 -m unittest discover -s .` from this directory.

## Cold boot scenario

The executable [Python scenario](scenarios/boot.py) follows Given/When/Then. The [JSON dataset](datasets/boot.json) supplies the inputs and the expected bytes independently of the kernel. The following is a human-readable summary.

```gherkin
Scenario: Cold boot announces LittleOS exactly once
  Given a fresh single-core ARM64 machine for each CPU and memory combination
  And each of those both without and with the phone's display, input, disk and modem
  When QEMU loads the supplied ELF directly
  Then the serial output matches the expected line byte for byte
  And no more bytes appear for two seconds
  And QEMU stays running, reporting no exceptions except interrupts and system calls,
    and no guest errors
```

The ten-second timeout includes observation. Missing newlines, a second greeting, a fault, an early exit and a silent hang all fail. Liveness here means the emulator process remains alive during observation. This cannot prove the guest entered a particular instruction or that hardware works.

### Which exceptions are allowed

Until the kernel had interrupts and services, any line in QEMU's exception log failed the run. A working phone now takes interrupts and system calls all the time, so the criterion changed. [exceptions.py](exceptions.py) reads every line and accepts only these complete entries, in the exact format of QEMU 11.1.4:

- an IRQ taken from EL0 or EL1 to EL1
- `svc #0` from EL0 to EL1, the only system call instruction in the kernel ABI
- a return from EL1 to EL0 or EL1

Everything else still fails: aborts and undefined instructions at any level, FIQ, breakpoints, hypervisor calls, a system call made by the kernel itself, device errors and any line not recognised. A service crashing therefore fails the shipped image too, even if the phone recovers. A crash scenario must state how many EL0 faults it expects, and EL1 faults can never be allowed.

QEMU prints an ESR value for interrupts, but it is left over from an earlier exception. The tester ignores it.

[guests.py](guests.py) holds tiny hand-encoded guests that behave well or fail in ten known ways. [test_exceptions.py](test_exceptions.py) runs them in QEMU to show that real faults are still caught.

## Phone scenarios

```sh
python3 run_phone.py --image ELF [--crash-image ELF] [--only dialling] [--match TEXT]
```

A scenario holds the phone as a person would. [handset.py](handset.py) presses keys and touches the screen through QMP, takes a numbered picture at every step, cuts the power and switches on again with the same disk. [person.py](person.py) does the same things by keypad alone or by touch alone, going by the visible layout of the default large text. The [simulator](../sim/README.md) records what the phone did. The clock goes on while the phone is off. Each step also applies the exception and serial criteria above. Pictures and logs go to `results/phone/`.

| Scenario | Requirement | What it shows |
| --- | --- | --- |
| [dialling](scenarios/dialling.py) | TEL-001 | Ordinary and emergency numbers reach the modem in every SIM and network state |
| [calls](scenarios/calls.py) | TEL-001 | Answer, decline, miss, end, be left, lose the network, busy, refused, no answer |
| [busy_modem](scenarios/busy_modem.py) | TEL-001, MSG-001 | Calls while a text is in flight, hanging up that fails, results that come late |
| [outgoing_sms](scenarios/outgoing_sms.py) | MSG-001 | Sent, delivered, failed and retried, in English and Korean, also long |
| [incoming_sms](scenarios/incoming_sms.py) | MSG-001, REL-001 | Every digit of long texts is read from the screen, also with power lost between parts |
| [early_sms](scenarios/early_sms.py) | MSG-001, REL-001 | A text that comes while the phone still opens a new or damaged disk, also a slow one, is shown soon and once. A text sent too early is refused and kept |
| [threads](scenarios/threads.py) | MSG-001 | Numbers that only look alike stay apart |
| [unknown_time](scenarios/unknown_time.py) | MSG-001, LOC-001 | A text stamped before 2020 stays unread on top until a later one comes, also after a power cut. A position without a time is sent without one |
| [contacts](scenarios/contacts.py) | CON-001 | Create, edit, call and delete, with a power cut after each |
| [home_settings](scenarios/home_settings.py), [themes](scenarios/themes.py) | UI-001 | Clock, signal and counts; every setting and appearance lasts |
| [location](scenarios/location.py), [revoking](scenarios/revoking.py) | LOC-001 | Only chosen people, only while it is on, nothing after it stopped |
| [location_interval](scenarios/location_interval.py) | LOC-001 | The next round comes 15 minutes after the first, once, although a contact was added. Takes 17 minutes |
| [damage](scenarios/damage.py) | REL-001 | One flipped bit on the disk loses at most the record it hit |
| [power_cuts](scenarios/power_cuts.py) | REL-001 | Losing power around a save never looks like damage |
| [crash](scenarios/crash.py) | REL-001 | Each service crashes when idle, in a call, sending and sharing |
| [hang](scenarios/hang.py) | REL-001, TEL-001 | Each service stops answering, idle and in a call. One press still ends the call, and only that one |

Calls to emergency numbers go only to the simulator and say nothing about real emergency calling. Nothing here is evidence about hardware.

**A crash scenario needs the separate crash-test image** (`tools/build.py --variant crash`), where a digit on the serial line crashes a service. It expects exactly one EL0 fault. Without `--crash-image` the runner prints `NOT RUN`. A service that panics on its own exits without a processor fault, so the exception log does not show it. Such a restart is noticed only through the screen or the modem.

**A hang scenario needs the crash-test image too.** Digits `5` to `8` make a service loop for ever, which causes no processor fault, so none is allowed. That it really hung is shown by QEMU's log: interrupts find a program at one single address ten times a second, for as long as the limit of that service, and then no more. The modem shows whether it was the phone service, because only that starts its dialogue anew. A case where the press and the hang did not meet fails, because it tested nothing. The runner prints the time from the press to the hang-up at the modem. Its limits are sums of documented times, given in the scenario, and not taken from measurements.

### Known limits

- **A long text may be split, or show one part twice, if power is lost while it arrives.** Coordinator's ruling of 25 December 2026: no text is ever lost, and a duplicate is preferred to a loss, as `docs/architecture/modem.md` says. After an abrupt restart in the middle of a message, `incoming_sms` therefore accepts one leftover incomplete message, marked with "…", that may share one part with the message after it. Until then it accepted only the whole text once. The whole text twice, a part repeated within one message, a missing part, or any repetition without a power cut still fails. The runner notes each case where this happened.

- **A press while the interface itself hangs may be lost**, as [interface.md](../docs/architecture/interface.md) says. `hang` then expects the call to come back to the screen and a second press to end it. The restarted interface reads a lost red key as "lock", so the phone is locked after the call.
- **A text that the person sends while the phone still opens its disk is refused.** Coordinator's ruling of 26 December 2026: that is acceptable, because the phone says so truthfully and keeps the text in its field. `early_sms` tests the words, the kept text and that one more Send works. `busy_modem` therefore waits until the disk is open before it starts. Until then it did not, and could fail on a busy computer. While a very slow disk opens, the interface can also miss the pause between two letters on one key.
- **A call dialled while the phone service is down has to wait**, also one to 000, and so does ending one. Each time the service fails, init waits longer before it starts it again, up to 2 seconds ([service-lifecycle.md](../docs/architecture/service-lifecycle.md)). A service that hangs must also be noticed first, which takes 2 more. `hang` accepts the pause for ending a call. Dialling during it is not tested.
- **Only endless loops of the CPU are caused.** A service that keeps running but never answers a call is covered by the kernel's own tests, not here.

### Reading the screen

Pictures are compared with approved ones in `references/`, leaving out the time of day. A missing one fails. `--approve` saves the current pictures and always exits 1, because approving is not testing. To collect candidates for review:

```sh
python3 run_phone.py --image ELF --approve --references results/candidates
python3 sheet.py results/candidates
```

[sheet.py](sheet.py) joins them into numbered sheets with an index. Look at every one before copying it to `references/`. While collecting, a picture used twice must already match itself. The pictures in `references/` were reviewed by the coordinator on 26 December 2026. They came from builds of 4ae40ab and 0f7a89f, and those of `hang` from e64eb76 and earlier commits of the same branch.

Every picture must also say what the scenario claims, such as "Call ended", and must not say what would be untrue. [words.py](words.py) reads the screen with the text recognition of macOS for that. It applies while collecting too, so a picture of the wrong screen is never saved as a candidate, and an approved wrong picture still fails. On other systems the runner prints `WORDS NOT CHECKED` and collecting is refused.

[reading.py](reading.py) reads the digits of a message from the screen, scrolls through all of it and joins the pages. It learns the digits from a calibration message whose picture is approved like the others. The texts carry numbered words, so lost, repeated or swapped text shows. 

Killing QEMU does not lose writes that the guest forgot to flush. [disk.py](disk.py) therefore records writes with QEMU's blklogwrites driver and rebuilds the disk from flushed ones only.

## Extend coverage

- For another machine, add a distinct CPU name or positive memory size to the JSON arrays. All combinations run. The default matrix has two CPUs, two memory sizes, and runs without and with phone devices. Keep the test of the default matrix in [test_runner.py](test_runner.py) in sync with deliberate coverage changes.
- For a different expected greeting, provide another dataset. Use a trusted image and dataset. Each run allocates the specified guest memory.
- For new behaviours, add a scenario under `scenarios/`, a dataset under `datasets/` and wire it into the runner. Keep process handling in [qemu.py](qemu.py). Define expected results from the specification independently of the implementation.
- For future input sequences, specify the alphabet, initial state, maximum length and time bounds. Enumerate small finite domains. Record any sampling strategy and failing input for larger domains.
