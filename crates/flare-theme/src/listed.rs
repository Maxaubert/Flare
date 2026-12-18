//! The themes the Appearance page lists (theme menus, rule 1751). The other presets stay loadable: a profile that
//! wears one keeps it, and the menu shows it as the current item until another is picked.

use crate::preset::{presets, Preset};

/// The listed themes, in menu order: Flare first, the dark ones, then the light ones.
pub const LISTED_THEMES: [&str; 8] = [
    "pt-default",
    "pitch",
    "graphite",
    "cinder",
    "tokyonight",
    "catppuccin-mocha",
    "paper",
    "mist",
];

/// Whether the menu lists `id` for everyone.
pub fn is_listed(id: &str) -> bool {
    LISTED_THEMES.contains(&id)
}

/// The presets the menu leaves out, in preset order.
pub fn hidden_presets() -> impl Iterator<Item = &'static Preset> {
    presets().iter().filter(|p| !is_listed(p.id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preset::find_preset;

    #[test]
    fn eight_themes_are_listed_and_each_is_a_preset() {
        let names: Vec<&str> = LISTED_THEMES
            .iter()
            .map(|id| {
                find_preset(id)
                    .unwrap_or_else(|| panic!("{id} is a preset"))
                    .name
            })
            .collect();
        assert_eq!(
            names,
            [
                "Flare",
                "Pitch",
                "Graphite",
                "Cinder",
                "Tokyo Night",
                "Catppuccin",
                "Paper",
                "Mist"
            ]
        );
        assert_eq!(
            hidden_presets().count(),
            presets().len() - LISTED_THEMES.len()
        );
    }
}
