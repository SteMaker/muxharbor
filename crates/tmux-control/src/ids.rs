//! Typed tmux object identifiers: `$1` (session), `@2` (window), `%3` (pane).

use std::fmt;

macro_rules! id_type {
    ($name:ident, $sigil:literal) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(pub u32);

        impl $name {
            /// Parse from tmux notation, e.g. `"%3"`. Returns `None` on mismatch.
            pub fn parse(s: &str) -> Option<Self> {
                s.strip_prefix($sigil)?.parse().ok().map(Self)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!($sigil, "{}"), self.0)
            }
        }
    };
}

id_type!(SessionId, "$");
id_type!(WindowId, "@");
id_type!(PaneId, "%");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        assert_eq!(PaneId::parse("%12"), Some(PaneId(12)));
        assert_eq!(WindowId::parse("@0").unwrap().to_string(), "@0");
        assert_eq!(SessionId::parse("$7").unwrap().to_string(), "$7");
        assert_eq!(PaneId::parse("@1"), None);
        assert_eq!(PaneId::parse("%x"), None);
    }
}
