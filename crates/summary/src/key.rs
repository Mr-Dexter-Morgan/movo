//! A key of a service: never printed, wiped from memory when it is done with.

use zeroize::Zeroizing;

#[derive(Clone, PartialEq, Eq)]
pub struct Key(Zeroizing<String>);

impl Key {
    /// Spaces around it are cut. None: nothing is left, or it has what no key has and no header takes.
    pub fn new(typed: &str) -> Option<Key> {
        let k = typed.trim();
        (!k.is_empty() && k.bytes().all(|b| b.is_ascii_graphic())).then(|| Key(Zeroizing::new(k.into())))
    }

    /// For the header of a request and for Windows' store, nothing else.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("***")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_not_printed_and_only_its_edges_are_cut() {
        let k = Key::new(" \r\nsk-Marker_1\t\n").unwrap();
        assert_eq!((k.expose(), format!("{k:?}"), format!("{:#?}", Some(&k)).contains("Marker")), ("sk-Marker_1", "***".into(), false));
        for bad in ["", "  ", "sk 1", "sk\n1", "sk\u{0}1", "ключ"] {
            assert_eq!(Key::new(bad), None, "{bad:?}");
        }
    }
}
