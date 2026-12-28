//! How a computer is drawn and called in Flare (2026-12-26): the icon a person picks for it, in place of its system's
//! logo, and the change of a linked machine's name. Pure.

use flare_tabs::tabs::Os;

use crate::machines::Machine;
use crate::menus_ui;

/// An icon for a computer: a system's logo (filled), or a device (a line icon).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComputerIcon {
    Windows,
    Apple,
    Linux,
    Desktop,
    Laptop,
    MiniPc,
    Server,
    Cloud,
    Home,
}

/// The icon number of a computer whose system is not known: nothing is drawn.
pub const NO_ICON: i32 = 3;

impl ComputerIcon {
    /// In the order of the "Change icon" list.
    pub const ALL: [Self; 9] = [
        Self::Windows,
        Self::Apple,
        Self::Linux,
        Self::Desktop,
        Self::Laptop,
        Self::MiniPc,
        Self::Server,
        Self::Cloud,
        Self::Home,
    ];

    /// The word it is saved as, which is also what `MachineLogo` (ui/machine_logo.slint) takes.
    pub fn word(self) -> &'static str {
        match self {
            Self::Windows => "pc",
            Self::Apple => "mac",
            Self::Linux => "linux",
            Self::Desktop => "desktop",
            Self::Laptop => "laptop",
            Self::MiniPc => "mini",
            Self::Server => "server",
            Self::Cloud => "cloud",
            Self::Home => "home",
        }
    }

    /// Any other word is no pick: the icon is automatic.
    pub fn parse(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|i| i.word() == word)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Windows => "Windows",
            Self::Apple => "Apple",
            Self::Linux => "Linux",
            Self::Desktop => "Desktop",
            Self::Laptop => "Laptop",
            Self::MiniPc => "Mini PC",
            Self::Server => "Server",
            Self::Cloud => "Cloud",
            Self::Home => "Home",
        }
    }

    pub fn glyph(self) -> &'static str {
        match self {
            Self::Windows => menus_ui::GLYPH_LOGO_PC,
            Self::Apple => menus_ui::GLYPH_LOGO_MAC,
            Self::Linux => menus_ui::GLYPH_LOGO_LINUX,
            Self::Desktop => menus_ui::GLYPH_DESKTOP,
            Self::Laptop => menus_ui::GLYPH_LAPTOP,
            Self::MiniPc => menus_ui::GLYPH_MINI_PC,
            Self::Server => menus_ui::GLYPH_SERVER,
            Self::Cloud => menus_ui::GLYPH_CLOUD,
            Self::Home => menus_ui::GLYPH_HOME,
        }
    }

    /// A system's logo is filled; a device is drawn in lines.
    pub fn is_logo(self) -> bool {
        matches!(self, Self::Windows | Self::Apple | Self::Linux)
    }

    /// The number the sidebar's rows carry (`MachineLogos.word` in ui/machine_logo.slint): 0 is no computer to tell,
    /// [`NO_ICON`] one with nothing to draw.
    pub fn code(self) -> i32 {
        match self {
            Self::Apple => 1,
            Self::Windows => 2,
            Self::Linux => 4,
            Self::Desktop => 5,
            Self::Laptop => 6,
            Self::MiniPc => 7,
            Self::Server => 8,
            Self::Cloud => 9,
            Self::Home => 10,
        }
    }

    /// The logo of a system.
    pub fn of_system(kind: Option<Os>) -> Option<Self> {
        kind.map(|k| match k {
            Os::Mac => Self::Apple,
            Os::Pc => Self::Windows,
        })
    }
}

/// The number of an icon that may be none.
pub fn code_of(icon: Option<ComputerIcon>) -> i32 {
    icon.map_or(NO_ICON, ComputerIcon::code)
}

/// The word of an icon that may be none.
pub fn word_of(icon: Option<ComputerIcon>) -> &'static str {
    icon.map_or("", ComputerIcon::word)
}

/// What the menu of a computer's header changes on a linked machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MachineEdit {
    /// The name typed; an empty one gives the computer's own name back.
    Name(String),
    /// None: automatic, the system's logo.
    Icon(Option<ComputerIcon>),
}

impl MachineEdit {
    pub fn apply(&self, m: &mut Machine) {
        match self {
            Self::Icon(icon) => m.icon = *icon,
            Self::Name(typed) => {
                let own = m.own_name.take().unwrap_or_else(|| m.name.clone());
                let typed = crate::pairing::clean_name(typed);
                if typed.is_empty() || typed == own {
                    m.name = own;
                } else {
                    m.name = typed;
                    m.own_name = Some(own);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_has_a_word_a_number_and_a_glyph_of_its_own() {
        let mut codes = Vec::new();
        for i in ComputerIcon::ALL {
            assert_eq!(ComputerIcon::parse(i.word()), Some(i));
            assert!(!menus_ui::glyph_path(i.glyph()).is_empty(), "{i:?}");
            assert!(i.code() > 0 && i.code() != NO_ICON);
            codes.push(i.code());
        }
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.len(), ComputerIcon::ALL.len());
        assert_eq!(ComputerIcon::parse(""), None);
        assert_eq!(ComputerIcon::parse("toaster"), None);
    }

    #[test]
    fn a_new_name_keeps_the_computers_own_one_to_go_back_to() {
        let mut m = Machine {
            name: "Mac-Mini".into(),
            ..Machine::default()
        };
        let name = |m: &mut Machine, n: &str| MachineEdit::Name(n.into()).apply(m);
        name(&mut m, "  Studio\n ");
        assert_eq!(
            (m.name.as_str(), m.own_name.as_deref()),
            ("Studio", Some("Mac-Mini"))
        );
        name(&mut m, "Attic");
        assert_eq!(
            (m.name.as_str(), m.own_name.as_deref()),
            ("Attic", Some("Mac-Mini"))
        );
        name(&mut m, " ");
        assert_eq!((m.name.as_str(), m.own_name.as_deref()), ("Mac-Mini", None));
        name(&mut m, "Mac-Mini");
        assert_eq!(m.own_name, None);
    }
}
