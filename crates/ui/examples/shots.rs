//! Draws screens to PNG files on the host.
//!
//!     cargo run --release -p littleos-ui --example shots -- OUT_DIR [NAME] [--sheets]
//!
//! Writes every scene in both languages, themes and text sizes, or only those
//! whose name contains NAME. `--sheets` writes contact sheets of eight instead.
//! `--cost` prints how long drawing takes on this computer.
#[path = "../tests/phone/mod.rs"]
mod phone;

use std::path::Path;
use std::time::Instant;

use littleos_abi::{InputEvent, notify};
use littleos_proto::*;
use littleos_ui::keys::*;
use phone::*;

type Scene = (&'static str, fn(&mut Phone));

fn open(p: &mut Phone, item: usize) {
    for _ in 0..item {
        p.key(DOWN);
    }
    p.key(SELECT);
}

fn down(p: &mut Phone, times: usize) {
    (0..times).for_each(|_| p.key(DOWN));
}

fn share(p: &mut Phone) {
    p.services.sharing = Sharing {
        enabled: true,
        recipients: vec![1, 3],
        interval_minutes: 60,
        last_tried: Some(NOW - 1500),
        last_sent: Some(NOW - 1500),
    };
    p.app.notified(notify::SHARING_CHANGED);
    p.wait(SECOND);
}

fn ring(p: &mut Phone, call: CallState) {
    p.services.set_call(call);
    p.wait(SECOND);
}

fn talk(to: &mut Phone, down: usize) {
    open(to, 1);
    for _ in 0..down {
        to.key(DOWN);
    }
    to.key(SELECT);
}

/// Changes the end of Dad's number, up to the question.
fn renumber(p: &mut Phone) {
    open(p, 2);
    p.keys(&[DOWN, SELECT, DOWN, DOWN, SELECT]);
    p.keys(&[SELECT, DELETE, 2, SELECT, SELECT]);
}

const SCENES: &[Scene] = &[
    ("no-time-home", |p| p.forget_time(true)),
    ("no-time-lock", |p| {
        p.keys(&[END, UP]);
        p.forget_time(true);
    }),
    ("no-time-phone", |p| {
        open(p, 0);
        p.forget_time(true);
    }),
    ("old-calls", |p| {
        // From an earlier year. Nobody saved the first two.
        let numbers = ["01055500000", "888888888888888", MINA];
        for (call, number) in p.services.calls.iter_mut().zip(numbers) {
            call.number = number.into();
            call.time -= 370 * 86_400;
        }
        p.services.calls.truncate(numbers.len());
        p.app.notified(notify::CALLS_CHANGED);
        p.wait(SECOND);
        open(p, 0);
    }),
    ("no-time-messages", |p| {
        open(p, 1);
        p.forget_time(true);
    }),
    ("no-time-conversation", |p| {
        talk(p, 2);
        p.forget_time(true);
    }),
    ("no-time-zone", |p| {
        open(p, 3);
        let korean = p.services.settings.language == Language::Korean;
        p.pick(if korean { "시간대" } else { "Time zone" });
        p.forget_time(true);
    }),
    ("no-time-location", |p| {
        share(p);
        open(p, 3);
        let korean = p.services.settings.language == Language::Korean;
        p.pick(if korean {
            "위치 공유"
        } else {
            "Location sharing"
        });
        p.forget_time(true);
    }),
    ("no-time-location-failed", |p| {
        p.services.location_fault = Some(Fault::Invalid);
        share(p);
        open(p, 3);
        let korean = p.services.settings.language == Language::Korean;
        p.pick(if korean {
            "위치 공유"
        } else {
            "Location sharing"
        });
        p.forget_time(true);
        p.services.sharing.last_tried = Some(UNKNOWN_TIME + 1);
        p.app.notified(notify::SHARING_CHANGED);
        p.wait(SECOND);
    }),
    ("home", |_| {}),
    ("home-sharing", share),
    ("home-full", |p| {
        p.services.messages_full = true;
        p.app.notified(notify::HEALTH_CHANGED);
        p.wait(SECOND);
    }),
    ("messages-full", |p| {
        p.services.messages_full = true;
        p.app.notified(notify::HEALTH_CHANGED);
        open(p, 1);
    }),
    ("damaged", |p| {
        p.services.recovered = true;
        p.app.notified(notify::HEALTH_CHANGED);
        p.wait(SECOND);
    }),
    ("phone", |p| {
        open(p, 0);
        p.key(DOWN);
    }),
    ("dialler", |p| p.type_keys("01055501234")),
    ("dialler-empty", |p| {
        p.services.network.registration = Registration::NoSim;
        p.app.notified(notify::NETWORK_CHANGED);
        p.wait(SECOND);
        open(p, 0);
        p.key(SELECT);
    }),
    ("messages", |p| {
        open(p, 1);
        p.key(DOWN);
    }),
    ("conversation", |p| {
        talk(p, 2);
        p.type_keys("44 444");
    }),
    ("conversation-failed", |p| {
        talk(p, 2);
        p.key(UP);
    }),
    ("conversation-touch", |p| {
        talk(p, 2);
        let r = p.target(if p.services.settings.language == Language::English {
            "Write a message"
        } else {
            "메시지 입력"
        });
        p.tap_at(r.x + 40, r.y + 20);
        p.type_keys("");
        p.tap_at(180, 470);
        p.tap_at(60, 470);
        p.tap_at(180, 470);
    }),
    ("conversation-named", |p| talk(p, 4)),
    ("pick-contact", |p| {
        open(p, 1);
        p.key(SELECT);
    }),
    ("type-number", |p| {
        open(p, 1);
        p.keys(&[SELECT, SELECT]);
        p.type_keys("049157");
        let r = p.see().focus.unwrap();
        p.tap_at(r.x + 30, r.y + 20);
    }),
    ("contacts", |p| {
        open(p, 2);
        down(p, 3);
    }),
    ("person", |p| {
        open(p, 2);
        down(p, 3);
        p.key(SELECT);
    }),
    ("person-hidden", |p| {
        open(p, 0);
        down(p, 3);
        p.key(SELECT);
    }),
    ("edit-contact", |p| {
        open(p, 2);
        p.key(SELECT);
        p.type_keys("5566");
    }),
    ("edit-contact-touch", |p| {
        open(p, 2);
        p.key(SELECT);
        let r = p.see().focus.unwrap();
        p.tap_at(r.x + 30, r.y + 20);
        p.key(LEFT_SOFT);
        p.tap_at(r.x + 30, r.y + 20);
    }),
    ("edit-contact-error", |p| {
        open(p, 2);
        p.keys(&[SELECT, DOWN, DOWN, SELECT]);
    }),
    ("confirm-delete", |p| {
        open(p, 2);
        down(p, 3);
        p.key(SELECT);
        down(p, 3);
        p.key(SELECT);
    }),
    ("settings", |p| open(p, 3)),
    ("appearance", |p| {
        open(p, 3);
        down(p, 2);
        p.key(SELECT);
    }),
    ("time-zone", |p| {
        open(p, 3);
        down(p, 4);
        p.key(SELECT);
    }),
    ("location-off", |p| {
        open(p, 3);
        down(p, 5);
        p.key(SELECT);
    }),
    ("location-on", |p| {
        share(p);
        open(p, 3);
        down(p, 5);
        p.key(SELECT);
    }),
    ("location-end", |p| {
        share(p);
        open(p, 3);
        down(p, 5);
        p.key(SELECT);
        down(p, 8);
    }),
    ("location-failed", |p| {
        p.services.location_fault = Some(Fault::NoNetwork);
        share(p);
        p.services.sharing.last_sent = Some(NOW - 5100);
        p.app.notified(notify::SHARING_CHANGED);
        p.wait(SECOND);
        open(p, 3);
        down(p, 5);
        p.key(SELECT);
    }),
    ("location-partly", |p| {
        p.services.location_fault = Some(Fault::NoNetwork);
        share(p);
        open(p, 3);
        down(p, 5);
        p.key(SELECT);
    }),
    ("recipients", |p| {
        share(p);
        open(p, 3);
        down(p, 5);
        p.keys(&[SELECT, SELECT, DOWN]);
    }),
    ("confirm-share", |p| {
        open(p, 3);
        down(p, 5);
        p.keys(&[
            SELECT, SELECT, SELECT, DOWN, SELECT, RIGHT_SOFT, DOWN, DOWN, SELECT,
        ]);
    }),
    ("confirm-number", |p| {
        share(p);
        renumber(p);
    }),
    ("confirm-again", |p| {
        share(p);
        renumber(p);
        p.keys(&[UP, SELECT]);
    }),
    ("location-stopped", |p| {
        share(p);
        open(p, 3);
        down(p, 5);
        p.key(SELECT);
        down(p, 8);
        p.keys(&[UP, SELECT]);
    }),
    ("dialing", |p| {
        ring(
            p,
            CallState::Dialing {
                number: MINA.into(),
            },
        )
    }),
    ("dialing-long", |p| {
        ring(
            p,
            CallState::Dialing {
                number: "01055500000".into(),
            },
        );
        p.wait(9 * SECOND);
    }),
    ("ending", |p| {
        let since = p.now;
        ring(
            p,
            CallState::Active {
                number: MINA.into(),
                since,
            },
        );
        p.wait(75 * SECOND);
        p.services.slow_to_end = true;
        p.key(END);
        p.wait(9 * SECOND);
    }),
    ("active-lost", |p| {
        let since = p.now;
        ring(
            p,
            CallState::Active {
                number: MINA.into(),
                since,
            },
        );
        p.wait(5 * SECOND);
        p.services.down.phone = true;
        p.wait(8 * SECOND);
    }),
    ("active-lost-keypad", |p| {
        let since = p.now;
        ring(
            p,
            CallState::Active {
                number: MINA.into(),
                since,
            },
        );
        p.wait(5 * SECOND);
        p.services.down.phone = true;
        p.wait(8 * SECOND);
        p.keys(&[UP, SELECT]);
    }),
    ("ending-lost", |p| {
        let since = p.now;
        ring(
            p,
            CallState::Active {
                number: MINA.into(),
                since,
            },
        );
        p.wait(75 * SECOND);
        p.services.down.phone = true;
        p.key(END);
        p.wait(9 * SECOND);
    }),
    ("not-ended", |p| {
        let since = p.now;
        ring(
            p,
            CallState::Active {
                number: MINA.into(),
                since,
            },
        );
        p.wait(75 * SECOND);
        p.services.down.phone = true;
        p.key(END);
        p.wait(62 * SECOND);
    }),
    ("ringing", |p| {
        ring(
            p,
            CallState::Ringing {
                number: "01055500000".into(),
            },
        )
    }),
    ("incoming", |p| {
        share(p);
        ring(
            p,
            CallState::Incoming {
                number: MINA.into(),
            },
        );
    }),
    ("incoming-locked", |p| {
        p.wait(61 * SECOND);
        ring(
            p,
            CallState::Incoming {
                number: "0491570156".into(),
            },
        );
    }),
    ("active", |p| {
        let since = p.now;
        ring(
            p,
            CallState::Active {
                number: MINA.into(),
                since,
            },
        );
        p.wait(20 * SECOND);
    }),
    ("active-keypad", |p| {
        let since = p.now;
        ring(
            p,
            CallState::Active {
                number: DAD.into(),
                since,
            },
        );
        p.keys(&[DOWN, UP, UP, SELECT]);
        p.type_keys("12#");
    }),
    ("ended", |p| {
        let number = MINA.into();
        ring(
            p,
            CallState::Ended {
                number,
                reason: EndReason::Remote,
                seconds: 372,
            },
        );
    }),
    ("ended-busy", |p| {
        let number = DAD.into();
        ring(
            p,
            CallState::Ended {
                number,
                reason: EndReason::Busy,
                seconds: 0,
            },
        );
    }),
    ("call-failed", |p| {
        p.services.refuse = Some(Fault::NoNetwork);
        p.type_keys("112");
        p.key(CALL);
        p.wait(SECOND);
    }),
    ("lock", |p| {
        p.keys(&[END, UP]);
        p.wait(100 * MS);
        p.events(&[(1, SELECT, 1)]);
        p.wait(350 * MS);
    }),
    ("data-down", |p| {
        p.services.down.data = true;
        open(p, 1);
        p.wait(5 * SECOND);
    }),
    ("send-failed", |p| {
        talk(p, 3);
        p.type_keys("66 555 7777");
        p.services.refuse = Some(Fault::NoNetwork);
        p.keys(&[SELECT, SELECT]);
    }),
];

fn setup(language: Language, theme: Theme, large: bool) -> Phone {
    let mut services = Services::lived_in();
    services.settings = Settings {
        language,
        large_text: large,
        theme,
        clock_24h: language == Language::English,
        utc_offset_minutes: if language == Language::Korean { 540 } else { 0 },
    };
    Phone::new(services)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut plain = args.iter().filter(|a| !a.starts_with("--"));
    let Some(out) = plain.next() else {
        eprintln!("usage: shots OUT_DIR [NAME] [--sheets] [--cost]");
        std::process::exit(2);
    };
    let wanted = plain.next().map_or("", String::as_str);
    std::fs::create_dir_all(out).expect("output directory");
    let sheets = args.iter().any(|a| a == "--sheets");
    if args.iter().any(|a| a == "--cost") {
        return cost();
    }
    for (language, code) in [(Language::English, "en"), (Language::Korean, "ko")] {
        for theme in [Theme::Light, Theme::Dark, Theme::Terminal] {
            for large in [true, false] {
                let look = format!(
                    "{code}-{}-{}",
                    match theme {
                        Theme::Light => "light",
                        Theme::Dark => "dark",
                        Theme::Terminal => "terminal",
                    },
                    if large { "large" } else { "normal" }
                );
                let mut shots = Vec::new();
                for (name, act) in SCENES.iter().filter(|s| s.0.contains(wanted)) {
                    let mut p = setup(language, theme, large);
                    act(&mut p);
                    p.draw();
                    for cut in p.see().cut {
                        println!("{name} {look}: does not fit: {cut}");
                    }
                    if sheets {
                        shots.push(p.pixels);
                    } else {
                        let path = Path::new(out).join(format!("{name}-{look}.png"));
                        save(&path, &p.pixels, WIDTH, HEIGHT);
                    }
                }
                for (i, group) in shots.chunks(8).enumerate() {
                    let (w, h) = (4 * (WIDTH + 10), 2 * (HEIGHT + 10));
                    let mut sheet = vec![0x8080a0; w * h];
                    for (at, shot) in group.iter().enumerate() {
                        let (x, y) = (at % 4 * (WIDTH + 10) + 5, at / 4 * (HEIGHT + 10) + 5);
                        for row in 0..HEIGHT {
                            sheet[(y + row) * w + x..][..WIDTH]
                                .copy_from_slice(&shot[row * WIDTH..][..WIDTH]);
                        }
                    }
                    save(
                        &Path::new(out).join(format!("sheet-{look}-{i}.png")),
                        &sheet,
                        w,
                        h,
                    );
                }
            }
        }
    }
}

fn cost() {
    println!(
        "{:<22}{:>10}{:>12}{:>10}",
        "scene", "whole us", "one key us", "key px %"
    );
    for (name, act) in SCENES {
        let mut p = setup(Language::Korean, Theme::Light, true);
        act(&mut p);
        let time = |p: &mut Phone| {
            let from = Instant::now();
            let dirty = p.draw();
            let area: i64 = dirty.iter().map(|r| r.area()).sum();
            (
                from.elapsed().as_micros(),
                area * 100 / (WIDTH * HEIGHT) as i64,
            )
        };
        p.app.invalidate();
        let whole = time(&mut p).0;
        // Straight to the interface: the test phone draws by itself.
        for value in [1, 0] {
            p.app.input(&[InputEvent {
                kind: 1,
                code: DOWN,
                value,
            }]);
        }
        let (key, area) = time(&mut p);
        println!("{name:<22}{whole:>10}{key:>12}{area:>10}");
    }
}

/// PNG with stored (uncompressed) data, so that no library is needed.
fn save(path: &Path, pixels: &[u32], w: usize, h: usize) {
    let mut raw = Vec::with_capacity((w * 3 + 1) * h);
    for row in pixels.chunks_exact(w) {
        raw.push(0);
        raw.extend(
            row.iter()
                .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]),
        );
    }
    let mut data = vec![0x78, 0x01];
    let mut blocks = raw.chunks(65_535).peekable();
    while let Some(block) = blocks.next() {
        let len = block.len() as u16;
        data.push(blocks.peek().is_none().into());
        data.extend(len.to_le_bytes());
        data.extend((!len).to_le_bytes());
        data.extend(block);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for byte in &raw {
        a = (a + u32::from(*byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    data.extend((b << 16 | a).to_be_bytes());
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |kind: &[u8; 4], body: &[u8]| {
        png.extend((body.len() as u32).to_be_bytes());
        let part = [kind, body].concat();
        png.extend(&part);
        png.extend(crc(&part).to_be_bytes());
    };
    let head = [
        &(w as u32).to_be_bytes()[..],
        &(h as u32).to_be_bytes(),
        &[8, 2, 0, 0, 0],
    ]
    .concat();
    chunk(b"IHDR", &head);
    chunk(b"IDAT", &data);
    chunk(b"IEND", b"");
    std::fs::write(path, png).expect("write image");
}

fn crc(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |c, _| {
            if c & 1 == 1 {
                c >> 1 ^ 0xedb8_8320
            } else {
                c >> 1
            }
        })
    })
}
