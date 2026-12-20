use crate::{path::FsRoot, types::DeviceNumber};
use rustix::{
    fd::OwnedFd,
    fs::{fstat, major as device_major, minor as device_minor, FileType},
};
use std::io::{Error, ErrorKind, Result};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GraphicsPciLink {
    pub source: String,
    pub destination: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GraphicsDevicePath {
    device_number: DeviceNumber,
    node_target: String,
    physical_target: String,
    pci_link: Option<GraphicsPciLink>,
    driver_target: Option<String>,
}

impl GraphicsDevicePath {
    pub fn resolve(
        sys_root: &FsRoot,
        device_descriptor: &OwnedFd,
        major: u32,
        minor: u32,
    ) -> Result<Self> {
        let stat = fstat(device_descriptor)?;
        if !FileType::from_raw_mode(stat.st_mode).is_char_device()
            || device_major(stat.st_rdev) != major
            || device_minor(stat.st_rdev) != minor
        {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "expected character device for graphics sysfs",
            ));
        }
        let link_path = format!("dev/char/{major}:{minor}");
        let node_target = sys_root.resolve_link_target(&link_path)?;
        let devices_root = format!("{}/devices", sys_root.display_path());
        if !path_is_beneath(&node_target, &devices_root) {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "DRM sysfs device is outside /sys/devices",
            ));
        }
        let node_root = FsRoot::open_absolute(&node_target, None)?;
        let physical_link = node_root.read_symlink("device")?;
        let physical_target = FsRoot::normalize_link(&node_target, &physical_link)?;
        if !path_is_beneath(&physical_target, &devices_root) {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "DRM sysfs device is outside /sys/devices",
            ));
        }
        let physical_root = FsRoot::open_absolute(&physical_target, None)?;
        let subsystem = physical_root.read_symlink("subsystem").ok();
        let subsystem_target = subsystem
            .map(|target| FsRoot::normalize_link(&physical_target, &target))
            .transpose()?;
        let pci_root = format!("{}/bus/pci", sys_root.display_path());
        let pci_link = if subsystem_target.as_deref() == Some(pci_root.as_str()) {
            let bdf = physical_target.rsplit('/').next().unwrap_or_default();
            if !bdf_valid(bdf) {
                return Err(Error::new(
                    ErrorKind::InvalidData,
                    "invalid PCI device name in DRM sysfs",
                ));
            }
            let devices = format!("{pci_root}/devices");
            Some(GraphicsPciLink {
                source: relative_path(&physical_target, &devices),
                destination: format!("{devices}/{bdf}"),
            })
        } else {
            None
        };
        let driver_target = physical_root
            .read_symlink("driver")
            .ok()
            .map(|target| FsRoot::normalize_link(&physical_target, &target))
            .transpose()?
            .filter(|target| path_is_beneath(target, &format!("{}/bus", sys_root.display_path())));
        Ok(Self {
            device_number: DeviceNumber { major, minor },
            node_target,
            physical_target,
            pci_link,
            driver_target,
        })
    }

    pub fn device_number(&self) -> &DeviceNumber {
        &self.device_number
    }

    pub fn node_target(&self) -> &str {
        &self.node_target
    }

    pub fn physical_target(&self) -> &str {
        &self.physical_target
    }

    pub fn pci_link(&self) -> Option<&GraphicsPciLink> {
        self.pci_link.as_ref()
    }

    pub fn driver_target(&self) -> Option<&str> {
        self.driver_target.as_deref()
    }
}

fn path_is_beneath(path: &str, parent: &str) -> bool {
    path == parent
        || path
            .strip_prefix(parent)
            .is_some_and(|suffix| suffix.starts_with('/'))
}

fn relative_path(path: &str, parent: &str) -> String {
    let path_components = path
        .split('/')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    let parent_components = parent
        .split('/')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    let shared = path_components
        .iter()
        .zip(&parent_components)
        .take_while(|(left, right)| left == right)
        .count();
    let mut result = vec![".."; parent_components.len() - shared];
    result.extend(path_components[shared..].iter().copied());
    result.join("/")
}

fn bdf_valid(value: &str) -> bool {
    let Some((domain, rest)) = value.split_once(':') else {
        return false;
    };
    let Some((bus, function)) = rest.split_once(':') else {
        return false;
    };
    let Some((device, function)) = function.split_once('.') else {
        return false;
    };
    !domain.is_empty()
        && domain.len() >= 4
        && domain.bytes().all(|byte| byte.is_ascii_hexdigit())
        && bus.len() == 2
        && bus.bytes().all(|byte| byte.is_ascii_hexdigit())
        && device.len() == 2
        && device.bytes().all(|byte| byte.is_ascii_hexdigit())
        && function.len() == 1
        && function
            .bytes()
            .all(|byte| byte.is_ascii_digit() && byte <= b'7')
}

#[cfg(test)]
mod tests {
    use crate::{FsRoot, GraphicsDevicePath};
    use rustix::fs::{open, Mode, OFlags};
    use std::{
        env::temp_dir,
        fs::{create_dir_all, remove_dir_all},
        io::Result,
        os::unix::fs::symlink,
        path::PathBuf,
        process::id,
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

    struct TemporaryDirectory(PathBuf);

    impl TemporaryDirectory {
        fn new() -> Result<Self> {
            let sequence = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
            let path = temp_dir().join(format!("app-safe-graphics-{}-{sequence}", id()));
            create_dir_all(&path)?;
            Ok(Self(path))
        }
    }

    impl Drop for TemporaryDirectory {
        fn drop(&mut self) {
            let _ = remove_dir_all(&self.0);
        }
    }

    #[test]
    fn resolves_only_the_selected_device_and_checked_pci_link() -> Result<()> {
        let directory = TemporaryDirectory::new()?;
        let root_path = directory.0.join("sys");
        let device = root_path.join("devices/pci0000:00/0000:00:01.0");
        let render = device.join("drm/renderD128");
        create_dir_all(root_path.join("dev/char"))?;
        create_dir_all(&render)?;
        create_dir_all(root_path.join("bus/pci"))?;
        symlink(
            "../../devices/pci0000:00/0000:00:01.0/drm/renderD128",
            root_path.join("dev/char/1:3"),
        )?;
        symlink("../..", render.join("device"))?;
        symlink("../../../bus/pci", device.join("subsystem"))?;
        symlink("../../../bus/pci/drivers/test", device.join("driver"))?;
        let root = FsRoot::open_absolute(root_path.to_str().unwrap(), None)?;
        let device_descriptor = open("/dev/null", OFlags::RDONLY | OFlags::CLOEXEC, Mode::empty())?;
        let resolved = GraphicsDevicePath::resolve(&root, &device_descriptor, 1, 3)?;
        assert_eq!(resolved.device_number().major, 1);
        assert_eq!(resolved.device_number().minor, 3);
        assert!(resolved
            .node_target()
            .ends_with("/devices/pci0000:00/0000:00:01.0/drm/renderD128"));
        assert!(resolved
            .physical_target()
            .ends_with("/devices/pci0000:00/0000:00:01.0"));
        assert!(resolved
            .pci_link()
            .unwrap()
            .destination
            .ends_with("/bus/pci/devices/0000:00:01.0"));
        assert!(resolved
            .pci_link()
            .unwrap()
            .source
            .ends_with("../../../devices/pci0000:00/0000:00:01.0"));
        assert!(resolved
            .driver_target()
            .unwrap()
            .ends_with("/bus/pci/drivers/test"));
        Ok(())
    }
}
