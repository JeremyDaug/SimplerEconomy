//! # Palette and Mood
//!
//! The Editorial / Cartographic Print colors, and the mood tone pass that
//! shifts paper, light, fog, and smoke between Upbeat, Neutral, and Grungy.

use bevy::prelude::*;

/// # Hex Color
///
/// An srgb color from a 0xRRGGBB constant.
pub fn hex(rgb: u32) -> Color {
    Color::srgb_u8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

pub const CREAM: u32 = 0xF5F0E4;
pub const INK: u32 = 0x24211D;
pub const TERRACOTTA: u32 = 0xB85C38;
pub const SAGE: u32 = 0x5B7A5E;
pub const SLATE: u32 = 0x4A657A;
pub const OCHRE: u32 = 0xC49234;
pub const PAPER_SHADE: u32 = 0xE6DDC8;
pub const WATER: u32 = 0x9FB3BC;
pub const BRICK: u32 = 0xA8563A;
pub const WOOD: u32 = 0xA9825A;

/// # Mood
///
/// The tone pass over the board.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mood {
    Upbeat,
    #[default]
    Neutral,
    Grungy,
}

impl Mood {
    pub const ALL: [Mood; 3] = [Mood::Upbeat, Mood::Neutral, Mood::Grungy];

    /// # Name
    pub fn name(self) -> &'static str {
        match self {
            Mood::Upbeat => "Upbeat",
            Mood::Neutral => "Neutral",
            Mood::Grungy => "Grungy",
        }
    }

    /// # Next
    ///
    /// The mood after this one, cycling.
    pub fn next(self) -> Mood {
        match self {
            Mood::Upbeat => Mood::Neutral,
            Mood::Neutral => Mood::Grungy,
            Mood::Grungy => Mood::Upbeat,
        }
    }

    /// # Paper
    ///
    /// The board and background paper color for this mood.
    pub fn paper(self) -> Color {
        match self {
            Mood::Upbeat => hex(0xF8F2E2),
            Mood::Neutral => hex(CREAM),
            Mood::Grungy => hex(0xCFC4AC),
        }
    }

    /// # Tint
    ///
    /// Multiplies a base print color toward this mood: brighter and warmer
    /// when upbeat, darker and greyer when grungy.
    pub fn tint(self, base: Color) -> Color {
        let c = base.to_srgba();
        let (gain, grey) = match self {
            Mood::Upbeat => (1.06, 0.0),
            Mood::Neutral => (1.0, 0.0),
            Mood::Grungy => (0.78, 0.35),
        };
        let lum = 0.3 * c.red + 0.59 * c.green + 0.11 * c.blue;
        let mix = |v: f32| ((v * (1.0 - grey) + lum * grey) * gain).clamp(0.0, 1.0);
        Color::srgba(mix(c.red), mix(c.green), mix(c.blue), c.alpha)
    }

    /// # Fog
    ///
    /// Distance fog color for this mood.
    pub fn fog(self) -> Color {
        match self {
            Mood::Upbeat => hex(0xFBF6EA),
            Mood::Neutral => hex(0xEFE8D8),
            Mood::Grungy => hex(0x9C9484),
        }
    }

    /// # Ambient Brightness
    pub fn ambient(self) -> f32 {
        match self {
            Mood::Upbeat => 900.0,
            Mood::Neutral => 650.0,
            Mood::Grungy => 380.0,
        }
    }

    /// # Smoke
    ///
    /// Smoke puff color and how many puffs show, as a density multiplier.
    pub fn smoke(self) -> (Color, f32) {
        match self {
            Mood::Upbeat => (hex(0x8C857A), 0.7),
            Mood::Neutral => (hex(0x5E5952), 1.0),
            Mood::Grungy => (hex(0x2E2B27), 1.5),
        }
    }
}

/// The current mood.
#[derive(Resource, Default, Debug)]
pub struct MoodState(pub Mood);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moods_cycle_and_grungy_is_darker() {
        assert_eq!(Mood::Upbeat.next().next().next(), Mood::Upbeat);
        let base = hex(TERRACOTTA).to_srgba();
        let g = Mood::Grungy.tint(hex(TERRACOTTA)).to_srgba();
        let u = Mood::Upbeat.tint(hex(TERRACOTTA)).to_srgba();
        assert!(g.red + g.green + g.blue < base.red + base.green + base.blue);
        assert!(u.red + u.green + u.blue > base.red + base.green + base.blue);
    }
}
