use crate::{
    types::{FileChooserInvocation, MAX_FRAME_SIZE, PROTOCOL_VERSION},
    ProtocolError, TransportError,
};
use rustix::{
    cmsg_space,
    fd::{AsFd, OwnedFd},
    io::{IoSlice, IoSliceMut},
    net::{
        recvmsg, sendmsg, RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, ReturnFlags,
        SendAncillaryBuffer, SendAncillaryMessage, SendFlags,
    },
};
use serde_json::{from_slice, to_vec};
use std::{
    io::{Read, Write},
    mem::MaybeUninit,
    os::unix::net::UnixStream,
};

pub struct FileChooserTransport;

impl FileChooserTransport {
    pub fn send_invocation(
        stream: &UnixStream,
        invocation: &FileChooserInvocation,
    ) -> Result<(), TransportError> {
        Self::validate_invocation(invocation)?;
        let payload = to_vec(invocation).map_err(|error| TransportError::Io(error.to_string()))?;
        if payload.is_empty() || payload.len() > MAX_FRAME_SIZE {
            return Err(TransportError::Protocol(ProtocolError::PayloadTooLarge));
        }
        let mut frame = Vec::with_capacity(payload.len() + 4);
        frame.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        frame.extend_from_slice(&payload);
        let mut writer = stream;
        writer
            .write_all(&frame)
            .map_err(|error| TransportError::Io(error.to_string()))
    }

    pub fn receive_invocation(
        stream: &UnixStream,
    ) -> Result<FileChooserInvocation, TransportError> {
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
        let invocation: FileChooserInvocation =
            from_slice(&payload).map_err(|error| TransportError::Io(error.to_string()))?;
        Self::validate_invocation(&invocation)?;
        Ok(invocation)
    }

    pub fn send_terminal(
        stream: &UnixStream,
        terminal: Option<&OwnedFd>,
    ) -> Result<(), TransportError> {
        let Some(terminal) = terminal else {
            let mut writer = stream;
            return writer
                .write_all(&[0])
                .map_err(|error| TransportError::Io(error.to_string()));
        };
        let mut control_bytes = [MaybeUninit::uninit(); cmsg_space!(ScmRights(1))];
        let mut control = SendAncillaryBuffer::new(&mut control_bytes);
        let descriptors = [terminal.as_fd()];
        if !control.push(SendAncillaryMessage::ScmRights(&descriptors)) {
            return Err(TransportError::Protocol(
                ProtocolError::InvalidFileChooserTerminal,
            ));
        }
        let sent = sendmsg(
            stream,
            &[IoSlice::new(&[1])],
            &mut control,
            SendFlags::empty(),
        )
        .map_err(|error| TransportError::Io(error.to_string()))?;
        if sent != 1 {
            return Err(TransportError::Closed);
        }
        Ok(())
    }

    pub fn receive_terminal(stream: &UnixStream) -> Result<Option<OwnedFd>, TransportError> {
        let mut marker = [0_u8; 1];
        let mut marker_slice = [IoSliceMut::new(&mut marker)];
        let mut control_bytes = [MaybeUninit::uninit(); cmsg_space!(ScmRights(1))];
        let mut control = RecvAncillaryBuffer::new(&mut control_bytes);
        let result = recvmsg(
            stream,
            &mut marker_slice,
            &mut control,
            RecvFlags::CMSG_CLOEXEC,
        )
        .map_err(|error| TransportError::Io(error.to_string()))?;
        if result.bytes != 1 || result.flags.contains(ReturnFlags::CTRUNC) {
            return Err(TransportError::Protocol(
                ProtocolError::InvalidFileChooserTerminal,
            ));
        }
        let mut descriptors = Vec::new();
        for message in control.drain() {
            match message {
                RecvAncillaryMessage::ScmRights(received) => descriptors.extend(received),
                _ => return Err(TransportError::UnsupportedAncillaryMessage),
            }
        }
        match (marker[0], descriptors.len()) {
            (0, 0) => Ok(None),
            (1, 1) => Ok(descriptors.pop()),
            _ => Err(TransportError::Protocol(
                ProtocolError::InvalidFileChooserTerminal,
            )),
        }
    }

    pub fn send_exit_status(stream: &UnixStream, status: i32) -> Result<(), TransportError> {
        let mut writer = stream;
        writer
            .write_all(&status.to_be_bytes())
            .map_err(|error| TransportError::Io(error.to_string()))
    }

    pub fn receive_exit_status(stream: &UnixStream) -> Result<i32, TransportError> {
        let mut status = [0_u8; 4];
        let mut reader = stream;
        reader
            .read_exact(&mut status)
            .map_err(|error| TransportError::Io(error.to_string()))?;
        Ok(i32::from_be_bytes(status))
    }

    fn validate_invocation(invocation: &FileChooserInvocation) -> Result<(), TransportError> {
        if invocation.version != PROTOCOL_VERSION
            || !Self::safe_component(&invocation.app_id)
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
    use rustix::fd::OwnedFd;
    use std::{
        fs::File,
        os::unix::{fs::FileTypeExt, net::UnixStream},
    };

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
            Err(TransportError::Protocol(
                ProtocolError::InvalidFileChooserRequest
            ))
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
    fn passes_terminal_descriptor_and_exit_status() {
        let (sender, receiver) = UnixStream::pair().expect("create protocol socket pair");
        let terminal: OwnedFd = File::open("/dev/null").expect("open null device").into();

        FileChooserTransport::send_terminal(&sender, Some(&terminal))
            .expect("send terminal descriptor");
        let received = File::from(
            FileChooserTransport::receive_terminal(&receiver)
                .expect("receive terminal descriptor")
                .expect("terminal descriptor should be present"),
        );
        assert!(received
            .metadata()
            .expect("inspect terminal")
            .file_type()
            .is_char_device());

        FileChooserTransport::send_exit_status(&sender, 17).expect("send child status");
        assert_eq!(
            FileChooserTransport::receive_exit_status(&receiver).expect("receive child status"),
            17
        );
    }

    #[test]
    fn represents_rejected_terminal_without_a_descriptor() {
        let (sender, receiver) = UnixStream::pair().expect("create protocol socket pair");
        FileChooserTransport::send_terminal(&sender, None).expect("send rejected terminal marker");

        assert!(FileChooserTransport::receive_terminal(&receiver)
            .expect("receive rejected terminal marker")
            .is_none());
    }
}
