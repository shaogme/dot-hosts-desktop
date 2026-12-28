use serde::{Deserialize, Serialize};
use serde_json::{from_str, to_vec};

pub const PROTOCOL_VERSION: u32 = 1;
pub const MODULES: &[&str] = &[
    "cpu",
    "memory",
    "network",
    "netspeed",
    "bluetooth",
    "audio",
    "backlight",
    "battery",
    "power",
    "clock",
    "media",
    "gamemode",
    "window",
    "workspaces",
];

#[derive(Debug, Deserialize, Serialize)]
pub struct SubscribeRequest {
    pub version: u32,
    pub module: String,
}

pub(super) struct Protocol;

impl Protocol {
    pub(super) const fn version() -> u32 {
        PROTOCOL_VERSION
    }

    pub(super) fn supports(module: &str) -> bool {
        MODULES.contains(&module)
    }

    pub(super) fn module_count() -> usize {
        MODULES.len()
    }

    pub(super) fn validate(request: &SubscribeRequest) -> Result<&str, String> {
        if request.version != PROTOCOL_VERSION {
            return Err(format!("unsupported protocol version {}", request.version));
        }
        if !Self::supports(&request.module) {
            return Err(format!("unknown module '{}'", request.module));
        }
        Ok(&request.module)
    }

    pub(super) fn request_line(module: &str) -> Result<Vec<u8>, String> {
        if !Self::supports(module) {
            return Err(format!("unknown module '{module}'"));
        }
        let request = SubscribeRequest {
            version: Self::version(),
            module: module.to_owned(),
        };
        let mut encoded = to_vec(&request).map_err(|error| error.to_string())?;
        encoded.push(b'\n');
        Ok(encoded)
    }

    pub(super) fn parse_request(input: &str) -> Result<String, String> {
        let request: SubscribeRequest = from_str(input).map_err(|error| error.to_string())?;
        Self::validate(&request).map(str::to_owned)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ModuleState {
    text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    tooltip: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    class: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    alt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    percentage: Option<f64>,
}

impl ModuleState {
    pub(super) fn new(
        text: String,
        tooltip: Option<String>,
        class: Option<String>,
        alt: Option<String>,
        percentage: Option<f64>,
    ) -> Self {
        Self {
            text,
            tooltip,
            class,
            alt,
            percentage,
        }
    }

    pub(super) fn json_line(&self) -> Result<Vec<u8>, String> {
        let mut encoded = to_vec(self).map_err(|error| error.to_string())?;
        encoded.push(b'\n');
        Ok(encoded)
    }

    pub(super) fn parse_json_line(input: &str) -> Result<Self, String> {
        from_str(input).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::{ModuleState, Protocol, SubscribeRequest};
    use serde_json::{from_value, json, to_string};

    #[test]
    fn protocol_is_versioned_and_lists_all_streams() {
        let request: SubscribeRequest = from_value(json!({
            "version": Protocol::version(),
            "module": "cpu"
        }))
        .expect("subscribe request should deserialize");

        assert_eq!(request.version, 1);
        assert!(Protocol::supports(&request.module));
        assert_eq!(Protocol::module_count(), 14);
        assert_eq!(Protocol::validate(&request).unwrap(), "cpu");
        assert_eq!(
            Protocol::parse_request(r#"{"version":1,"module":"cpu"}"#).unwrap(),
            "cpu"
        );
        assert!(Protocol::request_line("missing").is_err());
    }

    #[test]
    fn waybar_state_omits_optional_fields() {
        let state = ModuleState::new("test".to_owned(), None, None, None, None);

        assert_eq!(to_string(&state).unwrap(), r#"{"text":"test"}"#);
        assert_eq!(state.json_line().unwrap(), b"{\"text\":\"test\"}\n");
        assert_eq!(
            ModuleState::parse_json_line(r#"{"text":"test"}"#).unwrap(),
            state
        );
    }
}
