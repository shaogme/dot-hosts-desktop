use crate::{
    types::{
        Acknowledgement, BridgeInvocation, BridgeMessage, Invocation, RequestMessage,
        MAX_FRAME_SIZE, MAX_IMPORT_DESCRIPTORS, OUTPUT_DESCRIPTORS,
    },
    FrameCodec, ProtocolError,
};
use rustix::{
    cmsg_space,
    event::{poll, PollFd, PollFlags, Timespec},
    fd::{AsFd, BorrowedFd, OwnedFd},
    fs::{
        chmodat, fcntl_getfl, fcntl_setfl, fstat, statat, unlinkat, AtFlags, FileType, Mode, OFlags,
    },
    io::{dup, Errno, IoSlice, IoSliceMut},
    net::{
        accept_with, bind, connect, listen, recvmsg, sendmsg, socket_with, sockopt, AddressFamily,
        RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, ReturnFlags, SendAncillaryBuffer,
        SendAncillaryMessage, SendFlags, SocketAddrUnix, SocketFlags, SocketType,
    },
};
use std::{
    io::{Error, ErrorKind, Read, Write},
    mem::{take, MaybeUninit},
    os::unix::net::UnixStream,
    thread::sleep,
    time::{Duration, Instant},
};
use thiserror::Error;
use tracing::debug;

#[derive(Debug, Error, Eq, PartialEq)]
pub enum TransportError {
    #[error(transparent)]
    Protocol(#[from] ProtocolError),
    #[error("instance transport I/O failed: {0}")]
    Io(String),
    #[error("instance socket closed before a complete message arrived")]
    Closed,
    #[error("instance request ancillary data was truncated")]
    TruncatedDescriptors,
    #[error("instance request contains an unsupported ancillary message")]
    UnsupportedAncillaryMessage,
}

pub struct LocalListener {
    descriptor: OwnedFd,
    directory: OwnedFd,
    name: String,
    device: u64,
    inode: u64,
    owner: u32,
}

impl LocalListener {
    pub fn bind_at(
        directory: &OwnedFd,
        directory_path: &str,
        name: &str,
        owner: u32,
    ) -> Result<Self, TransportError> {
        if name.is_empty() || name.contains('/') || name.as_bytes().contains(&0) {
            return Err(TransportError::Io(
                "invalid singleton socket name".to_owned(),
            ));
        }
        match statat(directory, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => {
                if FileType::from_raw_mode(stat.st_mode) != FileType::Socket || stat.st_uid != owner
                {
                    return Err(TransportError::Io(
                        "unexpected object at singleton socket path".to_owned(),
                    ));
                }
                unlinkat(directory, name, AtFlags::empty())
                    .map_err(|error| TransportError::Io(error.to_string()))?;
            }
            Err(Errno::NOENT) => {}
            Err(error) => return Err(TransportError::Io(error.to_string())),
        }
        let descriptor = socket_with(
            AddressFamily::UNIX,
            SocketType::STREAM,
            SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
            None,
        )
        .map_err(|error| TransportError::Io(error.to_string()))?;
        let path = format!("{directory_path}/{name}");
        let address = SocketAddrUnix::new(path.as_str())
            .map_err(|error| TransportError::Io(error.to_string()))?;
        bind(&descriptor, &address).map_err(|error| TransportError::Io(error.to_string()))?;
        let bound = statat(directory, name, AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|error| TransportError::Io(error.to_string()))?;
        if FileType::from_raw_mode(bound.st_mode) != FileType::Socket || bound.st_uid != owner {
            return Err(TransportError::Io(
                "invalid singleton socket metadata".to_owned(),
            ));
        }
        let configured = chmodat(
            directory,
            name,
            Mode::from_raw_mode(0o600),
            AtFlags::empty(),
        )
        .and_then(|()| listen(&descriptor, 32));
        if let Err(error) = configured {
            Self::remove_if_identity(directory, name, bound.st_dev, bound.st_ino, owner);
            return Err(TransportError::Io(error.to_string()));
        }
        let stat = statat(directory, name, AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|error| TransportError::Io(error.to_string()))?;
        if stat.st_dev != bound.st_dev
            || stat.st_ino != bound.st_ino
            || FileType::from_raw_mode(stat.st_mode) != FileType::Socket
            || stat.st_uid != owner
            || stat.st_mode & 0o777 != 0o600
        {
            Self::remove_if_identity(directory, name, bound.st_dev, bound.st_ino, owner);
            return Err(TransportError::Io(
                "invalid singleton socket metadata".to_owned(),
            ));
        }
        let directory = dup(directory).map_err(|error| TransportError::Io(error.to_string()))?;
        Ok(Self {
            descriptor,
            directory,
            name: name.to_owned(),
            device: bound.st_dev,
            inode: bound.st_ino,
            owner,
        })
    }

    pub fn accept(&self) -> Result<Option<UnixStream>, TransportError> {
        match accept_with(&self.descriptor, SocketFlags::CLOEXEC) {
            Ok(descriptor) => Ok(Some(UnixStream::from(descriptor))),
            Err(error) if error == Errno::AGAIN || error == Errno::WOULDBLOCK => Ok(None),
            Err(error) => Err(TransportError::Io(error.to_string())),
        }
    }

    fn remove_if_identity(directory: &OwnedFd, name: &str, device: u64, inode: u64, owner: u32) {
        if let Ok(stat) = statat(directory, name, AtFlags::SYMLINK_NOFOLLOW) {
            if stat.st_dev == device
                && stat.st_ino == inode
                && stat.st_uid == owner
                && FileType::from_raw_mode(stat.st_mode) == FileType::Socket
            {
                let _ = unlinkat(directory, name, AtFlags::empty());
            }
        }
    }
}

impl Drop for LocalListener {
    fn drop(&mut self) {
        Self::remove_if_identity(
            &self.directory,
            self.name.as_str(),
            self.device,
            self.inode,
            self.owner,
        );
    }
}

pub struct LocalSocket;

impl LocalSocket {
    pub fn connect(path: &str) -> Result<UnixStream, Error> {
        Self::connect_with_timeout(path, Duration::from_millis(500))
    }

    pub fn connect_with_timeout(path: &str, timeout: Duration) -> Result<UnixStream, Error> {
        if timeout.is_zero() {
            return Err(Error::new(
                ErrorKind::TimedOut,
                "unix socket connect timed out",
            ));
        }
        let descriptor = socket_with(
            AddressFamily::UNIX,
            SocketType::STREAM,
            SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
            None,
        )
        .map_err(Error::from)?;
        let address = SocketAddrUnix::new(path).map_err(Error::from)?;
        let deadline = Instant::now() + timeout;
        loop {
            match connect(&descriptor, &address) {
                Ok(()) => break,
                Err(error) if error == Errno::INPROGRESS => {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() || !Self::wait_for_connection(&descriptor, remaining)? {
                        return Err(Error::new(
                            ErrorKind::TimedOut,
                            "unix socket connect timed out",
                        ));
                    }
                    break;
                }
                Err(error) if error == Errno::AGAIN || error == Errno::WOULDBLOCK => {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err(Error::new(
                            ErrorKind::TimedOut,
                            "unix socket connect timed out",
                        ));
                    }
                    sleep(remaining.min(Duration::from_millis(5)));
                }
                Err(error) => return Err(Error::from(error)),
            }
        }
        fcntl_setfl(&descriptor, OFlags::empty()).map_err(Error::from)?;
        Ok(UnixStream::from(descriptor))
    }

    fn wait_for_connection(descriptor: &OwnedFd, timeout: Duration) -> Result<bool, Error> {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(false);
            }
            let wait = Timespec {
                tv_sec: i64::try_from(remaining.as_secs()).unwrap_or(i64::MAX),
                tv_nsec: i64::from(remaining.subsec_nanos()),
            };
            let mut descriptors = [PollFd::new(descriptor, PollFlags::OUT)];
            match poll(&mut descriptors, Some(&wait)) {
                Ok(0) => return Ok(false),
                Ok(_) => {
                    return match sockopt::socket_error(descriptor).map_err(Error::from)? {
                        Ok(()) => Ok(true),
                        Err(error) => Err(Error::from(error)),
                    };
                }
                Err(error) if error == Errno::INTR => continue,
                Err(error) => return Err(Error::from(error)),
            }
        }
    }

    pub fn peer_user_id(stream: &UnixStream) -> Result<u32, TransportError> {
        sockopt::socket_peercred(stream)
            .map(|credentials| credentials.uid.as_raw())
            .map_err(|error| TransportError::Io(error.to_string()))
    }

    pub fn set_read_timeout(stream: &UnixStream, timeout: Duration) -> Result<(), TransportError> {
        sockopt::set_socket_timeout(stream, sockopt::Timeout::Recv, Some(timeout))
            .map_err(|error| TransportError::Io(error.to_string()))
    }

    pub fn set_write_timeout(stream: &UnixStream, timeout: Duration) -> Result<(), TransportError> {
        sockopt::set_socket_timeout(stream, sockopt::Timeout::Send, Some(timeout))
            .map_err(|error| TransportError::Io(error.to_string()))
    }
}

pub struct InstanceTransport;

impl InstanceTransport {
    pub fn send_request(
        stream: &UnixStream,
        invocation: &Invocation,
        import_descriptors: &[OwnedFd],
        output_descriptors: &[OwnedFd],
    ) -> Result<(), TransportError> {
        FrameCodec::validate_descriptor_count(
            invocation,
            import_descriptors.len() + output_descriptors.len(),
        )?;
        let frame = FrameCodec::encode(invocation)?;
        if output_descriptors.len()
            != if invocation.capture_output {
                OUTPUT_DESCRIPTORS
            } else {
                0
            }
        {
            return Err(TransportError::Protocol(ProtocolError::DescriptorMismatch));
        }
        Self::validate_output_descriptors(output_descriptors)?;
        debug!(
            import_descriptors = import_descriptors.len(),
            output_descriptors = output_descriptors.len(),
            capture_output = invocation.capture_output,
            message = "sending instance protocol request"
        );
        if import_descriptors.is_empty() && output_descriptors.is_empty() {
            let mut writer = stream;
            return writer
                .write_all(&frame)
                .map_err(|error| TransportError::Io(error.to_string()));
        }

        let borrowed: Vec<BorrowedFd<'_>> = import_descriptors
            .iter()
            .chain(output_descriptors)
            .map(AsFd::as_fd)
            .collect();
        let mut control_bytes = vec![MaybeUninit::uninit(); cmsg_space!(ScmRights(borrowed.len()))];
        let mut control = SendAncillaryBuffer::new(&mut control_bytes);
        if !control.push(SendAncillaryMessage::ScmRights(&borrowed)) {
            return Err(TransportError::Protocol(ProtocolError::TooManyDescriptors));
        }
        let first = sendmsg(
            stream,
            &[IoSlice::new(&frame)],
            &mut control,
            SendFlags::empty(),
        )
        .map_err(|error| TransportError::Io(error.to_string()))?;
        if first == 0 {
            return Err(TransportError::Closed);
        }
        let mut writer = stream;
        writer
            .write_all(&frame[first..])
            .map_err(|error| TransportError::Io(error.to_string()))
    }

    pub fn receive_request(stream: &UnixStream) -> Result<RequestMessage, TransportError> {
        let mut header = [0_u8; 4];
        let mut header_slice = [IoSliceMut::new(&mut header)];
        let mut control_bytes = [MaybeUninit::uninit();
            cmsg_space!(ScmRights(MAX_IMPORT_DESCRIPTORS + OUTPUT_DESCRIPTORS))];
        let mut control = RecvAncillaryBuffer::new(&mut control_bytes);
        let result = recvmsg(
            stream,
            &mut header_slice,
            &mut control,
            RecvFlags::CMSG_CLOEXEC,
        )
        .map_err(|error| TransportError::Io(error.to_string()))?;
        if result.bytes == 0 {
            return Err(TransportError::Closed);
        }
        let mut descriptors = Vec::new();
        for message in control.drain() {
            match message {
                RecvAncillaryMessage::ScmRights(received) => descriptors.extend(received),
                _ => return Err(TransportError::UnsupportedAncillaryMessage),
            }
        }
        if result.flags.contains(ReturnFlags::CTRUNC) {
            return Err(TransportError::TruncatedDescriptors);
        }
        if descriptors.len() > MAX_IMPORT_DESCRIPTORS + OUTPUT_DESCRIPTORS {
            return Err(TransportError::Protocol(ProtocolError::TooManyDescriptors));
        }
        if result.bytes < header.len() {
            let mut reader = stream;
            reader
                .read_exact(&mut header[result.bytes..])
                .map_err(Self::map_read_error)?;
        }
        let payload_length = u32::from_be_bytes(header) as usize;
        if payload_length == 0 {
            return Err(TransportError::Protocol(ProtocolError::PayloadTooLarge));
        }
        if payload_length > MAX_FRAME_SIZE {
            return Err(TransportError::Protocol(ProtocolError::PayloadTooLarge));
        }
        let mut frame = Vec::with_capacity(payload_length + header.len());
        frame.extend_from_slice(&header);
        frame.resize(payload_length + header.len(), 0);
        let mut reader = stream;
        reader
            .read_exact(&mut frame[header.len()..])
            .map_err(Self::map_read_error)?;
        let invocation = FrameCodec::decode(&frame)?;
        FrameCodec::validate_descriptor_count(&invocation, descriptors.len())?;
        let output_count = if invocation.capture_output {
            OUTPUT_DESCRIPTORS
        } else {
            0
        };
        let output_descriptors = descriptors.split_off(descriptors.len() - output_count);
        Self::validate_output_descriptors(&output_descriptors)?;
        debug!(
            import_descriptors = descriptors.len(),
            output_descriptors = output_descriptors.len(),
            capture_output = invocation.capture_output,
            message = "received instance protocol request"
        );
        Ok(RequestMessage {
            invocation,
            import_descriptors: descriptors,
            output_descriptors,
        })
    }

    pub fn send_bridge(
        stream: &UnixStream,
        invocation: &BridgeInvocation,
        output_descriptors: &[OwnedFd],
    ) -> Result<(), TransportError> {
        let expected_descriptors = if invocation.capture_output {
            OUTPUT_DESCRIPTORS
        } else {
            0
        };
        if output_descriptors.len() != expected_descriptors {
            return Err(TransportError::Protocol(ProtocolError::DescriptorMismatch));
        }
        Self::validate_output_descriptors(output_descriptors)?;
        let frame = FrameCodec::encode_bridge(invocation)?;
        if output_descriptors.is_empty() {
            let mut writer = stream;
            return writer
                .write_all(&frame)
                .map_err(|error| TransportError::Io(error.to_string()));
        }
        let borrowed: Vec<BorrowedFd<'_>> = output_descriptors.iter().map(AsFd::as_fd).collect();
        let mut control_bytes =
            vec![MaybeUninit::uninit(); cmsg_space!(ScmRights(OUTPUT_DESCRIPTORS))];
        let mut control = SendAncillaryBuffer::new(&mut control_bytes);
        if !control.push(SendAncillaryMessage::ScmRights(&borrowed)) {
            return Err(TransportError::Protocol(ProtocolError::DescriptorMismatch));
        }
        let first = sendmsg(
            stream,
            &[IoSlice::new(&frame)],
            &mut control,
            SendFlags::empty(),
        )
        .map_err(|error| TransportError::Io(error.to_string()))?;
        if first == 0 {
            return Err(TransportError::Closed);
        }
        let mut writer = stream;
        writer
            .write_all(&frame[first..])
            .map_err(|error| TransportError::Io(error.to_string()))
    }

    pub fn send_acknowledgement(
        stream: &UnixStream,
        acknowledgement: Acknowledgement,
    ) -> Result<(), TransportError> {
        let mut writer = stream;
        writer
            .write_all(&FrameCodec::encode_acknowledgement(acknowledgement))
            .map_err(|error| TransportError::Io(error.to_string()))
    }

    pub fn receive_acknowledgement(stream: &UnixStream) -> Result<Acknowledgement, TransportError> {
        let mut value = [0_u8; 1];
        let mut reader = stream;
        reader
            .read_exact(&mut value)
            .map_err(Self::map_read_error)?;
        FrameCodec::decode_acknowledgement(&value).map_err(TransportError::from)
    }

    fn map_read_error(error: Error) -> TransportError {
        if error.kind() == ErrorKind::UnexpectedEof {
            TransportError::Closed
        } else {
            TransportError::Io(error.to_string())
        }
    }

    fn validate_output_descriptors(descriptors: &[OwnedFd]) -> Result<(), TransportError> {
        for descriptor in descriptors {
            let stat = fstat(descriptor).map_err(|error| TransportError::Io(error.to_string()))?;
            let flags =
                fcntl_getfl(descriptor).map_err(|error| TransportError::Io(error.to_string()))?;
            if !FileType::from_raw_mode(stat.st_mode).is_fifo() || !flags.contains(OFlags::WRONLY) {
                return Err(TransportError::Protocol(ProtocolError::DescriptorMismatch));
            }
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct BridgeFrameReader {
    buffered: Vec<u8>,
    output_descriptors: Vec<OwnedFd>,
}

impl BridgeFrameReader {
    pub fn try_receive(
        &mut self,
        stream: &mut UnixStream,
    ) -> Result<Option<BridgeMessage>, TransportError> {
        loop {
            if self.buffered.len() >= 4 {
                let header = self.buffered[..4]
                    .try_into()
                    .map_err(|_| TransportError::Protocol(ProtocolError::InvalidFrame))?;
                let payload_length = u32::from_be_bytes(header) as usize;
                if payload_length == 0 || payload_length > MAX_FRAME_SIZE {
                    self.buffered.clear();
                    return Err(TransportError::Protocol(ProtocolError::PayloadTooLarge));
                }
                let frame_length = payload_length + 4;
                if self.buffered.len() >= frame_length {
                    let frame: Vec<u8> = self.buffered.drain(..frame_length).collect();
                    let invocation = FrameCodec::decode_bridge(&frame)?;
                    let expected = if invocation.capture_output {
                        OUTPUT_DESCRIPTORS
                    } else {
                        0
                    };
                    if self.output_descriptors.len() != expected {
                        self.output_descriptors.clear();
                        return Err(TransportError::Protocol(ProtocolError::DescriptorMismatch));
                    }
                    InstanceTransport::validate_output_descriptors(&self.output_descriptors)?;
                    return Ok(Some(BridgeMessage {
                        invocation,
                        output_descriptors: take(&mut self.output_descriptors),
                    }));
                }
            }

            let mut bytes = [0_u8; 8192];
            let mut slices = [IoSliceMut::new(&mut bytes)];
            let mut control_bytes =
                [MaybeUninit::uninit(); cmsg_space!(ScmRights(OUTPUT_DESCRIPTORS))];
            let mut control = RecvAncillaryBuffer::new(&mut control_bytes);
            let result = match recvmsg(&*stream, &mut slices, &mut control, RecvFlags::CMSG_CLOEXEC)
            {
                Ok(result) => result,
                Err(error) if error == Errno::AGAIN || error == Errno::WOULDBLOCK => {
                    return Ok(None);
                }
                Err(error) if error == Errno::INTR => continue,
                Err(error) => return Err(TransportError::Io(error.to_string())),
            };
            if result.bytes == 0 {
                return Err(TransportError::Closed);
            }
            for message in control.drain() {
                match message {
                    RecvAncillaryMessage::ScmRights(received) => {
                        self.output_descriptors.extend(received)
                    }
                    _ => return Err(TransportError::UnsupportedAncillaryMessage),
                }
            }
            if result.flags.contains(ReturnFlags::CTRUNC)
                || self.output_descriptors.len() > OUTPUT_DESCRIPTORS
            {
                self.output_descriptors.clear();
                return Err(TransportError::TruncatedDescriptors);
            }
            self.buffered.extend_from_slice(&bytes[..result.bytes]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BridgeFrameReader, InstanceTransport, LocalSocket, TransportError};
    use crate::{
        types::{Acknowledgement, Invocation, OUTPUT_DESCRIPTORS},
        FrameCodec, ProtocolError,
    };
    use rustix::{
        cmsg_space,
        fd::{AsFd, OwnedFd},
        fs::{fcntl_getfl, OFlags},
        io::{fcntl_getfd, FdFlags, IoSlice},
        net::{sendmsg, SendAncillaryBuffer, SendAncillaryMessage, SendFlags},
        pipe::{pipe_with, PipeFlags},
    };
    use std::{
        fs::{self, File},
        io::Write,
        mem::MaybeUninit,
        os::unix::{fs::MetadataExt, net::UnixStream},
        thread,
        time::Duration,
    };

    fn descriptor() -> OwnedFd {
        OwnedFd::from(File::open("/dev/null").expect("open descriptor source"))
    }

    fn invocation(imports: Vec<String>) -> Invocation {
        FrameCodec::encode_arguments(&["/usr/bin/probe".into()], &["--ready".into()], imports)
            .expect("valid invocation")
    }

    #[test]
    fn request_transport_preserves_import_descriptors() {
        let (sender, receiver) = UnixStream::pair().expect("socket pair");
        let source = descriptor();
        let name = format!("import-{}", "a".repeat(32));
        let request = invocation(vec![name]);
        InstanceTransport::send_request(&sender, &request, &[source], &[]).expect("send request");
        let decoded = InstanceTransport::receive_request(&receiver).expect("receive request");
        assert_eq!(decoded.invocation, request);
        assert_eq!(decoded.import_descriptors.len(), 1);
        assert!(fcntl_getfd(&decoded.import_descriptors[0])
            .expect("received descriptor flags")
            .contains(FdFlags::CLOEXEC));
    }

    #[test]
    fn request_transport_handles_a_short_header_read() {
        let (sender, receiver) = UnixStream::pair().expect("socket pair");
        let request = invocation(Vec::new());
        let frame = FrameCodec::encode(&request).expect("encoded frame");
        let writer = thread::spawn(move || {
            let mut sender = sender;
            sender.write_all(&frame[..1]).expect("write first byte");
            thread::sleep(Duration::from_millis(20));
            sender
                .write_all(&frame[1..])
                .expect("write remaining frame");
        });
        let decoded = InstanceTransport::receive_request(&receiver).expect("receive request");
        writer.join().expect("writer thread");
        assert_eq!(decoded.invocation, request);
        assert!(decoded.import_descriptors.is_empty());
    }

    #[test]
    fn request_transport_rejects_truncated_fd_control_data() {
        let (sender, receiver) = UnixStream::pair().expect("socket pair");
        let source = descriptor();
        let request = invocation(Vec::new());
        let frame = FrameCodec::encode(&request).expect("encoded frame");
        let borrowed: Vec<_> = (0..64).map(|_| source.as_fd()).collect();
        let mut control_bytes = vec![MaybeUninit::uninit(); cmsg_space!(ScmRights(borrowed.len()))];
        let mut control = SendAncillaryBuffer::new(&mut control_bytes);
        assert!(control.push(SendAncillaryMessage::ScmRights(&borrowed)));
        sendmsg(
            &sender,
            &[IoSlice::new(&frame)],
            &mut control,
            SendFlags::empty(),
        )
        .expect("send oversized descriptor batch");
        let result = InstanceTransport::receive_request(&receiver);
        assert!(
            matches!(&result, Err(TransportError::TruncatedDescriptors)),
            "unexpected oversized descriptor result: {result:?}"
        );
    }

    #[test]
    fn request_transport_rejects_descriptor_name_mismatch() {
        let (sender, receiver) = UnixStream::pair().expect("socket pair");
        let frame = FrameCodec::encode(&invocation(vec![format!("import-{}", "b".repeat(32))]))
            .expect("encoded frame");
        let mut sender = sender;
        sender
            .write_all(&frame)
            .expect("write frame without descriptor");
        assert!(matches!(
            InstanceTransport::receive_request(&receiver),
            Err(TransportError::Protocol(ProtocolError::DescriptorMismatch))
        ));
    }

    #[test]
    fn bridge_reader_keeps_partial_frames_between_reads() {
        let (sender, mut receiver) = UnixStream::pair().expect("socket pair");
        receiver.set_nonblocking(true).expect("nonblocking socket");
        let bridge = FrameCodec::to_bridge(&invocation(Vec::new())).expect("bridge request");
        let frame = FrameCodec::encode_bridge(&bridge).expect("encoded bridge request");
        let mut reader = BridgeFrameReader::default();
        let mut sender = sender;
        sender.write_all(&frame[..2]).expect("write partial header");
        assert!(reader
            .try_receive(&mut receiver)
            .expect("incomplete frame")
            .is_none());
        sender
            .write_all(&frame[2..])
            .expect("write remaining frame");
        let message = reader
            .try_receive(&mut receiver)
            .expect("complete frame")
            .expect("bridge request");
        assert_eq!(message.invocation, bridge);
        assert!(message.output_descriptors.is_empty());
    }

    #[test]
    fn bridge_transfers_exactly_two_write_only_output_pipes() {
        let (sender, mut receiver) = UnixStream::pair().expect("socket pair");
        receiver.set_nonblocking(true).expect("nonblocking socket");
        let (_, stdout_write) = pipe_with(PipeFlags::CLOEXEC).expect("stdout pipe");
        let (_, stderr_write) = pipe_with(PipeFlags::CLOEXEC).expect("stderr pipe");
        let request = FrameCodec::encode_forwarded_arguments(
            &["/usr/bin/probe".into()],
            &["--forwarded".into()],
            Vec::new(),
            true,
        )
        .expect("forward request");
        let bridge = FrameCodec::to_bridge(&request).expect("bridge request");
        InstanceTransport::send_bridge(&sender, &bridge, &[stdout_write, stderr_write])
            .expect("send output pipes");

        let mut reader = BridgeFrameReader::default();
        let message = reader
            .try_receive(&mut receiver)
            .expect("receive bridge request")
            .expect("complete bridge request");
        assert_eq!(message.invocation, bridge);
        assert_eq!(message.output_descriptors.len(), OUTPUT_DESCRIPTORS);
        for descriptor in &message.output_descriptors {
            assert!(fcntl_getfd(descriptor)
                .expect("received descriptor flags")
                .contains(FdFlags::CLOEXEC));
            assert!(fcntl_getfl(descriptor)
                .expect("received descriptor mode")
                .contains(OFlags::WRONLY));
        }
    }

    #[test]
    fn acknowledgement_is_one_validated_byte() {
        let (sender, receiver) = UnixStream::pair().expect("socket pair");
        InstanceTransport::send_acknowledgement(&sender, Acknowledgement::Accepted)
            .expect("send acknowledgement");
        assert_eq!(
            InstanceTransport::receive_acknowledgement(&receiver).expect("receive acknowledgement"),
            Acknowledgement::Accepted
        );
    }

    #[test]
    fn local_socket_reports_peer_user_id() {
        let (left, right) = UnixStream::pair().expect("socket pair");
        let user_id = fs::metadata(".").expect("current directory metadata").uid();
        assert_eq!(
            LocalSocket::peer_user_id(&left).expect("peer credentials"),
            user_id
        );
        drop(right);
    }
}
