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
    #[serde(default)]
    pub once: bool,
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

    pub(super) fn request_line(module: &str, once: bool) -> Result<Vec<u8>, String> {
        if !Self::supports(module) {
            return Err(format!("unknown module '{module}'"));
        }
        let request = SubscribeRequest {
            version: Self::version(),
            module: module.to_owned(),
            once,
        };
        let mut encoded = to_vec(&request).map_err(|error| error.to_string())?;
        encoded.push(b'\n');
        Ok(encoded)
    }

    pub(super) fn parse_request(input: &str) -> Result<SubscribeRequest, String> {
        let request: SubscribeRequest = from_str(input).map_err(|error| error.to_string())?;
        Self::validate(&request)?;
        Ok(request)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(untagged)]
enum Classes {
    Single(String),
    Multiple(Vec<String>),
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ModuleState {
    text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    tooltip: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    class: Option<Classes>,
    #[serde(skip_serializing_if = "Option::is_none")]
    alt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    percentage: Option<f64>,
}

impl ModuleState {
    pub(super) fn hidden() -> Self {
        Self::new(String::new(), None, None, None, None)
    }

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
            class: class.map(|value| {
                if value.contains(' ') {
                    Classes::Multiple(value.split_whitespace().map(str::to_owned).collect())
                } else {
                    Classes::Single(value)
                }
            }),
            alt,
            percentage,
        }
    }

    pub(super) fn with_target(mut self, target: &str) -> Self {
        self.alt = Some(target.to_owned());
        self
    }

    pub(super) fn target(&self) -> Option<&str> {
        self.alt.as_deref()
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
            Protocol::parse_request(r#"{"version":1,"module":"cpu"}"#)
                .unwrap()
                .module,
            "cpu"
        );
        assert!(Protocol::request_line("missing", false).is_err());
    }

    #[test]
    fn power_classes_round_trip_as_an_array() {
        let state = ModuleState::new(
            "80W".to_owned(),
            None,
            Some("discharging high".to_owned()),
            None,
            None,
        );
        let line = to_string(&state).unwrap();
        assert_eq!(line, r#"{"text":"80W","class":["discharging","high"]}"#);
        assert_eq!(ModuleState::parse_json_line(&line).unwrap(), state);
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
