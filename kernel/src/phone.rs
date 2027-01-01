//! Facts about the Pixel 3a that also the tests on other boards use. Sources are
//! in docs/architecture/pixel-kernel.md.

use crate::screen::Screen;

/// Start and size of memory that belongs to firmware, whatever a device tree
/// says: the hypervisor and boot code, secure firmware, secure applications.
pub const FIRMWARE: [(u64, u64); 3] = [
    (0x8570_0000, 0x80_0000),
    (0x85fc_0000, 0x2f4_0000),
    (0x9e40_0000, 0x140_0000),
];

/// Memory the bootloader's picture may use.
pub const PICTURE: (u64, u64) = (0x9c00_0000, 0x240_0000);

/// The picture itself: `a8r8g8b8`.
pub const SCREEN: Screen = Screen {
    address: PICTURE.0,
    width: 1080,
    height: 2220,
    stride: 1080 * 4,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frames::FRAME;
    use crate::memory::Map;

    /// The regions of docs/architecture/pixel-kernel.md, section 3.
    #[test]
    fn firmware_and_picture_are_out_of_reach_without_any_help_from_the_tree() {
        let mut map = Map::default();
        map.add_bank(0x8000_0000, 0x1_0000_0000).unwrap();
        for (base, size) in FIRMWARE.into_iter().chain([PICTURE]) {
            assert!((base | size).is_multiple_of(FRAME));
            map.reserve(base, size).unwrap();
        }
        for (start, end) in [
            (0x8570_0000_u64, 0x85f0_0000_u64),
            (0x85fc_0000, 0x88f0_0000),
            (0x9c00_0000, 0x9e40_0000),
            (0x9e40_0000, 0x9f80_0000),
        ] {
            assert!(!map.usable().any(|r| r.start < end && start < r.end));
        }
        assert!(SCREEN.bytes().end <= PICTURE.0 + PICTURE.1);
        // Whole frames, so that nothing beside it is mapped with it.
        assert!(SCREEN.address.is_multiple_of(FRAME));
        assert!(SCREEN.bytes().end.next_multiple_of(FRAME) <= PICTURE.0 + PICTURE.1);
    }
}
