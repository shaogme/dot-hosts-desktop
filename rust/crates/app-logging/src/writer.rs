use std::{
    io::{self, Write},
    sync::{Arc, Mutex, OnceLock},
};
use tracing_subscriber::fmt::writer::MakeWriter;

pub trait EventSink: Send + Sync {
    fn append(&self, bytes: &[u8]) -> io::Result<()>;
}

type SinkList = Vec<Arc<dyn EventSink>>;
type SharedSinks = Arc<Mutex<SinkList>>;

static GLOBAL_SINKS: OnceLock<SharedSinks> = OnceLock::new();

pub(super) struct EventWriterFactory {
    sinks: SharedSinks,
    lock: Arc<Mutex<()>>,
}

pub(super) struct EventWriter {
    factory: Arc<EventWriterFactory>,
    buffer: Vec<u8>,
    committed: bool,
}

impl EventWriterFactory {
    pub(super) fn new(sink: Option<Arc<dyn EventSink>>) -> Self {
        let sinks = Arc::clone(GLOBAL_SINKS.get_or_init(|| Arc::new(Mutex::new(Vec::new()))));
        if let Some(sink) = sink {
            if let Ok(mut registered) = sinks.lock() {
                registered.push(sink);
            }
        }
        Self {
            sinks,
            lock: Arc::new(Mutex::new(())),
        }
    }

    pub(super) fn add_sink(sink: Arc<dyn EventSink>) -> Result<(), String> {
        let sinks = GLOBAL_SINKS.get_or_init(|| Arc::new(Mutex::new(Vec::new())));
        sinks
            .lock()
            .map_err(|_| "event sink list was poisoned".to_owned())?
            .push(sink);
        Ok(())
    }

    fn commit(&self, bytes: &[u8]) -> io::Result<()> {
        let _guard = self
            .lock
            .lock()
            .map_err(|_| io::Error::other("event writer lock was poisoned"))?;
        io::stderr().lock().write_all(bytes)?;
        let sinks = self
            .sinks
            .lock()
            .map_err(|_| io::Error::other("event sink list was poisoned"))?;
        for sink in sinks.iter() {
            if let Err(error) = sink.append(bytes) {
                let _ = writeln!(
                    io::stderr().lock(),
                    "managed-app logging file write failed: {error}"
                );
            }
        }
        Ok(())
    }
}

impl<'writer> MakeWriter<'writer> for EventWriterFactory {
    type Writer = EventWriter;

    fn make_writer(&'writer self) -> Self::Writer {
        EventWriter {
            factory: Arc::new(Self {
                sinks: Arc::clone(&self.sinks),
                lock: Arc::clone(&self.lock),
            }),
            buffer: Vec::new(),
            committed: false,
        }
    }
}

impl Write for EventWriter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.buffer.extend_from_slice(buffer);
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.committed || self.buffer.is_empty() {
            return Ok(());
        }
        self.committed = true;
        self.factory.commit(&self.buffer)
    }
}

impl Drop for EventWriter {
    fn drop(&mut self) {
        let _ = self.flush();
    }
}
