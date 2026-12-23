use app_safe_fs::GraphicsPciLink;
use std::{
    collections::BTreeSet,
    ffi::OsString,
    io::{Error, ErrorKind, Result},
    os::unix::ffi::OsStrExt,
};

pub(super) struct BuilderHelpers;

impl BuilderHelpers {
    pub(super) fn add_graphics_directories(
        directories: &mut BTreeSet<String>,
        physical_target: &str,
        driver_target: Option<&str>,
        pci_link: Option<&GraphicsPciLink>,
    ) -> Result<()> {
        Self::add_directory_ancestry(directories, physical_target);
        if let Some(driver) = driver_target {
            Self::add_directory_ancestry(directories, driver);
        }
        if let Some(link) = pci_link {
            let parent = Self::parent_path(&link.destination)?;
            Self::add_directory_ancestry(directories, &parent);
        }
        Ok(())
    }

    pub(super) fn relative_path(path: &str, parent: &str) -> Result<String> {
        let path_parts = path
            .split('/')
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>();
        let parent_parts = parent
            .split('/')
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>();
        if !path.starts_with("/sys/") || !parent.starts_with("/sys/") {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "sysfs path escaped /sys",
            ));
        }
        let shared = path_parts
            .iter()
            .zip(&parent_parts)
            .take_while(|(left, right)| left == right)
            .count();
        let mut components = vec![".."; parent_parts.len() - shared];
        components.extend(path_parts.iter().skip(shared).copied());
        Ok(components.join("/"))
    }

    pub(super) fn is_valid_closure_view(path: &str) -> bool {
        let mut components = path.split('/');
        matches!(components.next(), Some(""))
            && matches!(components.next(), Some("nix"))
            && matches!(components.next(), Some("store"))
            && components.next().is_some_and(|name| {
                !name.is_empty() && name != "." && name != ".." && !name.contains('\0')
            })
            && matches!(components.next(), Some("store"))
            && components.next().is_none()
    }

    pub(super) fn parent_path(path: &str) -> Result<String> {
        path.rsplit_once('/')
            .map(|(parent, _)| if parent.is_empty() { "/" } else { parent }.to_owned())
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "mount target has no parent"))
    }

    pub(super) fn arguments_blob(arguments: &[OsString]) -> Result<Vec<u8>> {
        let mut output = Vec::new();
        for argument in arguments {
            let bytes = argument.as_os_str().as_bytes();
            if bytes.contains(&0) {
                return Err(Error::new(
                    ErrorKind::InvalidInput,
                    "NUL in bubblewrap argument",
                ));
            }
            output.extend_from_slice(bytes);
            output.push(0);
        }
        Ok(output)
    }

    pub(super) fn invalid_mount_source() -> Error {
        Error::new(ErrorKind::InvalidData, "mount has an invalid source")
    }

    fn add_directory_ancestry(directories: &mut BTreeSet<String>, path: &str) {
        let mut current = path.to_owned();
        while current.starts_with("/sys/") {
            directories.insert(current.clone());
            let Some((parent, _)) = current.rsplit_once('/') else {
                break;
            };
            current = parent.to_owned();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::BuilderHelpers;
    use app_safe_fs::GraphicsPciLink;
    use std::{collections::BTreeSet, error::Error};

    #[test]
    fn closure_paths_must_be_canonical_store_objects() {
        assert!(BuilderHelpers::is_valid_closure_view(
            "/nix/store/0123456789abcdefghijklmnopqrstuv-example/store"
        ));

        for path in [
            "nix/store/object/store",
            "/nix/store",
            "/nix/store/",
            "/nix/store/..",
            "/nix/store/../outside",
            "/nix/store/object/store/..",
            "/nix/store/object/other",
            "/nix/store/object/store/child",
            "/nix//store/object",
            "/nix/store//object/store",
            "/nix/store/./object",
            "/nix/store/object/store/",
            "/tmp/object/store",
        ] {
            assert!(!BuilderHelpers::is_valid_closure_view(path), "{path}");
        }
    }

    #[test]
    fn graphics_pci_link_destination_is_left_for_the_symlink() -> Result<(), Box<dyn Error>> {
        let link = GraphicsPciLink {
            source: "../../../devices/pci0000:00/0000:03:00.0".to_owned(),
            destination: "/sys/bus/pci/devices/0000:03:00.0".to_owned(),
        };
        let mut directories = BTreeSet::new();
        BuilderHelpers::add_graphics_directories(
            &mut directories,
            "/sys/devices/pci0000:00/0000:03:00.0",
            None,
            Some(&link),
        )?;

        assert!(directories.contains("/sys/bus/pci/devices"));
        assert!(!directories.contains(&link.destination));
        Ok(())
    }
}
