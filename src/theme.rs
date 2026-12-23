//! Colours and shadows shared by the overlay and the pins; colours are
//! `0xRRGGBB`.

use crate::geometry::px;

pub const ACCENT: u32 = 0x00A0FF;
pub const HANDLE_RING: u32 = 0xFFFFFF;
pub const PANEL: u32 = 0x2C2C2C;
pub const PANEL_EDGE: u32 = 0x545454;
pub const BUTTON_HOVER: u32 = 0x3D3D3D;
pub const BUTTON_PRESSED: u32 = 0x353535;
pub const CLOSE_HOVER: u32 = 0xC42B1C;
pub const CLOSE_PRESSED: u32 = 0xA8241A;
/// The pencil while drawing is on.
pub const ACTIVE: u32 = 0x0067C0;
pub const ACTIVE_HOVER: u32 = 0x1975C5;
pub const ACTIVE_PRESSED: u32 = 0x005499;
/// The width button closest to the pen width.
pub const SELECTED: u32 = 0x555555;
pub const SELECTED_HOVER: u32 = 0x5F5F5F;
/// The thin ring that keeps dark pen colours visible on the panel.
pub const SWATCH_EDGE: u32 = 0x8A8A8A;
pub const TEXT: u32 = 0xF3F3F3;

/// How strong the dark line beside the selection's border is (0 to 1). It
/// keeps the border visible on content of the same colour.
pub const KEYLINE: f32 = 0.45;

/// A soft black shadow behind something. Sizes are in DIPs.
pub struct Shadow {
    /// How far it lies below what casts it.
    pub drop: f32,
    /// How far it reaches past its own edges.
    pub blur: f32,
    /// How strong it is where nothing is faded yet (0 to 1).
    pub opacity: f32,
}

impl Shadow {
    /// How far it can show past what casts it, on any side.
    pub fn reach(&self, scale: f32) -> i32 {
        px(self.drop, scale) + (self.blur * scale).ceil() as i32
    }
}

pub const BAR_SHADOW: Shadow = Shadow {
    drop: 4.0,
    blur: 16.0,
    opacity: 0.4,
};
pub const TIP_SHADOW: Shadow = Shadow {
    drop: 2.0,
    blur: 8.0,
    opacity: 0.35,
};
pub const HANDLE_SHADOW: Shadow = Shadow {
    drop: 0.0,
    blur: 2.0,
    opacity: 0.6,
};
