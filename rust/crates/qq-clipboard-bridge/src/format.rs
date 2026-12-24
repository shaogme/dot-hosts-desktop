use std::{fmt::Write, str::from_utf8};

const PRIVATE_PREFIX: &str = "application/x-qq-x11-target;hex=";

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum SelectionTarget {
    Targets,
    Timestamp,
    Data(String),
}

impl SelectionTarget {
    pub(super) fn from_x11_name(name: &str) -> Option<Self> {
        match name {
            "TARGETS" => Some(Self::Targets),
            "TIMESTAMP" => Some(Self::Timestamp),
            "ATOM_PAIR" | "DELETE" | "INCR" | "MULTIPLE" | "SAVE_TARGETS" => None,
            "UTF8_STRING" | "TEXT" => Some(Self::Data("text/plain;charset=utf-8".to_owned())),
            "STRING" => Some(Self::Data("text/plain;charset=iso-8859-1".to_owned())),
            "COMPOUND_TEXT" => Some(Self::Data("text/plain;charset=utf-8".to_owned())),
            "text/plain" => Some(Self::Data("text/plain".to_owned())),
            "text/plain;charset=utf-8" => Some(Self::Data("text/plain;charset=utf-8".to_owned())),
            "text/uri-list" => Some(Self::Data("text/uri-list".to_owned())),
            _ if Self::is_mime(name) => Some(Self::Data(name.to_owned())),
            _ => Self::private_mime(name).map(Self::Data),
        }
    }

    pub(super) fn x11_names_from_mime(mime: &str) -> Vec<String> {
        match mime {
            "text/plain;charset=utf-8" => vec![
                "UTF8_STRING".to_owned(),
                "TEXT".to_owned(),
                "text/plain;charset=utf-8".to_owned(),
            ],
            "text/plain" => vec!["text/plain".to_owned()],
            "text/plain;charset=iso-8859-1" => vec!["STRING".to_owned()],
            "text/uri-list" => vec!["text/uri-list".to_owned()],
            _ => Self::x11_name_from_private_mime(mime)
                .or_else(|| Self::is_mime(mime).then(|| mime.to_owned()))
                .into_iter()
                .collect(),
        }
    }

    pub(super) fn mime_from_x11_name(name: &str) -> Option<String> {
        match Self::from_x11_name(name)? {
            Self::Data(mime) => Some(mime),
            Self::Targets | Self::Timestamp => None,
        }
    }

    pub(super) fn x11_name_from_mime(mime: &str) -> Option<String> {
        Self::x11_names_from_mime(mime).into_iter().next()
    }

    pub(super) fn preferred_mime(target: &str, offered: &[String]) -> Option<String> {
        let preferred = match target {
            "UTF8_STRING" | "TEXT" | "text/plain;charset=utf-8" => {
                ["text/plain;charset=utf-8", "text/plain"]
            }
            "STRING" => ["text/plain;charset=iso-8859-1", "text/plain;charset=utf-8"],
            "text/plain" => ["text/plain", "text/plain;charset=utf-8"],
            "text/uri-list" => ["text/uri-list", "text/uri-list"],
            _ => {
                let requested = Self::mime_from_x11_name(target)?;
                return offered
                    .iter()
                    .find(|candidate| **candidate == requested)
                    .cloned();
            }
        };
        preferred
            .into_iter()
            .find(|mime| offered.iter().any(|candidate| candidate == mime))
            .map(str::to_owned)
    }

    fn private_mime(name: &str) -> Option<String> {
        if name.is_empty() || name.len() > 256 || !name.is_ascii() {
            return None;
        }
        let mut encoded = String::with_capacity(PRIVATE_PREFIX.len() + name.len() * 2);
        encoded.push_str(PRIVATE_PREFIX);
        for byte in name.bytes() {
            write!(encoded, "{byte:02x}").ok()?;
        }
        Some(encoded)
    }

    fn is_mime(value: &str) -> bool {
        value.len() <= 256
            && value.is_ascii()
            && !value
                .bytes()
                .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control())
            && value.split_once('/').is_some_and(|(kind, subtype)| {
                !kind.is_empty() && !subtype.is_empty() && !subtype.contains('/')
            })
    }

    fn x11_name_from_private_mime(mime: &str) -> Option<String> {
        let encoded = mime.strip_prefix(PRIVATE_PREFIX)?;
        if encoded.is_empty() || encoded.len() % 2 != 0 || encoded.len() > 512 {
            return None;
        }
        let mut name = Vec::with_capacity(encoded.len() / 2);
        for pair in encoded.as_bytes().chunks(2) {
            let digits = from_utf8(pair).ok()?;
            name.push(u8::from_str_radix(digits, 16).ok()?);
        }
        let name = String::from_utf8(name).ok()?;
        (name.is_ascii() && !name.is_empty()).then_some(name)
    }
}

#[cfg(test)]
mod tests {
    use super::SelectionTarget;

    #[test]
    fn utf8_aliases_share_the_wayland_mime_type() {
        for target in ["UTF8_STRING", "TEXT", "text/plain;charset=utf-8"] {
            assert_eq!(
                SelectionTarget::mime_from_x11_name(target).as_deref(),
                Some("text/plain;charset=utf-8")
            );
        }
    }

    #[test]
    fn private_targets_round_trip_without_text_conversion() {
        let target = "_QQ_FILECONTENT_0001";
        let mime = SelectionTarget::mime_from_x11_name(target).unwrap();
        assert_ne!(mime, target);
        assert_eq!(
            SelectionTarget::x11_name_from_mime(&mime).as_deref(),
            Some(target)
        );
    }

    #[test]
    fn control_targets_are_not_offered_as_data() {
        assert_eq!(SelectionTarget::mime_from_x11_name("TARGETS"), None);
        assert_eq!(SelectionTarget::mime_from_x11_name("TIMESTAMP"), None);
        assert_eq!(SelectionTarget::mime_from_x11_name("MULTIPLE"), None);
    }

    #[test]
    fn standard_mime_types_keep_their_names() {
        assert_eq!(
            SelectionTarget::x11_name_from_mime("image/png").as_deref(),
            Some("image/png")
        );
        assert_eq!(
            SelectionTarget::mime_from_x11_name("image/png").as_deref(),
            Some("image/png")
        );
        let private = SelectionTarget::mime_from_x11_name("image/png/extra").unwrap();
        assert!(private.starts_with("application/x-qq-x11-target;hex="));
        assert_eq!(
            SelectionTarget::x11_name_from_mime(&private).as_deref(),
            Some("image/png/extra")
        );
    }
}
