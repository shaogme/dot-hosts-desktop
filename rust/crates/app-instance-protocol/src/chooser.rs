use crate::{
    types::{FileChooserCompletion, FileChooserInvocation, MAX_FRAME_SIZE, PROTOCOL_VERSION},
    ProtocolError, TransportError,
};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{from_slice, to_vec};
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
};

pub struct FileChooserTransport;

impl FileChooserTransport {
    pub fn send_invocation(
        stream: &UnixStream,
        invocation: &FileChooserInvocation,
    ) -> Result<(), TransportError> {
        Self::validate_invocation(invocation)?;
        Self::send_value(stream, invocation)
    }

    pub fn receive_invocation(
        stream: &UnixStream,
    ) -> Result<FileChooserInvocation, TransportError> {
        let invocation: FileChooserInvocation = Self::receive_value(stream)?;
        Self::validate_invocation(&invocation)?;
        Ok(invocation)
    }

    pub fn send_completion(stream: &UnixStream, status: i32) -> Result<(), TransportError> {
        Self::send_value(
            stream,
            &FileChooserCompletion {
                version: PROTOCOL_VERSION,
                status,
            },
        )
    }

    pub fn receive_completion(stream: &UnixStream) -> Result<i32, TransportError> {
        let completion: FileChooserCompletion = Self::receive_value(stream)?;
        if completion.version != PROTOCOL_VERSION {
            return Err(TransportError::Protocol(ProtocolError::UnsupportedVersion(
                completion.version,
            )));
        }
        Ok(completion.status)
    }

    fn send_value<T: Serialize>(stream: &UnixStream, value: &T) -> Result<(), TransportError> {
        let payload = to_vec(value).map_err(|error| TransportError::Io(error.to_string()))?;
        if payload.is_empty() || payload.len() > MAX_FRAME_SIZE {
            return Err(TransportError::Protocol(ProtocolError::PayloadTooLarge));
        }
        let payload_length = u32::try_from(payload.len())
            .map_err(|_| TransportError::Protocol(ProtocolError::PayloadTooLarge))?;
        let mut frame = Vec::with_capacity(payload.len() + 4);
        frame.extend_from_slice(&payload_length.to_be_bytes());
        frame.extend_from_slice(&payload);
        let mut writer = stream;
        writer
            .write_all(&frame)
            .map_err(|error| TransportError::Io(error.to_string()))
    }

    fn receive_value<T: DeserializeOwned>(stream: &UnixStream) -> Result<T, TransportError> {
        let mut header = [0_u8; 4];
        let mut reader = stream;
        reader
            .read_exact(&mut header)
            .map_err(|error| TransportError::Io(error.to_string()))?;
        let payload_length = u32::from_be_bytes(header) as usize;
        if payload_length == 0 || payload_length > MAX_FRAME_SIZE {
            return Err(TransportError::Protocol(ProtocolError::PayloadTooLarge));
        }
        let mut payload = vec![0_u8; payload_length];
        reader
            .read_exact(&mut payload)
            .map_err(|error| TransportError::Io(error.to_string()))?;
        from_slice(&payload).map_err(|error| TransportError::Io(error.to_string()))
    }

    fn validate_invocation(invocation: &FileChooserInvocation) -> Result<(), TransportError> {
        if invocation.version != PROTOCOL_VERSION {
            return Err(TransportError::Protocol(ProtocolError::UnsupportedVersion(
                invocation.version,
            )));
        }
        if !Self::safe_component(&invocation.app_id)
            || !Self::safe_component(&invocation.entry)
            || !Self::hex_token(&invocation.session_id)
            || !Self::hex_token(&invocation.request_id)
            || !matches!(invocation.mode.as_str(), "open" | "directory" | "save")
            || (invocation.multiple && invocation.mode != "open")
            || !Self::canonical_absolute(&invocation.path)
            || !Self::canonical_absolute(&invocation.result)
        {
            return Err(TransportError::Protocol(
                ProtocolError::InvalidFileChooserRequest,
            ));
        }
        Ok(())
    }

    fn safe_component(value: &str) -> bool {
        !value.is_empty()
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
    }

    fn hex_token(value: &str) -> bool {
        value.len() == 32
            && value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    }

    fn canonical_absolute(value: &str) -> bool {
        value.starts_with('/')
            && !value.contains('\0')
            && !value.chars().any(char::is_control)
            && (value == "/"
                || value[1..]
                    .split('/')
                    .all(|part| !part.is_empty() && part != "." && part != ".."))
    }
}

#[cfg(test)]
mod tests {
    use super::FileChooserTransport;
    use crate::{
        types::{FileChooserInvocation, PROTOCOL_VERSION},
        ProtocolError, TransportError,
    };
    use std::{io::Write, os::unix::net::UnixStream};

    fn invocation() -> FileChooserInvocation {
        FileChooserInvocation {
            version: PROTOCOL_VERSION,
            app_id: "firefox".to_owned(),
            entry: "app".to_owned(),
            session_id: "0123456789abcdef0123456789abcdef".to_owned(),
            request_id: "fedcba9876543210fedcba9876543210".to_owned(),
            mode: "open".to_owned(),
            multiple: false,
            path: "/home/app/Documents".to_owned(),
            result:
                "/home/app/.local/state/managed-app-filechooser/fedcba9876543210fedcba9876543210"
                    .to_owned(),
        }
    }

    #[test]
    fn sends_and_receives_a_valid_invocation() {
        let (sender, receiver) = UnixStream::pair().expect("create protocol socket pair");
        let expected = invocation();

        FileChooserTransport::send_invocation(&sender, &expected)
            .expect("send valid chooser invocation");

        assert_eq!(
            FileChooserTransport::receive_invocation(&receiver)
                .expect("receive valid chooser invocation"),
            expected
        );
    }

    #[test]
    fn rejects_unsupported_or_unsafe_invocations() {
        let (sender, _receiver) = UnixStream::pair().expect("create protocol socket pair");
        let mut unsupported = invocation();
        unsupported.version = PROTOCOL_VERSION - 1;
        assert!(matches!(
            FileChooserTransport::send_invocation(&sender, &unsupported),
            Err(TransportError::Protocol(ProtocolError::UnsupportedVersion(
                3
            )))
        ));

        let mut traversal = invocation();
        traversal.path = "/home/app/../secret".to_owned();
        assert!(matches!(
            FileChooserTransport::send_invocation(&sender, &traversal),
            Err(TransportError::Protocol(
                ProtocolError::InvalidFileChooserRequest
            ))
        ));

        let mut incompatible = invocation();
        incompatible.mode = "directory".to_owned();
        incompatible.multiple = true;
        assert!(matches!(
            FileChooserTransport::send_invocation(&sender, &incompatible),
            Err(TransportError::Protocol(
                ProtocolError::InvalidFileChooserRequest
            ))
        ));
    }

    #[test]
    fn exchanges_completion_status_after_an_invocation() {
        let (sender, receiver) = UnixStream::pair().expect("create protocol socket pair");
        FileChooserTransport::send_completion(&sender, 17).expect("send child status");
        assert_eq!(
            FileChooserTransport::receive_completion(&receiver).expect("receive child status"),
            17
        );
    }

    #[test]
    fn rejects_old_completion_versions() {
        let (sender, receiver) = UnixStream::pair().expect("create protocol socket pair");
        let payload = br#"{"version":3,"status":0}"#;
        let mut frame = Vec::new();
        frame.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        frame.extend_from_slice(payload);
        let mut writer = &sender;
        writer
            .write_all(&frame)
            .expect("write old completion frame");
        assert!(matches!(
            FileChooserTransport::receive_completion(&receiver),
            Err(TransportError::Protocol(ProtocolError::UnsupportedVersion(
                3
            )))
        ));
    }
}
