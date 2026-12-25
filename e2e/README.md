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

Everything else still fails: aborts and undefined instructions at any level, FIQ, breakpoints, hypervisor calls, a system call made by the kernel itself, device errors and any line not recognised. A service crashing therefore fails the shipped image too, even if the phone recovers. A future crash scenario must state how many EL0 faults it expects, and EL1 faults can never be allowed.

QEMU prints an ESR value for interrupts, but it is left over from an earlier exception. The tester ignores it.

[guests.py](guests.py) holds tiny hand-encoded guests that behave well or fail in ten known ways. [test_exceptions.py](test_exceptions.py) runs them in QEMU to show that real faults are still caught.

## Phone scenarios

```sh
python3 run_phone.py --image ELF [--only dialling] [--match TEXT]
```

A scenario holds the phone as a person would. [handset.py](handset.py) presses keys and touches the screen through QMP, takes a numbered picture at every step, cuts the power and switches on again with the same disk. The [simulator](../sim/README.md) records what the phone did. The clock is fixed so that pictures repeat. Each step also applies the exception and serial criteria above. Pictures and logs go to `results/phone/`.

| Scenario | Requirement | Cases |
| --- | --- | --- |
| [dialling](scenarios/dialling.py) | TEL-001 | Ordinary and emergency numbers in every SIM and network state. Each must reach the modem |
| [incoming_sms](scenarios/incoming_sms.py) | MSG-001, REL-001 | Named senders, long, Korean, emoji, reordered and repeated parts, each again with power lost between any two parts |

**These have not yet run on a real phone image.** So far they are checked against a scripted phone, including one that makes known mistakes. Calls to emergency numbers go only to the simulator and say nothing about real emergency calling.

Pictures are compared with approved ones in `references/`. A missing one fails. `--approve` saves the current pictures and always exits 1, because approving is not testing. Look at every picture before committing it.

Killing QEMU does not lose writes that the guest forgot to flush. [disk.py](disk.py) therefore records writes with QEMU's blklogwrites driver and rebuilds the disk from flushed ones only.

## Extend coverage

- For another machine, add a distinct CPU name or positive memory size to the JSON arrays. All combinations run. The default matrix has two CPUs, two memory sizes, and runs without and with phone devices. Keep the test of the default matrix in [test_runner.py](test_runner.py) in sync with deliberate coverage changes.
- For a different expected greeting, provide another dataset. Use a trusted image and dataset. Each run allocates the specified guest memory.
- For new behaviours, add a scenario under `scenarios/`, a dataset under `datasets/` and wire it into the runner. Keep process handling in [qemu.py](qemu.py). Define expected results from the specification independently of the implementation.
- For future input sequences, specify the alphabet, initial state, maximum length and time bounds. Enumerate small finite domains. Record any sampling strategy and failing input for larger domains.
