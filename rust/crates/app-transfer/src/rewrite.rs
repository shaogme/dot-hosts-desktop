use crate::types::{RewriteOutcome, RewriteRequest, RewrittenArgument, UriClass};
use app_safe_fs::FsRoot;
use std::io::{Error, ErrorKind, Result};

pub struct RewriteEngine;

impl RewriteEngine {
    pub fn rewrite(request: &RewriteRequest) -> Result<RewriteOutcome> {
        Self::reject_controls(&request.argument)?;
        let original = request.argument.clone();
        if let Some((scheme, remainder)) = Self::scheme_and_remainder(&request.argument) {
            if scheme != "file" {
                if !request
                    .allowed_schemes
                    .iter()
                    .any(|allowed| allowed.eq_ignore_ascii_case(&scheme))
                {
                    return Err(Error::new(
                        ErrorKind::PermissionDenied,
                        "unsupported URL scheme",
                    ));
                }
                return Ok(RewriteOutcome::Ready(RewrittenArgument {
                    original,
                    value: request.argument.clone(),
                    classification: UriClass::ExternalUri,
                }));
            }
            let path = Self::parse_file_uri(remainder)?;
            let result = Self::rewrite_path(request, original, path, UriClass::LocalFileUri)?;
            return Ok(result);
        }

        let argument = request.argument.as_str();
        if argument.starts_with('-') {
            return Ok(RewriteOutcome::Ready(RewrittenArgument {
                original,
                value: argument.to_owned(),
                classification: UriClass::Argument,
            }));
        }
        if !argument.contains('/') {
            let current_directory = Self::normalize_absolute(&request.working_directory)?;
            let path = Self::normalize_absolute(&format!("{current_directory}/{argument}"))?;
            if !FsRoot::path_exists_absolute(&path)? {
                return Ok(RewriteOutcome::Ready(RewrittenArgument {
                    original,
                    value: argument.to_owned(),
                    classification: UriClass::Argument,
                }));
            }
            return Self::rewrite_path(request, original, path, UriClass::LocalPath);
        }
        let path = if argument.starts_with('/') {
            Self::normalize_absolute(argument)?
        } else {
            let argument = argument.strip_prefix("./").unwrap_or(argument);
            let current_directory = Self::normalize_absolute(&request.working_directory)?;
            Self::normalize_absolute(&format!("{current_directory}/{argument}"))?
        };
        Self::rewrite_path(request, original, path, UriClass::LocalPath)
    }

    fn rewrite_path(
        request: &RewriteRequest,
        original: String,
        path: String,
        initial_class: UriClass,
    ) -> Result<RewriteOutcome> {
        for grant in &request.grants {
            if path == grant.host_path
                || (grant.is_directory
                    && path
                        .strip_prefix(&grant.host_path)
                        .is_some_and(|suffix| suffix.starts_with('/')))
            {
                let suffix = &path[grant.host_path.len()..];
                return Ok(RewriteOutcome::Ready(RewrittenArgument {
                    original,
                    value: format!("{}{suffix}", grant.sandbox_target),
                    classification: UriClass::GrantedPath,
                }));
            }
        }
        if request.allow_ungranted_import
            && path.starts_with(&format!(
                "{}/doc/",
                request.runtime_directory.trim_end_matches('/')
            ))
            && FsRoot::path_exists_absolute(&path)?
        {
            return Ok(RewriteOutcome::ImportRequired(RewrittenArgument {
                original,
                value: path,
                classification: UriClass::PortalDocument,
            }));
        }
        if request.allow_ungranted_import && FsRoot::path_exists_absolute(&path)? {
            return Ok(RewriteOutcome::ImportRequired(RewrittenArgument {
                original,
                value: path,
                classification: initial_class,
            }));
        }
        Err(Error::new(
            ErrorKind::PermissionDenied,
            "file outside grants, select a file or configure entries.<entry>.grants",
        ))
    }

    fn parse_file_uri(remainder: &str) -> Result<String> {
        if remainder.contains('?') || remainder.contains('#') {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "invalid local file URI",
            ));
        }
        let path = if let Some(authority_and_path) = remainder.strip_prefix("//") {
            let (authority, path) = authority_and_path
                .split_once('/')
                .unwrap_or((authority_and_path, ""));
            if !authority.is_empty() {
                return Err(Error::new(
                    ErrorKind::InvalidInput,
                    "invalid local file URI",
                ));
            }
            if path.is_empty() {
                String::new()
            } else {
                format!("/{path}")
            }
        } else {
            remainder.to_owned()
        };
        let decoded = Self::percent_decode(&path)?;
        if !decoded.starts_with('/') {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "absolute file URI required",
            ));
        }
        Self::require_canonical_absolute(&decoded)?;
        Ok(decoded)
    }

    fn percent_decode(value: &str) -> Result<String> {
        let bytes = value.as_bytes();
        let mut output = Vec::with_capacity(bytes.len());
        let mut index = 0;
        while index < bytes.len() {
            if bytes[index] != b'%' {
                output.push(bytes[index]);
                index += 1;
                continue;
            }
            let pair = bytes
                .get(index + 1..index + 3)
                .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "invalid local file URI"))?;
            let high = Self::hex_value(pair[0])
                .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "invalid local file URI"))?;
            let low = Self::hex_value(pair[1])
                .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "invalid local file URI"))?;
            output.push(high * 16 + low);
            index += 3;
        }
        let decoded = String::from_utf8(output)
            .map_err(|_| Error::new(ErrorKind::InvalidData, "invalid UTF-8 in file URI"))?;
        Self::reject_controls(&decoded)?;
        Ok(decoded)
    }

    fn hex_value(value: u8) -> Option<u8> {
        match value {
            b'0'..=b'9' => Some(value - b'0'),
            b'a'..=b'f' => Some(value - b'a' + 10),
            b'A'..=b'F' => Some(value - b'A' + 10),
            _ => None,
        }
    }

    fn scheme_and_remainder(value: &str) -> Option<(String, &str)> {
        let colon = value.find(':')?;
        let boundary = value.find(['/', '?', '#']).unwrap_or(usize::MAX);
        if colon > boundary {
            return None;
        }
        let scheme = &value[..colon];
        let mut bytes = scheme.bytes();
        if !bytes.next()?.is_ascii_alphabetic()
            || !bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'))
        {
            return None;
        }
        Some((scheme.to_ascii_lowercase(), &value[colon + 1..]))
    }

    fn normalize_absolute(path: &str) -> Result<String> {
        Self::require_canonical_absolute(path)?;
        Ok(path.to_owned())
    }

    fn require_canonical_absolute(path: &str) -> Result<()> {
        if path == "/" {
            return Ok(());
        }
        let mut components = path.split('/').skip(1);
        if components.any(|component| {
            component.is_empty()
                || component == "."
                || component == ".."
                || component.chars().any(char::is_control)
        }) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "invalid local file URI",
            ));
        }
        Ok(())
    }

    fn reject_controls(value: &str) -> Result<()> {
        if value.chars().any(char::is_control) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "control character in argument",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        types::{RewriteGrant, RewriteOutcome, RewriteRequest, UriClass},
        RewriteEngine,
    };
    use std::{
        env::temp_dir,
        fs::{create_dir_all, remove_dir_all, write},
        io::{ErrorKind, Result},
        path::PathBuf,
        process::id,
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

    fn request(argument: &str, allow_import: bool) -> RewriteRequest {
        RewriteRequest {
            argument: argument.to_owned(),
            working_directory: "/home/user".to_owned(),
            runtime_directory: "/run/user/1000".to_owned(),
            grants: Vec::new(),
            allowed_schemes: vec!["https".to_owned()],
            allow_ungranted_import: allow_import,
        }
    }

    fn temporary_directory() -> PathBuf {
        let sequence = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
        temp_dir().join(format!("app-transfer-rewrite-{}-{sequence}", id()))
    }

    #[test]
    fn maps_file_uris_and_directory_grants() {
        let mut file = request("file:///home/user/Long%20Name", false);
        file.grants.push(RewriteGrant {
            host_path: "/home/user/Long Name".to_owned(),
            sandbox_target: "/tmp/imported".to_owned(),
            is_directory: false,
        });
        let result = RewriteEngine::rewrite(&file).unwrap();
        let RewriteOutcome::Ready(argument) = result else {
            panic!("granted path should be ready");
        };
        assert_eq!(argument.value, "/tmp/imported");
        assert_eq!(argument.classification, UriClass::GrantedPath);

        let mut directory = request("/home/user/data/child.txt", false);
        directory.grants.push(RewriteGrant {
            host_path: "/home/user/data".to_owned(),
            sandbox_target: "/mnt/data".to_owned(),
            is_directory: true,
        });
        let result = RewriteEngine::rewrite(&directory).unwrap();
        let RewriteOutcome::Ready(argument) = result else {
            panic!("granted directory child should be ready");
        };
        assert_eq!(argument.value, "/mnt/data/child.txt");
    }

    #[test]
    fn requests_import_only_for_existing_ungranted_paths() {
        let result = RewriteEngine::rewrite(&request("/etc/hosts", true)).unwrap();
        let RewriteOutcome::ImportRequired(argument) = result else {
            panic!("existing ungranted path should request import");
        };
        assert_eq!(argument.classification, UriClass::LocalPath);
        let missing = format!("/tmp/missing-managed-app-{}", id());
        assert!(RewriteEngine::rewrite(&request(&missing, true)).is_err());
    }

    #[test]
    fn strips_one_dot_slash_prefix_from_relative_paths() -> Result<()> {
        let directory = temporary_directory();
        create_dir_all(&directory)?;
        write(directory.join("document.txt"), b"document")?;
        let mut rewrite_request = request("./document.txt", false);
        rewrite_request.working_directory = directory.to_string_lossy().into_owned();
        rewrite_request.grants.push(RewriteGrant {
            host_path: rewrite_request.working_directory.clone(),
            sandbox_target: "/mnt/granted".to_owned(),
            is_directory: true,
        });
        let result = RewriteEngine::rewrite(&rewrite_request)?;
        let RewriteOutcome::Ready(argument) = result else {
            panic!("granted relative path should be ready");
        };
        assert_eq!(argument.value, "/mnt/granted/document.txt");
        remove_dir_all(directory)?;
        Ok(())
    }

    #[test]
    fn accepts_only_allowed_uris_and_rejects_incomplete_file_uris() {
        let result =
            RewriteEngine::rewrite(&request("https://example.invalid/path", false)).unwrap();
        let RewriteOutcome::Ready(argument) = result else {
            panic!("allowed URL should be ready");
        };
        assert_eq!(argument.classification, UriClass::ExternalUri);
        assert_eq!(
            RewriteEngine::rewrite(&request("file://remote-host/tmp/file", true))
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidInput
        );
        assert!(RewriteEngine::rewrite(&request("file:///tmp/%", true)).is_err());
        assert!(RewriteEngine::rewrite(&request("file:///tmp/%2e%2e/etc/passwd", true)).is_err());
        assert_eq!(
            RewriteEngine::rewrite(&request("/home/user/../secret", true))
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidInput
        );
        assert!(RewriteEngine::rewrite(&request("../secret", true)).is_err());
        assert!(RewriteEngine::rewrite(&request("gopher://example.invalid", false)).is_err());
    }

    #[test]
    fn portal_document_paths_are_routed_to_import() -> Result<()> {
        let runtime = temporary_directory();
        create_dir_all(runtime.join("doc/abcd"))?;
        write(runtime.join("doc/abcd/document.pdf"), b"document")?;
        let path = runtime.join("doc/abcd/document.pdf");
        let mut rewrite_request = request(&path.to_string_lossy(), true);
        rewrite_request.runtime_directory = runtime.to_string_lossy().into_owned();
        let result = RewriteEngine::rewrite(&rewrite_request).unwrap();
        let RewriteOutcome::ImportRequired(argument) = result else {
            panic!("portal document should request import");
        };
        assert_eq!(argument.classification, UriClass::PortalDocument);
        let mut denied = request(&path.to_string_lossy(), false);
        denied.runtime_directory = runtime.to_string_lossy().into_owned();
        assert!(RewriteEngine::rewrite(&denied).is_err());
        remove_dir_all(runtime)?;
        Ok(())
    }
}
