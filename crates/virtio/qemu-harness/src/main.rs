//! Bare-metal program that exercises the virtio drivers on real QEMU devices.
//! `run.py` drives it through the modem port and checks the host side.
#![no_std]
#![no_main]

mod platform;

use core::panic::PanicInfo;
use littleos_virtio::block::{self, Block};
use littleos_virtio::gpu::{self, Gpu, Rect};
use littleos_virtio::input::{self, Input, Kind};
use littleos_virtio::serial::{self, Serial};
use littleos_virtio::{DeviceType, Dma, Error, probe};
use platform::{Fence, Interrupts, Memory, Region, Registers};

static BLOCK: Region<{ block::DMA_BYTES }> = Region::new();
static GPU: Region<{ gpu::DMA_BYTES }> = Region::new();
static INPUT: [Region<{ input::DMA_BYTES }>; 2] = [Region::new(), Region::new()];
static SERIAL: Region<{ serial::DMA_BYTES }> = Region::new();
static FRAMEBUFFER: Region<{ gpu::FRAMEBUFFER_BYTES }> = Region::new();

type Disk = Block<Registers, Memory, Fence>;
type Modem = Serial<Registers, Memory, Fence>;

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    say!("PANIC {info}");
    platform::halt()
}

fn fill(rect: Rect, colour: u32) {
    let mut memory = FRAMEBUFFER.memory();
    for y in rect.y..rect.y + rect.height {
        for x in rect.x..rect.x + rect.width {
            let offset = (y * gpu::STRIDE + x * 4) as usize;
            memory.write(offset, &colour.to_le_bytes()).unwrap();
        }
    }
}

const fn rect(x: u32, y: u32, width: u32, height: u32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn pattern(sector: u64, round: u64, out: &mut [u8]) {
    for (index, byte) in out.iter_mut().enumerate() {
        *byte = (sector * 31 + round * 7 + index as u64 + (index as u64 >> 8)) as u8;
    }
}

extern "C" fn main() -> ! {
    platform::start_uart();
    platform::enable_mmu();
    let mut irq = Interrupts::start();

    let (mut gpu, mut disk, mut modem) = (None, None, None);
    let mut inputs = [None, None];
    for slot in 0..32 {
        match probe(&Registers(slot)).unwrap() {
            Some(DeviceType::Gpu) => gpu = Some(slot),
            Some(DeviceType::Block) => disk = Some(slot),
            Some(DeviceType::Serial) => modem = Some(slot),
            Some(DeviceType::Input) => {
                let free = inputs.iter().position(Option::is_none).unwrap();
                let dma = INPUT[free].memory();
                let device =
                    Input::new(Registers(slot), dma, Fence, gpu::WIDTH, gpu::HEIGHT).unwrap();
                let name = core::str::from_utf8(device.name()).unwrap();
                say!(
                    "INPUT {:?} {name:?} {:?} {:?}",
                    device.kind(),
                    device.identity(),
                    device.axes()
                );
                inputs[free] = Some((slot, device));
            }
            Some(DeviceType::Other(id)) => say!("OTHER {id}"),
            None => {}
        }
    }
    let (gpu_slot, disk_slot, modem_slot) = (gpu.unwrap(), disk.unwrap(), modem.unwrap());
    let mut gpu = Gpu::new(
        Registers(gpu_slot),
        GPU.memory(),
        Fence,
        FRAMEBUFFER.address(),
    )
    .unwrap();
    gpu.wait_until_set_up(&mut irq.wait_for(gpu_slot)).unwrap();
    say!("GPU {:?}", gpu.display_info());
    let mut disk = Block::new(Registers(disk_slot), BLOCK.memory(), Fence).unwrap();
    say!(
        "DISK {} flush={} ro={}",
        disk.capacity_sectors(),
        disk.can_flush(),
        disk.read_only()
    );
    let mut modem = Serial::new(Registers(modem_slot), SERIAL.memory(), Fence).unwrap();

    let mut line = [0; 64];
    let mut line_len = 0;
    let mut echo = 0usize;
    let mut spewing = false;
    loop {
        let Some(slot) = irq.next(60) else {
            say!("IDLE");
            continue;
        };
        for (at, device) in inputs.iter_mut().flatten() {
            if *at == slot && device.handle_interrupt().unwrap() {
                let mut events = [input::Event::default(); 5];
                loop {
                    let n = device.read(&mut events).unwrap();
                    for e in &events[..n] {
                        let kind = if device.kind() == Kind::Tablet {
                            't'
                        } else {
                            'k'
                        };
                        say!("EVENT {kind} {} {} {}", e.kind, e.code, e.value);
                    }
                    if n < events.len() {
                        break;
                    }
                }
            }
        }
        if slot == gpu_slot && gpu.handle_interrupt().unwrap().display_changed {
            say!("DISPLAY changed");
        }
        if slot == disk_slot {
            disk.handle_interrupt().unwrap();
        }
        if slot != modem_slot {
            continue;
        }
        let events = modem.handle_interrupt().unwrap();
        if events.changed {
            let (up, lost) = (modem.link_up(), modem.lost_transmit_buffers());
            say!("LINK {up} lost={lost}");
            if !up {
                (line_len, echo, spewing) = (0, 0, false);
                if lost > 0 {
                    modem.restart().unwrap();
                    say!("SERIAL restarted");
                }
            }
        }
        if spewing {
            while modem.write(&[b'z'; 1000]).unwrap() == 1000 {}
        }
        let mut byte = [0; 200];
        loop {
            let want = if echo > 0 { echo.min(byte.len()) } else { 1 };
            let n = modem.read(&mut byte[..want]).unwrap();
            if n == 0 {
                break;
            }
            if echo > 0 {
                echo -= n;
                send(&mut modem, &mut irq, modem_slot, &byte[..n]);
                continue;
            }
            if byte[0] != b'\n' {
                line[line_len] = byte[0];
                line_len += 1;
                continue;
            }
            let command = core::str::from_utf8(&line[..line_len]).unwrap();
            line_len = 0;
            say!("COMMAND {command}");
            let mut words = command.split(' ');
            match words.next().unwrap() {
                "ping" => {}
                "echo" => echo = words.next().unwrap().parse().unwrap(),
                "spew" => {
                    spewing = true;
                    while modem.write(&[b'z'; 1000]).unwrap() == 1000 {}
                    continue;
                }
                "screen1" => {
                    fill(rect(0, 0, 480, 800), 0x0010_2030);
                    fill(rect(0, 0, 240, 400), 0x00ff_0000);
                    fill(rect(240, 0, 240, 400), 0x0000_ff00);
                    fill(rect(0, 400, 240, 400), 0x0000_00ff);
                    fill(rect(479, 799, 1, 1), 0x00ff_ffff);
                    flush(&mut gpu, &mut irq, gpu_slot, rect(0, 0, 480, 800));
                }
                "screen2" => {
                    fill(rect(100, 300, 50, 60), 0x0012_3456);
                    fill(rect(300, 300, 50, 60), 0x00ab_cdef); // not flushed
                    flush(&mut gpu, &mut irq, gpu_slot, rect(100, 300, 50, 60));
                }
                "flushes" => {
                    for i in 0..40_000 {
                        flush(&mut gpu, &mut irq, gpu_slot, rect(i % 480, i % 800, 1, 1));
                    }
                }
                "disk" => disk_check(&mut disk, &mut irq, disk_slot),
                "wrap" => disk_wrap(&mut disk, &mut irq, disk_slot),
                "restart" => {
                    disk.restart().unwrap();
                    gpu.restart().unwrap();
                    for (_, device) in inputs.iter_mut().flatten() {
                        device.restart().unwrap();
                    }
                    say!("RESTARTED irqs={}", irq.taken);
                }
                "reopen" => {
                    modem.restart().unwrap();
                    break;
                }
                other => panic!("unknown command {other}"),
            }
            send(&mut modem, &mut irq, modem_slot, b"done\n");
        }
    }
}

fn send(modem: &mut Modem, irq: &mut Interrupts, slot: u32, mut bytes: &[u8]) {
    use littleos_virtio::Wait;
    loop {
        bytes = &bytes[modem.write(bytes).unwrap()..];
        if bytes.is_empty() {
            return;
        }
        while !modem.handle_interrupt().unwrap().writable {
            assert!(irq.wait_for(slot).wait(), "transmit stalled");
        }
    }
}

fn flush(gpu: &mut Gpu<Registers, Memory, Fence>, irq: &mut Interrupts, slot: u32, area: Rect) {
    gpu.flush_blocking(area, &mut irq.wait_for(slot)).unwrap();
}

/// Reads what the host prepared, writes for the host to check, and meets the
/// injected read error.
fn disk_check(disk: &mut Disk, irq: &mut Interrupts, slot: u32) {
    let mut wait = irq.wait_for(slot);
    static BUFFERS: [Region<65536>; 2] = [Region::new(), Region::new()];
    let token = disk.submit_read(0, 65536).unwrap();
    assert_eq!(disk.poll(token), None);
    let mut sector = [0; 512];
    let mut expected = [0; 512];
    disk.read_blocking(5, &mut sector, &mut wait).unwrap();
    pattern(5, 0, &mut expected);
    assert_eq!(sector, expected);
    while disk.poll(token).is_none() {
        use littleos_virtio::Wait;
        assert!(wait.wait());
        disk.handle_interrupt().unwrap();
    }
    assert_eq!(disk.poll(token), Some(Ok(())));
    for index in 0..128 {
        disk.copy_out(token, index * 512, &mut sector).unwrap();
        pattern(index as u64, 0, &mut expected);
        assert_eq!(sector, expected, "sector {index}");
    }
    disk.release(token);

    let write = disk.begin_write(1000, 65536).unwrap();
    for index in 0..128 {
        pattern(1000 + index, 1, &mut sector);
        BUFFERS[0].memory().write(0, &sector).unwrap();
        disk.append(write, &sector).unwrap();
    }
    disk.commit(write).unwrap();
    while disk.poll(write).is_none() {
        use littleos_virtio::Wait;
        assert!(wait.wait());
        disk.handle_interrupt().unwrap();
    }
    assert_eq!(disk.poll(write), Some(Ok(())));
    disk.release(write);
    let last = disk.capacity_sectors() - 1;
    pattern(last, 1, &mut sector);
    disk.write_blocking(last, &sector, &mut wait).unwrap();
    disk.flush_blocking(&mut wait).unwrap();
    assert_eq!(disk.submit_read(last + 1, 512), Err(Error::OutOfRange));
    let failed = disk.read_blocking(500, &mut sector, &mut wait);
    assert_eq!(failed, Err(Error::Device));
    disk.read_blocking(501, &mut sector, &mut wait).unwrap();
    say!("DISK checked, injected error seen");
}

/// More than one full turn of the ring index with four requests in flight.
fn disk_wrap(disk: &mut Disk, irq: &mut Interrupts, slot: u32) {
    use littleos_virtio::Wait;
    let mut wait = irq.wait_for(slot);
    let mut data = [0; 512];
    let mut expected = [0; 512];
    for round in 0..9_000u64 {
        for reading in [false, true] {
            let tokens: [_; 4] = core::array::from_fn(|i| {
                let sector = 2000 + i as u64;
                if reading {
                    return disk.submit_read(sector, 512).unwrap();
                }
                pattern(sector, round, &mut data);
                let token = disk.begin_write(sector, 512).unwrap();
                disk.append(token, &data).unwrap();
                disk.commit(token).unwrap();
                token
            });
            for (i, token) in tokens.into_iter().enumerate() {
                while disk.poll(token).is_none() {
                    disk.handle_interrupt().unwrap();
                    if disk.poll(token).is_none() {
                        assert!(wait.wait(), "lost interrupt in round {round}");
                    }
                }
                assert_eq!(disk.poll(token), Some(Ok(())));
                if reading {
                    pattern(2000 + i as u64, round, &mut expected);
                    disk.copy_out(token, 0, &mut data).unwrap();
                    assert_eq!(data, expected);
                }
                disk.release(token);
            }
        }
    }
    say!("DISK wrapped");
}
