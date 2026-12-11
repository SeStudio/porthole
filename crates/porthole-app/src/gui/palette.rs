//! Named colours for anonymized members, one each and the same on every client. Plain English
//! names, nothing from any colour vendor's catalogue.

use iced::Color;

pub struct Named {
    pub key: &'static str,
    pub rgb: (u8, u8, u8),
}

/// 48 swatches alternating light and dark so neighbouring slots stay distinct; order only sets slot assignment.
pub const NAMED: [Named; 48] = [
    Named { key: "apple_green", rgb: (141, 182, 0) },
    Named { key: "sky_blue", rgb: (135, 206, 235) },
    Named { key: "coral", rgb: (255, 127, 80) },
    Named { key: "lavender", rgb: (181, 126, 220) },
    Named { key: "amber", rgb: (255, 191, 0) },
    Named { key: "teal", rgb: (0, 128, 128) },
    Named { key: "salmon", rgb: (250, 128, 114) },
    Named { key: "mint", rgb: (152, 255, 152) },
    Named { key: "plum", rgb: (142, 69, 133) },
    Named { key: "peach", rgb: (255, 203, 164) },
    Named { key: "navy", rgb: (52, 72, 140) },
    Named { key: "lime", rgb: (191, 255, 0) },
    Named { key: "crimson", rgb: (220, 20, 60) },
    Named { key: "turquoise", rgb: (64, 224, 208) },
    Named { key: "mustard", rgb: (225, 173, 1) },
    Named { key: "orchid", rgb: (218, 112, 214) },
    Named { key: "olive", rgb: (128, 128, 0) },
    Named { key: "periwinkle", rgb: (204, 204, 255) },
    Named { key: "rust", rgb: (183, 65, 14) },
    Named { key: "aqua", rgb: (0, 255, 255) },
    Named { key: "maroon", rgb: (128, 0, 0) },
    Named { key: "sand", rgb: (194, 178, 128) },
    Named { key: "indigo", rgb: (75, 0, 130) },
    Named { key: "jade", rgb: (0, 168, 107) },
    Named { key: "cherry", rgb: (222, 49, 99) },
    Named { key: "ice_blue", rgb: (176, 224, 230) },
    Named { key: "copper", rgb: (184, 115, 51) },
    Named { key: "violet", rgb: (143, 0, 255) },
    Named { key: "gold", rgb: (212, 175, 55) },
    Named { key: "slate", rgb: (112, 128, 144) },
    Named { key: "rose", rgb: (255, 102, 153) },
    Named { key: "moss", rgb: (138, 154, 91) },
    Named { key: "cobalt", rgb: (0, 71, 171) },
    Named { key: "tangerine", rgb: (242, 133, 0) },
    Named { key: "sage", rgb: (158, 178, 138) },
    Named { key: "magenta", rgb: (255, 0, 144) },
    Named { key: "forest_green", rgb: (34, 139, 34) },
    Named { key: "lilac", rgb: (200, 162, 200) },
    Named { key: "brick", rgb: (156, 68, 48) },
    Named { key: "seafoam", rgb: (159, 226, 191) },
    Named { key: "burgundy", rgb: (128, 0, 32) },
    Named { key: "lemon", rgb: (255, 247, 0) },
    Named { key: "steel_blue", rgb: (70, 130, 180) },
    Named { key: "pumpkin", rgb: (255, 117, 24) },
    Named { key: "pine", rgb: (1, 121, 111) },
    Named { key: "blush", rgb: (222, 93, 131) },
    Named { key: "charcoal", rgb: (54, 69, 79) },
    Named { key: "honey", rgb: (235, 150, 5) },
];

pub fn preferred(steam_id: u64) -> usize {
    (steam_id % NAMED.len() as u64) as usize
}

pub fn color(slot: usize) -> Color {
    let (r, g, b) = NAMED[slot % NAMED.len()].rgb;
    Color::from_rgb8(r, g, b)
}

pub fn name_key(slot: usize) -> String {
    format!("color_{}", NAMED[slot % NAMED.len()].key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_distinct_and_slots_wrap() {
        let mut keys: Vec<&str> = NAMED.iter().map(|n| n.key).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), NAMED.len());
        let mut swatches: Vec<(u8, u8, u8)> = NAMED.iter().map(|n| n.rgb).collect();
        swatches.sort_unstable();
        swatches.dedup();
        assert_eq!(swatches.len(), NAMED.len(), "two slots with one colour would defeat the bar");
        assert_eq!(color(NAMED.len()), color(0));
        assert_eq!(name_key(1), "color_sky_blue");
        assert!(preferred(u64::MAX) < NAMED.len());
    }
}
