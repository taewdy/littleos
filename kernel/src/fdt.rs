//! Reads memory, the interrupt controller, the bootloader's picture and the way to
//! call firmware from a flattened device tree. The blob is untrusted. Layout from Devicetree
//! Specification v0.4, chapters 2, 3 and 5.

use crate::memory::{Map, Problem};
use crate::restart::{self, Conduit};

/// Largest blob a loader may pass (Linux, Documentation/arch/arm64/booting.rst).
pub const MAX_SIZE: usize = 2 << 20;

const MAGIC: u32 = 0xd00d_feed;
const HEADER: usize = 40;

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    let end = at.checked_add(4)?;
    Some(u32::from_be_bytes(bytes.get(at..end)?.try_into().ok()?))
}

/// Size claimed by a blob header, if it is one and fits.
pub fn total_size(header: &[u8]) -> Option<usize> {
    let size = word(header, 4)? as usize;
    (word(header, 0)? == MAGIC && (HEADER..=MAX_SIZE).contains(&size)).then_some(size)
}

/// A property value made of `cells` 32-bit words, most significant first.
fn number(cells: &[u8]) -> u64 {
    cells.chunks_exact(4).fold(0, |n, c| {
        n << 32 | u64::from(u32::from_be_bytes([c[0], c[1], c[2], c[3]]))
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Version {
    V2,
    V3,
}

/// The first interrupt controller found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Controller {
    pub version: Version,
    /// Distributor, then the CPU interface or the redistributors.
    pub bases: [u64; 2],
}

/// The picture a bootloader left. Its address is not read: see the board.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    /// One word for each pixel, blue in the lowest byte.
    pub words: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Tree {
    pub memory: Map,
    pub controller: Option<Controller>,
    pub picture: Option<Picture>,
    /// How to reach the firmware that can restart the machine.
    pub firmware: Option<Conduit>,
}

/// Nodes further down than this are skipped. Nothing we look for is there.
const LEVELS: usize = 6;

/// What has been read of one node.
#[derive(Clone, Copy)]
struct Node<'a> {
    reserved_memory: bool,
    /// How wide addresses and sizes in its children are.
    cells: (usize, usize),
    /// `ranges` is there and empty: children use the same addresses.
    identity: bool,
    reg: Option<&'a [u8]>,
    memory: bool,
    disabled: bool,
    controller: Option<Version>,
    is_picture: bool,
    picture: Picture,
    compatible: &'a [u8],
    method: &'a [u8],
    /// It has had a child, so all its properties must have come.
    closed: bool,
}

const NEW: Node = Node {
    reserved_memory: false,
    cells: (2, 1),
    identity: false,
    reg: None,
    memory: false,
    disabled: false,
    controller: None,
    is_picture: false,
    picture: Picture {
        width: 0,
        height: 0,
        stride: 0,
        words: false,
    },
    compatible: b"",
    method: b"",
    closed: false,
};

impl<'a> Node<'a> {
    fn property(&mut self, name: &[u8], value: &'a [u8]) -> Option<()> {
        let word = |value| word(value, 0);
        match name {
            b"#address-cells" => self.cells.0 = word(value)? as usize,
            b"#size-cells" => self.cells.1 = word(value)? as usize,
            b"ranges" => self.identity = value.is_empty(),
            b"reg" => self.reg = Some(value),
            b"device_type" => self.memory = value == b"memory\0",
            b"status" => self.disabled = !matches!(value, b"okay\0" | b"ok\0"),
            b"method" => self.method = value,
            b"compatible" => {
                self.compatible = value;
                for one in value.split(|&byte| byte == 0) {
                    match one {
                        b"arm,gic-v3" => self.controller = Some(Version::V3),
                        b"arm,cortex-a15-gic" | b"arm,gic-400" => {
                            self.controller = Some(Version::V2)
                        }
                        b"simple-framebuffer" => self.is_picture = true,
                        _ => {}
                    }
                }
            }
            // Other nodes use these names for something else, of any length.
            b"width" => self.picture.width = word(value).unwrap_or(0),
            b"height" => self.picture.height = word(value).unwrap_or(0),
            b"stride" => self.picture.stride = word(value).unwrap_or(0),
            b"format" => self.picture.words = value == b"a8r8g8b8\0",
            _ => {}
        }
        Some(())
    }
}

/// Base and size of each entry of a `reg` value.
fn entries(
    reg: &[u8],
    (base, size): (usize, usize),
) -> Result<impl Iterator<Item = (u64, u64)>, Problem> {
    if !(1..=2).contains(&base) || !(1..=2).contains(&size) {
        return Err(Problem::Cells);
    }
    if !reg.len().is_multiple_of((base + size) * 4) {
        return Err(Problem::Malformed);
    }
    let split = move |entry: &[u8]| (number(&entry[..base * 4]), number(&entry[base * 4..]));
    Ok(reg.chunks_exact((base + size) * 4).map(split))
}

impl Tree {
    /// Use a finished node, `depth` levels down. The root is at 1.
    fn take(&mut self, depth: usize, node: &Node, parent: &Node) -> Result<(), Problem> {
        let reg = node.reg.unwrap_or_default();
        if depth == 2 && node.memory && !node.disabled {
            for (base, size) in entries(reg, parent.cells)? {
                self.memory.add_bank(base, size)?;
            }
        }
        if parent.reserved_memory {
            // Also if it is disabled: better to lose memory than to touch it.
            // Without `reg` it only asks for memory, for a driver we lack.
            if !parent.identity {
                return Err(Problem::Translated);
            }
            for (base, size) in entries(reg, parent.cells)? {
                self.memory.reserve(base, size)?;
            }
        }
        if let Some(version) = node.controller
            && self.controller.is_none()
        {
            let mut bases = [0; 2];
            for (to, (base, _)) in bases.iter_mut().zip(entries(reg, parent.cells)?) {
                *to = base;
            }
            self.controller = Some(Controller { version, bases });
        }
        if node.is_picture && self.picture.is_none() {
            self.picture = Some(node.picture);
        }
        if depth == 2 && !node.disabled && self.firmware.is_none() {
            self.firmware = restart::conduit(node.compatible, node.method);
        }
        Ok(())
    }
}

/// Read the whole tree.
pub fn read(blob: &[u8]) -> Result<Tree, Problem> {
    let size = total_size(blob).ok_or(Problem::NotATree)?;
    let blob = blob.get(..size).ok_or(Problem::NotATree)?;
    let mut tree = Tree::default();
    reserve_list(blob, &mut tree.memory)?;
    nodes(blob, &mut tree)?;
    Ok(tree)
}

/// The list of reservations in front of the tree, which ends with zeros.
fn reserve_list(blob: &[u8], memory: &mut Map) -> Result<(), Problem> {
    let mut at = word(blob, 16).ok_or(Problem::Malformed)? as usize;
    loop {
        let entry = blob.get(at..).and_then(|rest| rest.first_chunk::<16>());
        let entry = entry.ok_or(Problem::Malformed)?;
        let (base, size) = (number(&entry[..8]), number(&entry[8..]));
        if (base, size) == (0, 0) {
            return Ok(());
        }
        memory.reserve(base, size)?;
        at += 16;
    }
}

fn nodes(blob: &[u8], tree: &mut Tree) -> Result<(), Problem> {
    const BAD: Problem = Problem::Malformed;
    let strings = word(blob, 12).and_then(|at| blob.get(at as usize..));
    let strings = strings.ok_or(BAD)?;
    let mut at = word(blob, 8).ok_or(BAD)? as usize;
    // The parent of the root comes first. All offsets stay far below overflow:
    // a value is inside the blob, which is at most 2 MiB.
    let mut levels = [NEW; LEVELS + 1];
    let mut depth = 0;
    loop {
        let token = word(blob, at).ok_or(BAD)?;
        at += 4;
        match token {
            1 => {
                let rest = blob.get(at..).ok_or(BAD)?;
                let len = rest.iter().position(|&byte| byte == 0).ok_or(BAD)?;
                at = (at + len + 1).next_multiple_of(4);
                if let Some(parent) = levels.get_mut(depth) {
                    // One root only.
                    if depth == 0 && parent.closed {
                        return Err(BAD);
                    }
                    parent.closed = true;
                }
                depth += 1;
                if let Some(node) = levels.get_mut(depth) {
                    *node = NEW;
                    node.reserved_memory = depth == 2 && &rest[..len] == b"reserved-memory";
                }
            }
            2 => {
                if depth == 0 {
                    return Err(BAD);
                }
                if let Some(node) = levels.get(depth) {
                    tree.take(depth, node, &levels[depth - 1])?;
                }
                depth -= 1;
            }
            3 => {
                let len = word(blob, at).ok_or(BAD)? as usize;
                let name = word(blob, at + 4).and_then(|from| strings.get(from as usize..));
                let name = name.ok_or(BAD)?;
                let end = name.iter().position(|&byte| byte == 0).ok_or(BAD)?;
                let rest = blob.get(at + 8..).ok_or(BAD)?;
                let value = rest.get(..len).ok_or(BAD)?;
                at = (at + 8 + len).next_multiple_of(4);
                if let Some(node) = levels.get_mut(depth) {
                    // What a child needs to know of its parent comes before it.
                    if depth == 0 || node.closed {
                        return Err(BAD);
                    }
                    node.property(&name[..end], value).ok_or(BAD)?;
                }
            }
            4 => {}
            9 if depth == 0 && levels[0].closed => return Ok(()),
            _ => return Err(BAD),
        }
    }
}

#[cfg(test)]
mod tests;
