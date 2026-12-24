use crate::LoggingConfig;
use serde_json::{from_str, to_string, Map, Value};
use std::{
    collections::BTreeMap,
    fmt::{self, Debug, Write as FmtWrite},
    process,
    str::FromStr,
    time::{SystemTime, UNIX_EPOCH},
};
use tracing::{
    field::{Field, Visit},
    Event, Subscriber,
};
use tracing_subscriber::{
    filter::LevelFilter,
    fmt::{
        format::{FormatEvent, FormatFields, Writer},
        FmtContext,
    },
    registry::LookupSpan,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
    Off,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LogFormat {
    Json,
    Text,
}

#[derive(Clone, Debug)]
pub(super) struct EventContext {
    component: String,
    format: LogFormat,
    app_id: Option<String>,
    entry: Option<String>,
    instance_key: Option<String>,
}

#[derive(Default)]
struct EventFields {
    message: Option<String>,
    values: BTreeMap<String, Value>,
}

pub(super) struct EventFormatter {
    context: EventContext,
}

impl LogLevel {
    pub(super) fn filter(self) -> LevelFilter {
        match self {
            Self::Trace => LevelFilter::TRACE,
            Self::Debug => LevelFilter::DEBUG,
            Self::Info => LevelFilter::INFO,
            Self::Warn => LevelFilter::WARN,
            Self::Error => LevelFilter::ERROR,
            Self::Off => LevelFilter::OFF,
        }
    }
}

impl FromStr for LogLevel {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "trace" => Ok(Self::Trace),
            "debug" => Ok(Self::Debug),
            "info" => Ok(Self::Info),
            "warn" => Ok(Self::Warn),
            "error" => Ok(Self::Error),
            "off" => Ok(Self::Off),
            _ => Err(()),
        }
    }
}

impl FromStr for LogFormat {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "json" => Ok(Self::Json),
            "text" => Ok(Self::Text),
            _ => Err(()),
        }
    }
}

impl EventFormatter {
    pub(super) fn new(config: LoggingConfig) -> Self {
        Self {
            context: EventContext {
                component: config.component,
                format: config.format,
                app_id: config.app_id,
                entry: config.entry,
                instance_key: config.instance_key,
            },
        }
    }

    fn json_event(&self, event: &Event<'_>, fields: EventFields) -> Result<String, fmt::Error> {
        let mut output = Map::new();
        output.insert("schemaVersion".to_owned(), Value::from(1));
        output.insert("timestamp".to_owned(), Value::from(timestamp()));
        output.insert(
            "level".to_owned(),
            Value::from(event.metadata().level().as_str().to_ascii_lowercase()),
        );
        output.insert("target".to_owned(), Value::from(event.metadata().target()));
        output.insert(
            "component".to_owned(),
            Value::from(self.context.component.clone()),
        );
        output.insert("pid".to_owned(), Value::from(process::id()));
        output.insert(
            "message".to_owned(),
            Value::from(fields.message.unwrap_or_default()),
        );
        self.insert_context(&mut output);
        if !fields.values.is_empty() {
            output.insert(
                "fields".to_owned(),
                Value::Object(fields.values.into_iter().collect()),
            );
        }
        to_string(&Value::Object(output)).map_err(|_| fmt::Error)
    }

    fn text_event(&self, event: &Event<'_>, fields: EventFields) -> String {
        let mut output = format!(
            "{} {} {} component={} pid={}",
            timestamp(),
            event.metadata().level(),
            event.metadata().target(),
            self.context.component,
            process::id()
        );
        if let Some(app_id) = &self.context.app_id {
            let _ = write!(output, " app_id={app_id}");
        }
        if let Some(entry) = &self.context.entry {
            let _ = write!(output, " entry={entry}");
        }
        if let Some(instance_key) = &self.context.instance_key {
            let _ = write!(output, " instance_key={instance_key}");
        }
        let _ = write!(output, " message={}", fields.message.unwrap_or_default());
        for (name, value) in fields.values {
            let _ = write!(output, " {name}={value}");
        }
        output
    }

    fn insert_context(&self, output: &mut Map<String, Value>) {
        if let Some(app_id) = &self.context.app_id {
            output.insert("appId".to_owned(), Value::from(app_id.clone()));
        }
        if let Some(entry) = &self.context.entry {
            output.insert("entry".to_owned(), Value::from(entry.clone()));
        }
        if let Some(instance_key) = &self.context.instance_key {
            output.insert("instanceKey".to_owned(), Value::from(instance_key.clone()));
        }
    }
}

impl<S, N> FormatEvent<S, N> for EventFormatter
where
    S: Subscriber + for<'lookup> LookupSpan<'lookup>,
    N: for<'writer> FormatFields<'writer> + 'static,
{
    fn format_event(
        &self,
        _context: &FmtContext<'_, S, N>,
        mut writer: Writer<'_>,
        event: &Event<'_>,
    ) -> fmt::Result {
        let mut fields = EventFields::default();
        event.record(&mut fields);
        match self.context.format {
            LogFormat::Json => writer.write_str(&self.json_event(event, fields)?)?,
            LogFormat::Text => writer.write_str(&self.text_event(event, fields))?,
        }
        writer.write_char('\n')
    }
}

impl EventFields {
    fn record_value(&mut self, name: &str, value: Value) {
        if name == "message" {
            self.message = value
                .as_str()
                .map(str::to_owned)
                .or_else(|| Some(value.to_string()));
        } else {
            self.values.insert(name.to_owned(), value);
        }
    }

    fn record_debug_value(&mut self, name: &str, value: &dyn Debug) {
        let rendered = format!("{value:?}");
        let parsed = from_str::<String>(&rendered)
            .map(Value::from)
            .unwrap_or_else(|_| Value::from(rendered));
        self.record_value(name, parsed);
    }
}

impl Visit for EventFields {
    fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
        self.record_debug_value(field.name(), value);
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.record_value(field.name(), Value::from(value));
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.record_value(field.name(), Value::from(value));
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.record_value(field.name(), Value::from(value));
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.record_value(field.name(), Value::from(value));
    }

    fn record_f64(&mut self, field: &Field, value: f64) {
        self.record_value(field.name(), Value::from(value));
    }
}

fn timestamp() -> String {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let seconds = elapsed.as_secs();
    let days = (seconds / 86_400) as i64;
    let day_seconds = seconds % 86_400;
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    if month <= 2 {
        year += 1;
    }
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        day_seconds / 3_600,
        day_seconds % 3_600 / 60,
        day_seconds % 60,
        elapsed.subsec_millis()
    )
}
