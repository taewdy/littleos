//! Static authority. The kernel enforces this table; nothing can change it at run time.

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Program {
    Init = 0,
    Data = 1,
    Phone = 2,
    Location = 3,
    Ui = 4,
}

impl Program {
    pub const ALL: [Program; 5] = [
        Program::Init,
        Program::Data,
        Program::Phone,
        Program::Location,
        Program::Ui,
    ];

    pub fn from_raw(raw: u64) -> Option<Program> {
        Self::ALL.into_iter().find(|p| *p as u64 == raw)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub spawn: bool,
    pub block: bool,
    pub port: bool,
    pub display: bool,
    pub input: bool,
    pub may_call: &'static [Program],
    pub may_notify: &'static [Program],
}

const NONE: Manifest = Manifest {
    spawn: false,
    block: false,
    port: false,
    display: false,
    input: false,
    may_call: &[],
    may_notify: &[],
};

pub const fn manifest(program: Program) -> Manifest {
    match program {
        Program::Init => Manifest {
            spawn: true,
            ..NONE
        },
        Program::Data => Manifest {
            block: true,
            may_notify: &[Program::Phone, Program::Location, Program::Ui],
            ..NONE
        },
        Program::Phone => Manifest {
            port: true,
            may_call: &[Program::Data],
            may_notify: &[Program::Location, Program::Ui],
            ..NONE
        },
        Program::Location => Manifest {
            may_call: &[Program::Data, Program::Phone],
            may_notify: &[Program::Ui],
            ..NONE
        },
        Program::Ui => Manifest {
            display: true,
            input: true,
            may_call: &[Program::Data, Program::Phone, Program::Location],
            ..NONE
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Program, manifest};

    /// Calls only go to lower-numbered programs, so no cycle can form.
    #[test]
    fn call_graph_is_acyclic() {
        for program in Program::ALL {
            for callee in manifest(program).may_call {
                assert!((*callee as u32) < program as u32);
            }
        }
    }

    #[test]
    fn each_device_has_at_most_one_owner() {
        let count = |f: fn(super::Manifest) -> bool| {
            Program::ALL.into_iter().filter(|p| f(manifest(*p))).count()
        };
        assert_eq!(count(|m| m.spawn), 1);
        assert_eq!(count(|m| m.block), 1);
        assert_eq!(count(|m| m.port), 1);
        assert_eq!(count(|m| m.display), 1);
        assert_eq!(count(|m| m.input), 1);
    }
}
