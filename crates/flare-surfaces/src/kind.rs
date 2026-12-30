//! The kinds of panel. `image`, `text`, `web`, `changes` and `files` are built; the rest are named now so the
//! store can keep them and later stages only add a viewer. `device` (a phone simulator, issue #248, rule 1316) is
//! built since the device panel's PR 4a; the app still treats it as unbuilt where it offers no device source (a
//! release build before PR 4b, Windows), so a `sim/<udid>` target never reaches the file preview.

/// The longest mod id (a folder name under the plugins folder).
const MOD_ID_MAX: usize = 64;

/// What a panel shows.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PanelKind {
    Image,
    Text,
    Web,
    Changes,
    /// A live phone simulator, target `sim/<udid>` (the `flare-device` crate; Slint kind 5 once built).
    Device,
    /// The files of the tab's folder (`files.rs`), target `files`.
    Files,
    /// Claude's plan while it waits for an answer (issue #498), target `plan`. Never read back from a store: after a
    /// restart there is no plan to show.
    Plan,
    /// A panel a mod provides: `mod:<id>`.
    Mod(String),
}

impl PanelKind {
    /// The name stored in `panels.json` and used on the control channel.
    pub fn name(&self) -> String {
        match self {
            PanelKind::Image => "image".into(),
            PanelKind::Text => "text".into(),
            PanelKind::Web => "web".into(),
            PanelKind::Changes => "changes".into(),
            PanelKind::Device => "device".into(),
            PanelKind::Files => "files".into(),
            PanelKind::Plan => "plan".into(),
            PanelKind::Mod(id) => format!("mod:{id}"),
        }
    }

    /// The kind a stored name means, or None for a name this build does not know (rule 40: the
    /// panel is dropped on load, never guessed at).
    pub fn parse(s: &str) -> Option<PanelKind> {
        Some(match s {
            "image" => PanelKind::Image,
            "text" => PanelKind::Text,
            "web" => PanelKind::Web,
            "changes" => PanelKind::Changes,
            "device" => PanelKind::Device,
            "files" => PanelKind::Files,
            other => {
                let id = other.strip_prefix("mod:")?;
                if !valid_mod_id(id) {
                    return None;
                }
                PanelKind::Mod(id.to_string())
            }
        })
    }

    /// True for the kinds drawn by Slint itself (the others are web content).
    pub fn is_native(&self) -> bool {
        !matches!(self, PanelKind::Web | PanelKind::Mod(_))
    }

    /// True for the kinds this build can draw. A stored panel of another kind is kept in the file
    /// but not shown until a later stage builds its viewer. `Device` is built (device panel PR 4a); its target is
    /// checked by its shape alone (`flare_device::target::target_ok`), never as a file.
    pub fn is_built(&self) -> bool {
        matches!(
            self,
            PanelKind::Image
                | PanelKind::Text
                | PanelKind::Web
                | PanelKind::Changes
                | PanelKind::Device
                | PanelKind::Files
                | PanelKind::Plan
        )
    }

    /// True for the panel that shows the agent's conversation (stage 6, Changes): it reads no file, its content
    /// comes from the transcript tracker, and its target is only the kind's own name.
    pub fn is_convo(&self) -> bool {
        matches!(self, PanelKind::Changes)
    }

    /// The target a conversation panel stores (a target is never empty): its own name, otherwise None.
    pub fn convo_target(&self) -> Option<&'static str> {
        match self {
            PanelKind::Changes => Some("changes"),
            _ => None,
        }
    }

    /// The target a panel that shows no file stores: the kind's own name (Changes, Files), otherwise None.
    pub fn fixed_target(&self) -> Option<&'static str> {
        match self {
            PanelKind::Files => Some("files"),
            PanelKind::Plan => Some("plan"),
            _ => self.convo_target(),
        }
    }
}

/// A mod id: 1 to 64 of a-z, 0-9, `-` and `_`.
pub fn valid_mod_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MOD_ID_MAX
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_round_trips_through_its_name() {
        let all = [
            PanelKind::Image,
            PanelKind::Text,
            PanelKind::Web,
            PanelKind::Changes,
            PanelKind::Device,
            PanelKind::Files,
            PanelKind::Mod("notes".into()),
        ];
        for k in all {
            assert_eq!(PanelKind::parse(&k.name()), Some(k));
        }
    }

    #[test]
    fn an_unknown_kind_is_none() {
        for s in [
            "",
            "Image",
            "video",
            // The agent board was removed (2026-10-22): a stored one reads as unknown and is dropped.
            "board",
            // The Tasks panel was removed (2026-10-26): a stored one reads as unknown and is dropped.
            "tasks",
            "mod",
            "mod:",
            "mod:Bad Id",
            "mod:a/b",
            "mod:\u{e9}",
        ] {
            assert_eq!(PanelKind::parse(s), None, "{s:?}");
        }
        assert_eq!(PanelKind::parse(&format!("mod:{}", "a".repeat(65))), None);
        assert!(PanelKind::parse(&format!("mod:{}", "a".repeat(64))).is_some());
    }

    #[test]
    fn the_built_kinds_are_known_and_web_and_mods_are_not_native() {
        assert!(PanelKind::Image.is_built() && PanelKind::Text.is_built());
        assert!(PanelKind::Web.is_built());
        assert!(PanelKind::Changes.is_built());
        assert!(!PanelKind::Mod("x".into()).is_built());
        assert_eq!(PanelKind::Changes.fixed_target(), Some("changes"));
        assert_eq!(PanelKind::Web.fixed_target(), None);
        assert!(PanelKind::Files.is_built() && PanelKind::Files.is_native());
        assert_eq!(PanelKind::Files.fixed_target(), Some("files"));
        // Not a conversation: that would start a transcript tracker.
        assert!(!PanelKind::Files.is_convo());
        assert_eq!(PanelKind::Files.convo_target(), None);
        assert!(PanelKind::Changes.is_native() && !PanelKind::Web.is_native());
        assert!(PanelKind::Changes.is_convo());
        assert!(!PanelKind::Text.is_convo());
        assert_eq!(PanelKind::Changes.convo_target(), Some("changes"));
        assert_eq!(PanelKind::Web.convo_target(), None);
        assert!(!PanelKind::Mod("x".into()).is_native());
    }

    #[test]
    fn device_round_trips_by_name() {
        assert_eq!(PanelKind::Device.name(), "device");
        assert_eq!(PanelKind::parse("device"), Some(PanelKind::Device));
        for s in ["Device", "devices", "device:", "sim", "mod:device:x"] {
            assert_eq!(PanelKind::parse(s), None, "{s:?}");
        }
        // A mod may still be called device: it is a mod, not the device panel.
        assert_eq!(
            PanelKind::parse("mod:device"),
            Some(PanelKind::Mod("device".into()))
        );
    }

    #[test]
    fn device_is_built_and_native() {
        // Built since the device panel's PR 4a (rule 1316).
        assert!(PanelKind::Device.is_built());
        assert!(
            PanelKind::Device.is_native(),
            "drawn by Slint, not web content"
        );
        assert!(!PanelKind::Device.is_convo());
        assert_eq!(
            PanelKind::Device.fixed_target(),
            None,
            "its target is the device"
        );
    }
}
