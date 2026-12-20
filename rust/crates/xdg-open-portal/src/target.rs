use std::{
    env,
    ffi::OsString,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Component, PathBuf},
};

pub(super) enum OpenTarget {
    Uri(String),
    LocalPath(PathBuf),
}

pub(super) struct TargetResolver;

impl TargetResolver {
    pub(super) fn parse(argument: OsString) -> Result<OpenTarget, String> {
        let bytes = argument.as_bytes();
        if bytes.contains(&b'\n') || bytes.contains(&b'\r') {
            return Err("URI or path contains a line break".to_owned());
        }
        let Some(scheme_end) = Self::scheme_end(bytes) else {
            return Self::local_path(argument).map(OpenTarget::LocalPath);
        };
        let scheme = &bytes[..scheme_end];
        if scheme.eq_ignore_ascii_case(b"file") {
            return Self::file_uri(&bytes[scheme_end + 1..]).map(OpenTarget::LocalPath);
        }
        let uri =
            String::from_utf8(bytes.to_vec()).map_err(|_| "URI is not valid UTF-8".to_owned())?;
        Ok(OpenTarget::Uri(uri))
    }

    fn scheme_end(bytes: &[u8]) -> Option<usize> {
        let colon = bytes.iter().position(|byte| *byte == b':')?;
        let scheme = &bytes[..colon];
        if scheme.is_empty()
            || !scheme[0].is_ascii_alphabetic()
            || !scheme
                .iter()
                .all(|byte| byte.is_ascii_alphanumeric() || b"+.-".contains(byte))
        {
            return None;
        }
        Some(colon)
    }

    fn local_path(argument: OsString) -> Result<PathBuf, String> {
        let path = PathBuf::from(argument);
        let absolute = if path.is_absolute() {
            path
        } else {
            env::current_dir()
                .map_err(|error| format!("cannot determine current directory: {error}"))?
                .join(path)
        };
        Self::normalize_absolute(absolute)
    }

    fn file_uri(uri: &[u8]) -> Result<PathBuf, String> {
        let (host, encoded_path) = if let Some(authority) = uri.strip_prefix(b"//") {
            let path_start = authority
                .iter()
                .position(|byte| *byte == b'/')
                .unwrap_or(authority.len());
            (&authority[..path_start], &authority[path_start..])
        } else if uri.starts_with(b"/") {
            (&[][..], uri)
        } else {
            return Err("file URI is not an absolute local path".to_owned());
        };
        if !host.is_empty() && !host.eq_ignore_ascii_case(b"localhost") {
            return Err(format!(
                "remote file URI host is not supported: {}",
                String::from_utf8_lossy(host)
            ));
        }
        let path_end = encoded_path
            .iter()
            .position(|byte| *byte == b'?' || *byte == b'#')
            .unwrap_or(encoded_path.len());
        let decoded_path = Self::percent_decode(&encoded_path[..path_end])?;
        if decoded_path.first() != Some(&b'/') {
            return Err("file URI is not an absolute local path".to_owned());
        }
        if decoded_path.contains(&0) {
            return Err("file URI contains a NUL byte".to_owned());
        }
        Self::normalize_absolute(PathBuf::from(OsString::from_vec(decoded_path)))
    }

    fn percent_decode(value: &[u8]) -> Result<Vec<u8>, String> {
        let mut decoded = Vec::with_capacity(value.len());
        let mut index = 0;
        while index < value.len() {
            if value[index] != b'%' {
                decoded.push(value[index]);
                index += 1;
                continue;
            }
            if index + 2 >= value.len() {
                return Err("invalid percent escape in file URI".to_owned());
            }
            let high = Self::hex_value(value[index + 1])
                .ok_or_else(|| "invalid percent escape in file URI".to_owned())?;
            let low = Self::hex_value(value[index + 2])
                .ok_or_else(|| "invalid percent escape in file URI".to_owned())?;
            decoded.push((high << 4) | low);
            index += 3;
        }
        Ok(decoded)
    }

    fn hex_value(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        }
    }

    fn normalize_absolute(path: PathBuf) -> Result<PathBuf, String> {
        let mut normalized = PathBuf::from("/");
        for component in path.components() {
            match component {
                Component::RootDir | Component::CurDir => {}
                Component::ParentDir => {
                    normalized.pop();
                }
                Component::Normal(part) => normalized.push(part),
                Component::Prefix(_) => {
                    return Err("local path has an unsupported prefix".to_owned());
                }
            }
        }
        Ok(normalized)
    }
}

#[cfg(test)]
mod tests {
    use super::{OpenTarget, TargetResolver};
    use std::{
        ffi::OsString,
        os::unix::ffi::{OsStrExt, OsStringExt},
        path::Path,
    };

    #[test]
    fn classifies_non_file_uris_and_canonicalizes_local_paths() {
        assert!(matches!(
            TargetResolver::parse(OsString::from("mailto:user@example.invalid")),
            Ok(OpenTarget::Uri(uri)) if uri == "mailto:user@example.invalid"
        ));
        assert!(matches!(
            TargetResolver::parse(OsString::from("/tmp/a/../b")),
            Ok(OpenTarget::LocalPath(path)) if path == Path::new("/tmp/b")
        ));
    }

    #[test]
    fn decodes_local_file_uris_and_accepts_localhost() {
        assert!(matches!(
            TargetResolver::parse(OsString::from("file:///tmp/a%20b")),
            Ok(OpenTarget::LocalPath(path)) if path == Path::new("/tmp/a b")
        ));
        assert!(matches!(
            TargetResolver::parse(OsString::from("file://LOCALHOST/tmp/file")),
            Ok(OpenTarget::LocalPath(path)) if path == Path::new("/tmp/file")
        ));
    }

    #[test]
    fn rejects_remote_hosts_malformed_escapes_and_line_breaks() {
        assert!(TargetResolver::parse(OsString::from("file://remote/tmp/file")).is_err());
        assert!(TargetResolver::parse(OsString::from("file:///tmp/%Q1")).is_err());
        assert!(TargetResolver::parse(OsString::from("mailto:a\nb")).is_err());
    }

    #[test]
    fn preserves_non_utf8_local_path_bytes() {
        let path = OsString::from_vec(b"/tmp/name-\xff".to_vec());
        assert!(matches!(
            TargetResolver::parse(path),
            Ok(OpenTarget::LocalPath(path)) if path.as_os_str().as_bytes() == b"/tmp/name-\xff"
        ));
    }
}
