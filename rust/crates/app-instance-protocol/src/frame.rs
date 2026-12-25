use crate::types::{
    Acknowledgement, BridgeInvocation, DecodedBridgeInvocation, DecodedInvocation, Invocation,
    MAX_FRAME_SIZE, MAX_IMPORT_DESCRIPTORS, OUTPUT_DESCRIPTORS, PROTOCOL_VERSION,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{from_slice, to_vec};
use std::{
    collections::BTreeSet,
    ffi::OsString,
    os::unix::ffi::{OsStrExt, OsStringExt},
};
use thiserror::Error;

#[derive(Debug, Error, Eq, PartialEq)]
pub enum ProtocolError {
    #[error("invalid JSON request: {0}")]
    Json(String),
    #[error("instance protocol version {0} is not supported")]
    UnsupportedVersion(u16),
    #[error("instance frame must contain one complete length-prefixed payload")]
    InvalidFrame,
    #[error("instance request payload exceeds the 1 MiB limit")]
    PayloadTooLarge,
    #[error("instance request has no command")]
    EmptyCommand,
    #[error("instance request contains invalid base64 argv")]
    InvalidArgumentEncoding,
    #[error("instance request argv contains a forbidden control byte")]
    ForbiddenArgumentByte,
    #[error("instance request imports contain an invalid name")]
    InvalidImportName,
    #[error("instance request imports contain duplicate names")]
    DuplicateImport,
    #[error("instance request import descriptors do not match import names")]
    DescriptorMismatch,
    #[error("instance request exceeds the 32 descriptor limit")]
    TooManyDescriptors,
    #[error("invalid instance acknowledgement byte")]
    InvalidAcknowledgement,
    #[error("invalid FileChooser session request")]
    InvalidFileChooserRequest,
    #[error("invalid FileChooser terminal descriptor")]
    InvalidFileChooserTerminal,
}

pub struct FrameCodec;

impl FrameCodec {
    pub fn encode(invocation: &Invocation) -> Result<Vec<u8>, ProtocolError> {
        Self::validate(invocation)?;
        Self::encode_payload(invocation)
    }

    pub fn decode(frame: &[u8]) -> Result<Invocation, ProtocolError> {
        let invocation: Invocation = Self::decode_payload(frame)?;
        Self::validate(&invocation)?;
        Ok(invocation)
    }

    pub fn to_bridge(invocation: &Invocation) -> Result<BridgeInvocation, ProtocolError> {
        Self::validate(invocation)?;
        Ok(BridgeInvocation {
            version: invocation.version,
            command: invocation.command.clone(),
            arguments: invocation.arguments.clone(),
            capture_output: invocation.capture_output,
        })
    }

    pub fn encode_bridge(invocation: &BridgeInvocation) -> Result<Vec<u8>, ProtocolError> {
        Self::validate_bridge(invocation)?;
        Self::encode_payload(invocation)
    }

    pub fn decode_bridge(frame: &[u8]) -> Result<BridgeInvocation, ProtocolError> {
        let invocation: BridgeInvocation = Self::decode_payload(frame)?;
        Self::validate_bridge(&invocation)?;
        Ok(invocation)
    }

    pub fn encode_arguments(
        command: &[OsString],
        arguments: &[OsString],
        imports: Vec<String>,
    ) -> Result<Invocation, ProtocolError> {
        let invocation = Invocation {
            version: PROTOCOL_VERSION,
            command: Self::encode_os_arguments(command),
            arguments: Self::encode_os_arguments(arguments),
            imports,
            capture_output: false,
        };
        Self::validate(&invocation)?;
        Ok(invocation)
    }

    pub fn encode_forwarded_arguments(
        command: &[OsString],
        arguments: &[OsString],
        imports: Vec<String>,
        capture_output: bool,
    ) -> Result<Invocation, ProtocolError> {
        let mut invocation = Self::encode_arguments(command, arguments, imports)?;
        invocation.capture_output = capture_output;
        Self::validate(&invocation)?;
        Ok(invocation)
    }

    pub fn decode_arguments(invocation: &Invocation) -> Result<DecodedInvocation, ProtocolError> {
        Self::validate(invocation)?;
        let command = Self::decode_os_arguments(&invocation.command)?;
        let arguments = Self::decode_os_arguments(&invocation.arguments)?;
        if command
            .first()
            .is_none_or(|argument| argument.as_os_str().is_empty())
        {
            return Err(ProtocolError::EmptyCommand);
        }
        Ok(DecodedInvocation {
            command,
            arguments,
            imports: invocation.imports.clone(),
            capture_output: invocation.capture_output,
        })
    }

    pub fn decode_bridge_arguments(
        invocation: &BridgeInvocation,
    ) -> Result<DecodedBridgeInvocation, ProtocolError> {
        Self::validate_bridge(invocation)?;
        Ok(DecodedBridgeInvocation {
            command: Self::decode_os_arguments(&invocation.command)?,
            arguments: Self::decode_os_arguments(&invocation.arguments)?,
            capture_output: invocation.capture_output,
        })
    }

    pub fn validate_descriptor_count(
        invocation: &Invocation,
        descriptor_count: usize,
    ) -> Result<(), ProtocolError> {
        Self::validate(invocation)?;
        if descriptor_count > MAX_IMPORT_DESCRIPTORS + OUTPUT_DESCRIPTORS {
            return Err(ProtocolError::TooManyDescriptors);
        }
        let output_count = if invocation.capture_output {
            OUTPUT_DESCRIPTORS
        } else {
            0
        };
        if descriptor_count != invocation.imports.len() + output_count {
            return Err(ProtocolError::DescriptorMismatch);
        }
        Ok(())
    }

    pub fn encode_acknowledgement(value: Acknowledgement) -> [u8; 1] {
        [match value {
            Acknowledgement::Rejected => 0,
            Acknowledgement::Accepted => 1,
        }]
    }

    pub fn decode_acknowledgement(value: &[u8]) -> Result<Acknowledgement, ProtocolError> {
        match value {
            [0] => Ok(Acknowledgement::Rejected),
            [1] => Ok(Acknowledgement::Accepted),
            _ => Err(ProtocolError::InvalidAcknowledgement),
        }
    }

    fn encode_payload<T: Serialize>(invocation: &T) -> Result<Vec<u8>, ProtocolError> {
        let payload = to_vec(invocation).map_err(|error| ProtocolError::Json(error.to_string()))?;
        if payload.is_empty() || payload.len() > MAX_FRAME_SIZE {
            return Err(ProtocolError::PayloadTooLarge);
        }
        let length = payload.len() as u32;
        let mut frame = Vec::with_capacity(payload.len() + 4);
        frame.extend_from_slice(&length.to_be_bytes());
        frame.extend_from_slice(&payload);
        Ok(frame)
    }

    fn decode_payload<T: DeserializeOwned>(frame: &[u8]) -> Result<T, ProtocolError> {
        if frame.len() < 4 {
            return Err(ProtocolError::InvalidFrame);
        }
        let length_bytes: [u8; 4] = frame[..4]
            .try_into()
            .map_err(|_| ProtocolError::InvalidFrame)?;
        let payload_length = u32::from_be_bytes(length_bytes) as usize;
        if payload_length == 0 || payload_length > MAX_FRAME_SIZE {
            return Err(ProtocolError::PayloadTooLarge);
        }
        if frame.len() != payload_length + 4 {
            return Err(ProtocolError::InvalidFrame);
        }
        from_slice(&frame[4..]).map_err(|error| ProtocolError::Json(error.to_string()))
    }

    fn validate(invocation: &Invocation) -> Result<(), ProtocolError> {
        Self::validate_argv(
            invocation.version,
            &invocation.command,
            &invocation.arguments,
        )?;
        if invocation.imports.len() > MAX_IMPORT_DESCRIPTORS {
            return Err(ProtocolError::TooManyDescriptors);
        }
        let mut seen = BTreeSet::new();
        for name in &invocation.imports {
            if !Self::valid_import_name(name) {
                return Err(ProtocolError::InvalidImportName);
            }
            if !seen.insert(name) {
                return Err(ProtocolError::DuplicateImport);
            }
        }
        Ok(())
    }

    fn validate_bridge(invocation: &BridgeInvocation) -> Result<(), ProtocolError> {
        Self::validate_argv(
            invocation.version,
            &invocation.command,
            &invocation.arguments,
        )
    }

    fn validate_argv(
        version: u16,
        command: &[String],
        arguments: &[String],
    ) -> Result<(), ProtocolError> {
        if version != PROTOCOL_VERSION {
            return Err(ProtocolError::UnsupportedVersion(version));
        }
        if command.is_empty() {
            return Err(ProtocolError::EmptyCommand);
        }
        for encoded in command.iter().chain(arguments) {
            let decoded = STANDARD
                .decode(encoded)
                .map_err(|_| ProtocolError::InvalidArgumentEncoding)?;
            if decoded.iter().any(|byte| *byte <= 0x1f || *byte == 0x7f) {
                return Err(ProtocolError::ForbiddenArgumentByte);
            }
        }
        if Self::decode_one(&command[0])?.is_empty() {
            return Err(ProtocolError::EmptyCommand);
        }
        Ok(())
    }

    fn encode_os_arguments(values: &[OsString]) -> Vec<String> {
        values
            .iter()
            .map(|value| STANDARD.encode(value.as_bytes()))
            .collect()
    }

    fn decode_os_arguments(values: &[String]) -> Result<Vec<OsString>, ProtocolError> {
        values.iter().map(|value| Self::decode_one(value)).collect()
    }

    fn decode_one(value: &str) -> Result<OsString, ProtocolError> {
        STANDARD
            .decode(value)
            .map(OsString::from_vec)
            .map_err(|_| ProtocolError::InvalidArgumentEncoding)
    }

    fn valid_import_name(name: &str) -> bool {
        let Some(rest) = name.strip_prefix("import-") else {
            return false;
        };
        let mut pieces = rest.split('.');
        let Some(random) = pieces.next() else {
            return false;
        };
        let suffixes: Vec<&str> = pieces.collect();
        random.len() == 32
            && random
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            && suffixes.len() <= 4
            && suffixes.iter().all(|part| {
                !part.is_empty()
                    && part.len() <= 32
                    && part
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"_+-".contains(&byte))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{FrameCodec, ProtocolError};
    use crate::types::{Acknowledgement, BridgeInvocation, Invocation, MAX_FRAME_SIZE};
    use std::{
        ffi::OsString,
        os::unix::ffi::{OsStrExt, OsStringExt},
        slice::from_ref,
    };

    fn invocation() -> Invocation {
        Invocation {
            version: 3,
            command: vec!["L3Vzci9iaW4vcHJvYmU=".to_owned()],
            arguments: vec!["LS1vcHRpb24=".to_owned()],
            imports: Vec::new(),
            capture_output: false,
        }
    }

    #[test]
    fn frame_uses_big_endian_length_and_round_trips() {
        let request = invocation();
        let frame = FrameCodec::encode(&request).expect("encoded frame");
        let payload_length = u32::from_be_bytes(frame[..4].try_into().expect("header"));
        assert_eq!(payload_length as usize, frame.len() - 4);
        assert_eq!(FrameCodec::decode(&frame).expect("decoded frame"), request);
    }

    #[test]
    fn argv_preserves_non_utf8_bytes_and_rejects_control_bytes() {
        let raw = OsString::from_vec(vec![b'f', 0xff]);
        let request = FrameCodec::encode_arguments(from_ref(&raw), from_ref(&raw), Vec::new())
            .expect("valid argv");
        let decoded = FrameCodec::decode_arguments(&request).expect("decoded argv");
        assert_eq!(decoded.command[0].as_bytes(), raw.as_bytes());
        assert_eq!(decoded.arguments[0].as_bytes(), raw.as_bytes());

        let invalid = Invocation {
            arguments: vec!["Cg==".to_owned()],
            ..invocation()
        };
        assert_eq!(
            FrameCodec::encode(&invalid),
            Err(ProtocolError::ForbiddenArgumentByte)
        );
    }

    #[test]
    fn rejects_incomplete_oversized_and_trailing_frames() {
        assert_eq!(
            FrameCodec::decode(&[0, 0, 0]),
            Err(ProtocolError::InvalidFrame)
        );
        assert_eq!(
            FrameCodec::decode(&u32::MAX.to_be_bytes()),
            Err(ProtocolError::PayloadTooLarge)
        );
        assert_eq!(
            FrameCodec::decode(&((MAX_FRAME_SIZE as u32 + 1).to_be_bytes())),
            Err(ProtocolError::PayloadTooLarge)
        );
        assert_eq!(
            FrameCodec::decode(&[0, 0, 0, 8, b'{']),
            Err(ProtocolError::InvalidFrame)
        );
        let mut trailing = FrameCodec::encode(&invocation()).expect("frame");
        trailing.push(0);
        assert_eq!(
            FrameCodec::decode(&trailing),
            Err(ProtocolError::InvalidFrame)
        );
    }

    #[test]
    fn checks_protocol_version_import_names_and_descriptor_counts() {
        let mut request = invocation();
        request.version = 2;
        assert_eq!(
            FrameCodec::encode(&request),
            Err(ProtocolError::UnsupportedVersion(2))
        );

        let mut request = invocation();
        request.imports = vec!["import-0123456789abcdef0123456789abcdef.txt".to_owned()];
        assert_eq!(FrameCodec::validate_descriptor_count(&request, 1), Ok(()));
        assert_eq!(
            FrameCodec::validate_descriptor_count(&request, 0),
            Err(ProtocolError::DescriptorMismatch)
        );
        request.imports.push(request.imports[0].clone());
        assert_eq!(
            FrameCodec::validate_descriptor_count(&request, 2),
            Err(ProtocolError::DuplicateImport)
        );

        request.imports = (0..=32)
            .map(|index| format!("import-{index:032x}"))
            .collect();
        assert_eq!(
            FrameCodec::validate_descriptor_count(&request, 33),
            Err(ProtocolError::TooManyDescriptors)
        );
    }

    #[test]
    fn host_import_request_is_reduced_before_the_runner_bridge() {
        let mut request = invocation();
        request.imports = vec!["import-0123456789abcdef0123456789abcdef.txt".to_owned()];
        let host_frame = FrameCodec::encode(&request).expect("host request");
        assert!(FrameCodec::decode_bridge(&host_frame).is_err());

        let bridge = FrameCodec::to_bridge(&request).expect("stripped bridge request");
        assert_eq!(bridge.version, request.version);
        assert_eq!(bridge.command, request.command);
        assert_eq!(bridge.arguments, request.arguments);
        let bridge_frame = FrameCodec::encode_bridge(&bridge).expect("bridge frame");
        assert_eq!(
            FrameCodec::decode_bridge(&bridge_frame),
            Ok(BridgeInvocation {
                version: 3,
                command: request.command.clone(),
                arguments: request.arguments.clone(),
                capture_output: false,
            })
        );
        let decoded = FrameCodec::decode_bridge_arguments(&bridge).expect("decoded bridge argv");
        assert_eq!(decoded.command[0], "/usr/bin/probe");
        assert_eq!(decoded.arguments[0], "--option");
    }

    #[test]
    fn acknowledgement_is_exactly_one_byte() {
        assert_eq!(
            FrameCodec::encode_acknowledgement(Acknowledgement::Accepted),
            [1]
        );
        assert_eq!(
            FrameCodec::decode_acknowledgement(&[0]),
            Ok(Acknowledgement::Rejected)
        );
        assert_eq!(
            FrameCodec::decode_acknowledgement(&[1, 0]),
            Err(ProtocolError::InvalidAcknowledgement)
        );
    }
}
