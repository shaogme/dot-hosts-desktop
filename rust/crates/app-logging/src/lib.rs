mod format;
mod writer;

pub use format::{LogFormat, LogLevel};
pub use writer::EventSink;

use crate::{format::EventFormatter, writer::EventWriterFactory};
use std::{
    env,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};
use tracing::warn;
use tracing_subscriber::{fmt, layer::SubscriberExt, registry, util::SubscriberInitExt};

static INITIALIZED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Debug)]
pub struct LoggingConfig {
    component: String,
    level: LogLevel,
    format: LogFormat,
    app_id: Option<String>,
    entry: Option<String>,
    instance_key: Option<String>,
}

impl LoggingConfig {
    pub fn new(component: impl Into<String>, level: LogLevel, format: LogFormat) -> Self {
        Self {
            component: component.into(),
            level,
            format,
            app_id: None,
            entry: None,
            instance_key: None,
        }
    }

    pub fn set_app_context(&mut self, app_id: String, entry: String) {
        self.app_id = Some(app_id);
        self.entry = Some(entry);
    }

    pub fn set_instance_key(&mut self, key: String) {
        self.instance_key = Some(key);
    }

    pub fn from_env(component: impl Into<String>) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();
        let level = env::var("MANAGED_APP_LOG_LEVEL")
            .ok()
            .map(|value| match value.parse() {
                Ok(level) => level,
                Err(()) => {
                    warnings.push("invalid MANAGED_APP_LOG_LEVEL; using info".to_owned());
                    LogLevel::Info
                }
            })
            .unwrap_or(LogLevel::Info);
        let format = env::var("MANAGED_APP_LOG_FORMAT")
            .ok()
            .map(|value| match value.parse() {
                Ok(format) => format,
                Err(()) => {
                    warnings.push("invalid MANAGED_APP_LOG_FORMAT; using json".to_owned());
                    LogFormat::Json
                }
            })
            .unwrap_or(LogFormat::Json);
        let mut config = Self::new(component, level, format);
        config.app_id = env::var("MANAGED_APP_ID").ok();
        config.entry = env::var("MANAGED_APP_ENTRY").ok();
        config.instance_key = env::var("MANAGED_APP_INSTANCE_KEY").ok();
        (config, warnings)
    }
}

pub fn init(config: LoggingConfig, sink: Option<Arc<dyn EventSink>>) -> Result<(), String> {
    let filter = config.level.filter();
    let writer = EventWriterFactory::new(sink);
    let formatter = EventFormatter::new(config);
    registry()
        .with(fmt::layer().event_format(formatter).with_writer(writer))
        .with(filter)
        .try_init()
        .map_err(|error| error.to_string())?;
    INITIALIZED.store(true, Ordering::Release);
    Ok(())
}

pub fn is_initialized() -> bool {
    INITIALIZED.load(Ordering::Acquire)
}

pub fn add_sink(sink: Arc<dyn EventSink>) -> Result<(), String> {
    EventWriterFactory::add_sink(sink)
}

pub fn init_from_env(component: impl Into<String>) -> Result<(), String> {
    let (config, warnings) = LoggingConfig::from_env(component);
    init(config, None)?;
    for warning in warnings {
        warn!(message = warning.as_str());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{LogFormat, LogLevel};

    #[test]
    fn parses_supported_levels_and_formats() {
        for level in ["trace", "debug", "info", "warn", "error", "off"] {
            assert!(level.parse::<LogLevel>().is_ok());
        }
        for format in ["json", "text"] {
            assert!(format.parse::<LogFormat>().is_ok());
        }
        assert!("verbose".parse::<LogLevel>().is_err());
        assert!("plain".parse::<LogFormat>().is_err());
    }
}
