use crate::{
    path::FsRoot,
    types::{ObjectKind, PathExpectation, WalkOptions},
};
use rustix::{fd::OwnedFd, io::read};
use std::io::{Error, ErrorKind, Result};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct XauthorityRecord {
    family: u16,
    address: Vec<u8>,
    display_number: Vec<u8>,
    auth_name: Vec<u8>,
    cookie: Vec<u8>,
}

impl XauthorityRecord {
    pub fn read_for_display(path: &str, display: &str, hostname: &str, owner: u32) -> Result<Self> {
        let (parent_path, file_name) = path.rsplit_once('/').ok_or_else(|| {
            Error::new(ErrorKind::InvalidInput, "absolute Xauthority path required")
        })?;
        if !path.starts_with('/') || file_name.is_empty() {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "absolute Xauthority path required",
            ));
        }
        let parent_path = if parent_path.is_empty() {
            "/"
        } else {
            parent_path
        };
        let root = FsRoot::open_absolute(parent_path, None)?;
        let file = root.walk(
            file_name,
            WalkOptions {
                allow_mount_crossing: true,
                create_missing_directories: false,
                require_directory: false,
                readable: true,
                expectation: PathExpectation {
                    owner: Some(owner),
                    mode: None,
                },
            },
        )?;
        if file.kind() != &ObjectKind::RegularFile {
            return Err(Error::new(ErrorKind::InvalidInput, "invalid Xauthority"));
        }
        loop {
            let mut first = [0_u8; 1];
            if read(file.descriptor(), &mut first[..])? == 0 {
                return Err(Error::new(
                    ErrorKind::NotFound,
                    "no local X11 cookie for selected display",
                ));
            }
            let mut family_bytes = [0_u8; 2];
            family_bytes[0] = first[0];
            Self::read_exact_fd(file.descriptor(), &mut family_bytes[1..])?;
            let family = u16::from_be_bytes(family_bytes);
            let address = Self::read_field_fd(file.descriptor())?;
            let display_number = Self::read_field_fd(file.descriptor())?;
            let auth_name = Self::read_field_fd(file.descriptor())?;
            let cookie = Self::read_field_fd(file.descriptor())?;
            if (family == 0x0100 || family == 0xffff)
                && (address.is_empty() || address == hostname.as_bytes())
                && display_number == display.as_bytes()
                && auth_name == b"MIT-MAGIC-COOKIE-1"
                && cookie.len() == 16
            {
                return Ok(Self {
                    family: 0xffff,
                    address: Vec::new(),
                    display_number,
                    auth_name,
                    cookie,
                });
            }
        }
    }

    pub fn parse_for_display(data: &[u8], display: &str, hostname: &str) -> Result<Self> {
        let mut cursor = 0;
        while cursor < data.len() {
            let family = Self::read_u16(data, &mut cursor)?;
            let address = Self::read_field(data, &mut cursor)?;
            let display_number = Self::read_field(data, &mut cursor)?;
            let auth_name = Self::read_field(data, &mut cursor)?;
            let cookie = Self::read_field(data, &mut cursor)?;
            if (family == 0x0100 || family == 0xffff)
                && (address.is_empty() || address == hostname.as_bytes())
                && display_number == display.as_bytes()
                && auth_name == b"MIT-MAGIC-COOKIE-1"
                && cookie.len() == 16
            {
                return Ok(Self {
                    family: 0xffff,
                    address: Vec::new(),
                    display_number: display_number.to_vec(),
                    auth_name: auth_name.to_vec(),
                    cookie: cookie.to_vec(),
                });
            }
        }
        Err(Error::new(
            ErrorKind::NotFound,
            "no local X11 cookie for selected display",
        ))
    }

    fn read_u16(data: &[u8], cursor: &mut usize) -> Result<u16> {
        let bytes = data
            .get(*cursor..*cursor + 2)
            .ok_or_else(|| Error::new(ErrorKind::InvalidData, "truncated Xauthority"))?;
        *cursor += 2;
        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn read_field<'a>(data: &'a [u8], cursor: &mut usize) -> Result<&'a [u8]> {
        let length = usize::from(Self::read_u16(data, cursor)?);
        let field = data
            .get(*cursor..*cursor + length)
            .ok_or_else(|| Error::new(ErrorKind::InvalidData, "truncated Xauthority"))?;
        *cursor += length;
        Ok(field)
    }

    fn read_field_fd(descriptor: &OwnedFd) -> Result<Vec<u8>> {
        let mut length_bytes = [0_u8; 2];
        Self::read_exact_fd(descriptor, &mut length_bytes)?;
        let mut field = vec![0_u8; usize::from(u16::from_be_bytes(length_bytes))];
        Self::read_exact_fd(descriptor, &mut field)?;
        Ok(field)
    }

    fn read_exact_fd(descriptor: &OwnedFd, buffer: &mut [u8]) -> Result<()> {
        let mut read_bytes = 0;
        while read_bytes < buffer.len() {
            let count = read(descriptor, &mut buffer[read_bytes..])?;
            if count == 0 {
                return Err(Error::new(ErrorKind::InvalidData, "truncated Xauthority"));
            }
            read_bytes += count;
        }
        Ok(())
    }

    pub fn encode_for_sandbox(&self) -> Result<Vec<u8>> {
        let mut output = Vec::with_capacity(
            2 + 2 + self.display_number.len() + 2 + self.auth_name.len() + 2 + self.cookie.len(),
        );
        output.extend_from_slice(&self.family.to_be_bytes());
        Self::write_field(&mut output, &self.address)?;
        Self::write_field(&mut output, &self.display_number)?;
        Self::write_field(&mut output, &self.auth_name)?;
        Self::write_field(&mut output, &self.cookie)?;
        Ok(output)
    }

    pub fn cookie(&self) -> &[u8] {
        &self.cookie
    }

    pub fn address(&self) -> &[u8] {
        &self.address
    }

    fn write_field(output: &mut Vec<u8>, field: &[u8]) -> Result<()> {
        let length = u16::try_from(field.len())
            .map_err(|_| Error::new(ErrorKind::InvalidData, "Xauthority field too large"))?;
        output.extend_from_slice(&length.to_be_bytes());
        output.extend_from_slice(field);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::XauthorityRecord;
    use rustix::process::getuid;
    use std::{
        env::temp_dir,
        fs::{create_dir, remove_dir, remove_file, write},
        io::{ErrorKind, Result},
        process::id,
    };

    fn append_field(output: &mut Vec<u8>, value: &[u8]) {
        output.extend_from_slice(&(value.len() as u16).to_be_bytes());
        output.extend_from_slice(value);
    }

    fn authority_record(family: u16, address: &[u8], display: &[u8], cookie: &[u8]) -> Vec<u8> {
        let mut record = family.to_be_bytes().to_vec();
        append_field(&mut record, address);
        append_field(&mut record, display);
        append_field(&mut record, b"MIT-MAGIC-COOKIE-1");
        append_field(&mut record, cookie);
        record
    }

    #[test]
    fn reads_a_user_owned_xauthority_beneath_root_owned_parents() -> Result<()> {
        let directory = temp_dir().join(format!("app-safe-fs-xauthority-{}", id()));
        create_dir(&directory)?;
        let path = directory.join("auth");
        let cookie = [7_u8; 16];
        write(&path, authority_record(0xffff, b"", b"88", &cookie))?;
        let parsed = XauthorityRecord::read_for_display(
            path.to_str().expect("temporary path must be UTF-8"),
            "88",
            "",
            getuid().as_raw(),
        )?;
        remove_file(&path)?;
        remove_dir(&directory)?;
        assert_eq!(parsed.cookie(), &cookie);
        Ok(())
    }

    #[test]
    fn emits_only_a_local_cookie_for_the_requested_display() -> Result<()> {
        let cookie = [9_u8; 16];
        let record = authority_record(0x0100, b"host", b"0", &cookie);
        let parsed = XauthorityRecord::parse_for_display(&record, "0", "host")?;
        assert_eq!(parsed.cookie(), &cookie);
        assert!(parsed.address().is_empty());
        assert_eq!(
            parsed.encode_for_sandbox()?,
            authority_record(0xffff, b"", b"0", &cookie)
        );
        Ok(())
    }

    #[test]
    fn rejects_wrong_host_cookie_length_and_truncated_records() {
        let wrong_host = authority_record(0x0100, b"other", b"0", &[3; 16]);
        assert!(XauthorityRecord::parse_for_display(&wrong_host, "0", "host").is_err());
        let short_cookie = authority_record(0xffff, b"", b"0", &[3; 15]);
        assert!(XauthorityRecord::parse_for_display(&short_cookie, "0", "host").is_err());
        let error = XauthorityRecord::parse_for_display(&[0], "0", "host").unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidData);
    }
}
