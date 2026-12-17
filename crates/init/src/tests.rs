use super::*;

#[derive(Debug, PartialEq)]
enum Event {
    Write(String),
    Idle(Result<(), io::ErrorKind>),
}

struct Recorder {
    pid: u32,
    error: Option<io::ErrorKind>,
    events: Vec<Event>,
}

impl BootSystem for Recorder {
    fn process_id(&self) -> u32 {
        self.pid
    }

    fn write_line(&mut self, line: &str) -> io::Result<()> {
        self.events.push(Event::Write(line.to_owned()));
        self.error.map_or(Ok(()), |kind| Err(kind.into()))
    }

    fn idle(&mut self, result: io::Result<()>) {
        self.events.push(Event::Idle(result.map_err(|e| e.kind())));
    }
}

#[test]
fn only_init_can_announce_or_wait() {
    for pid in [0, 2, 42, u32::MAX] {
        let mut system = Recorder {
            pid,
            error: None,
            events: vec![],
        };
        assert_eq!(run(&mut system), ExitCode::FAILURE, "pid {pid}");
        assert!(system.events.is_empty(), "pid {pid}");
    }
}

#[test]
fn init_announces_once_then_waits_even_if_console_fails() {
    for error in [
        None,
        Some(io::ErrorKind::BrokenPipe),
        Some(io::ErrorKind::PermissionDenied),
    ] {
        let mut system = Recorder {
            pid: 1,
            error,
            events: vec![],
        };
        run(&mut system);
        assert_eq!(
            system.events,
            [
                Event::Write("Hello, LittleOS".into()),
                Event::Idle(error.map_or(Ok(()), Err)),
            ]
        );
    }
}

#[test]
fn adapter_reads_the_process_id() {
    assert_eq!(system::Process.process_id(), std::process::id());
}
