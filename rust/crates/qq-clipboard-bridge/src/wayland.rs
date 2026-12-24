use crate::{
    format::SelectionTarget,
    shared::{SelectionSnapshot, SharedSelection},
    x11::{SelectionRequest, X11Bridge, MAX_TRANSFER_BYTES},
};
use libc::{c_int, poll, pollfd, POLLIN};
use rustix::pipe::pipe;
use std::{
    fs::File,
    io::{Error, ErrorKind, Read, Result, Write},
    os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd},
    process::id,
    sync::mpsc::{sync_channel, TryRecvError},
    thread,
    time::{Duration, Instant},
};
use wayland_client::{
    backend::ObjectId,
    globals::{registry_queue_init, GlobalList, GlobalListContents},
    protocol::{
        wl_registry::{Event as RegistryEvent, WlRegistry},
        wl_seat::{Event as SeatEvent, WlSeat},
    },
    Connection, Dispatch, EventQueue, Proxy, QueueHandle,
};
use wayland_protocols::ext::data_control::v1::client as ext;
use wayland_protocols_wlr::data_control::v1::client as wlr;
use x11rb::protocol::xproto::Atom;

const MAX_MIME_COUNT: usize = 128;
const MAX_MIME_BYTES: usize = 256;
const REMOTE_TRANSFER_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Clone)]
enum OfferProxy {
    Ext(ext::ext_data_control_offer_v1::ExtDataControlOfferV1),
    Wlr(wlr::zwlr_data_control_offer_v1::ZwlrDataControlOfferV1),
}

impl OfferProxy {
    fn id(&self) -> ObjectId {
        match self {
            Self::Ext(offer) => offer.id(),
            Self::Wlr(offer) => offer.id(),
        }
    }

    fn receive(&self, mime: &str, fd: OwnedFd) {
        let borrowed: BorrowedFd<'_> = fd.as_fd();
        match self {
            Self::Ext(offer) => offer.receive(mime.to_owned(), borrowed),
            Self::Wlr(offer) => offer.receive(mime.to_owned(), borrowed),
        }
    }
}

#[derive(Clone)]
enum SourceProxy {
    Ext(ext::ext_data_control_source_v1::ExtDataControlSourceV1),
    Wlr(wlr::zwlr_data_control_source_v1::ZwlrDataControlSourceV1),
}

impl SourceProxy {
    fn offer(&self, mime: &str) {
        match self {
            Self::Ext(source) => source.offer(mime.to_owned()),
            Self::Wlr(source) => source.offer(mime.to_owned()),
        }
    }

    fn destroy(&self) {
        match self {
            Self::Ext(source) => source.destroy(),
            Self::Wlr(source) => source.destroy(),
        }
    }
}

#[derive(Clone)]
enum DeviceProxy {
    Ext(ext::ext_data_control_device_v1::ExtDataControlDeviceV1),
    Wlr(wlr::zwlr_data_control_device_v1::ZwlrDataControlDeviceV1),
}

impl DeviceProxy {
    fn set_selection(&self, source: Option<&SourceProxy>) {
        match (self, source) {
            (Self::Ext(device), Some(SourceProxy::Ext(source))) => {
                device.set_selection(Some(source));
            }
            (Self::Wlr(device), Some(SourceProxy::Wlr(source))) => {
                device.set_selection(Some(source));
            }
            (Self::Ext(device), None) => device.set_selection(None),
            (Self::Wlr(device), None) => device.set_selection(None),
            _ => {}
        }
    }
}

enum ManagerProxy {
    Ext(ext::ext_data_control_manager_v1::ExtDataControlManagerV1),
    Wlr(wlr::zwlr_data_control_manager_v1::ZwlrDataControlManagerV1),
}

#[derive(Clone)]
struct SourceData {
    generation: u64,
    owner: u32,
    time: u32,
    marker: String,
}

struct OfferMimes {
    id: ObjectId,
    values: Vec<String>,
}

struct WaylandState {
    x11: X11Bridge,
    selection: SharedSelection,
    current_offer: Option<OfferProxy>,
    current_mimes: Vec<String>,
    pending_offers: Vec<OfferMimes>,
    current_owner: u32,
    current_generation: u64,
    current_time: u32,
    marker: String,
}

impl WaylandState {
    fn new(x11: X11Bridge, selection: SharedSelection) -> Self {
        Self {
            x11,
            selection,
            current_offer: None,
            current_mimes: Vec::new(),
            pending_offers: Vec::new(),
            current_owner: 0,
            current_generation: 0,
            current_time: 0,
            marker: String::new(),
        }
    }

    fn add_offer(&mut self, id: ObjectId) {
        if self.pending_offers.len() < 16 && !self.pending_offers.iter().any(|offer| offer.id == id)
        {
            self.pending_offers.push(OfferMimes {
                id,
                values: Vec::new(),
            });
        }
    }

    fn add_mime(&mut self, id: ObjectId, mime: String) {
        if mime.is_empty() || mime.len() > MAX_MIME_BYTES {
            return;
        }
        if let Some(offer) = self.pending_offers.iter_mut().find(|offer| offer.id == id) {
            if offer.values.len() < MAX_MIME_COUNT && !offer.values.contains(&mime) {
                offer.values.push(mime);
            }
        }
    }

    fn select_offer(&mut self, offer: Option<OfferProxy>) {
        let Some(offer) = offer else {
            self.current_offer = None;
            self.current_mimes.clear();
            SelectionSnapshot::lock(&self.selection).set_empty();
            return;
        };
        let id = offer.id();
        let values = self
            .pending_offers
            .iter()
            .find(|pending| pending.id == id)
            .map(|pending| pending.values.clone())
            .unwrap_or_default();
        self.pending_offers.retain(|pending| pending.id != id);
        if values.iter().any(|mime| mime == &self.marker) && !self.marker.is_empty() {
            self.current_offer = None;
            self.current_mimes = values;
            SelectionSnapshot::lock(&self.selection)
                .set_local(self.current_owner, self.current_generation);
            return;
        }
        self.current_offer = Some(offer);
        self.current_mimes = values;
        SelectionSnapshot::lock(&self.selection).set_remote();
    }

    fn source_bytes(&mut self, source: &SourceData, mime: &str) -> Result<Vec<u8>> {
        let snapshot = SelectionSnapshot::lock(&self.selection);
        let active =
            snapshot.generation() == source.generation && snapshot.is_local_owner(source.owner);
        drop(snapshot);
        if !active {
            return Err(Error::new(
                ErrorKind::Interrupted,
                "clipboard owner changed",
            ));
        }
        let target = SelectionTarget::x11_name_from_mime(mime).ok_or_else(|| {
            Error::new(ErrorKind::InvalidInput, "unsupported clipboard MIME type")
        })?;
        let atom = self.x11.atom_for_name(&target)?;
        self.x11.read_target(source.owner, atom, source.time)
    }

    fn send_source(&mut self, source: &SourceData, mime: &str, fd: OwnedFd) {
        if mime == source.marker {
            return;
        }
        let result = self
            .source_bytes(source, mime)
            .and_then(|bytes| File::from(fd).write_all(&bytes));
        if let Err(error) = result {
            if error.kind() != ErrorKind::BrokenPipe {
                tracing_message("clipboard data source request failed", &error);
            }
        }
    }
}

pub(crate) struct WaylandBridge {
    connection: Connection,
    event_queue: EventQueue<WaylandState>,
    state: WaylandState,
    manager: ManagerProxy,
    device: DeviceProxy,
    source: Option<SourceProxy>,
}

impl WaylandBridge {
    pub(crate) fn connect(x11: X11Bridge, selection: SharedSelection) -> Result<Self> {
        let connection = Connection::connect_to_env().map_err(|error| {
            Error::new(
                ErrorKind::ConnectionRefused,
                format!("Wayland connect: {error}"),
            )
        })?;
        let (globals, mut event_queue) = registry_queue_init::<WaylandState>(&connection)
            .map_err(|error| Error::new(ErrorKind::ConnectionRefused, error.to_string()))?;
        let queue_handle = event_queue.handle();
        let seat = globals
            .bind::<WlSeat, WaylandState, ()>(&queue_handle, 1..=9, ())
            .map_err(|error| Error::new(ErrorKind::NotFound, format!("Wayland seat: {error}")))?;
        let manager = Self::bind_manager(&globals, &queue_handle)?;
        let device = match &manager {
            ManagerProxy::Ext(manager) => {
                DeviceProxy::Ext(manager.get_data_device(&seat, &queue_handle, ()))
            }
            ManagerProxy::Wlr(manager) => {
                DeviceProxy::Wlr(manager.get_data_device(&seat, &queue_handle, ()))
            }
        };
        let mut state = WaylandState::new(x11, selection);
        event_queue
            .roundtrip(&mut state)
            .map_err(|error| Error::new(ErrorKind::ConnectionAborted, error.to_string()))?;
        Ok(Self {
            connection,
            event_queue,
            state,
            manager,
            device,
            source: None,
        })
    }

    pub(crate) fn convert_selection(
        &mut self,
        requestor: u32,
        target: Atom,
        property: Atom,
        time: u32,
    ) -> Result<()> {
        let target_name = self.state.x11.atom_name(target)?;
        let request_time = if time == 0 {
            self.state.current_time
        } else {
            time
        };
        let request = SelectionRequest {
            requestor,
            target,
            property,
            time: request_time,
        };
        match SelectionTarget::from_x11_name(&target_name) {
            Some(SelectionTarget::Targets) => {
                let mut names = vec!["TARGETS".to_owned(), "TIMESTAMP".to_owned()];
                for mime in &self.state.current_mimes {
                    names.extend(SelectionTarget::x11_names_from_mime(mime));
                }
                names.sort();
                names.dedup();
                self.state.x11.deliver_atoms(request, &names)
            }
            Some(SelectionTarget::Timestamp) => self.state.x11.deliver_timestamp(request),
            Some(SelectionTarget::Data(_)) => {
                let Some(mime) =
                    SelectionTarget::preferred_mime(&target_name, &self.state.current_mimes)
                else {
                    return self.state.x11.notify_failure(request);
                };
                match self.receive(&mime) {
                    Ok(bytes) => self.state.x11.deliver(request, &bytes),
                    Err(_) => self.state.x11.notify_failure(request),
                }
            }
            None => self.state.x11.notify_failure(request),
        }
    }

    pub(crate) fn proxy_window(&self) -> u32 {
        self.state.x11.window()
    }

    pub(crate) fn set_owner(&mut self, owner: u32, generation: u64, time: u32) -> Result<()> {
        let current = SelectionSnapshot::lock(&self.state.selection).generation();
        if current != generation {
            return Ok(());
        }
        self.state.current_owner = owner;
        self.state.current_generation = generation;
        self.state.current_time = time;
        let previous = self.source.take();
        if owner == 0 {
            self.device.set_selection(None);
            if let Some(source) = previous {
                source.destroy();
            }
            return self.flush();
        }
        let targets = match self.state.x11.targets_for_owner(owner, time) {
            Ok(targets) => targets,
            Err(error) => {
                self.device.set_selection(None);
                if let Some(source) = previous {
                    source.destroy();
                }
                self.flush()?;
                return Err(error);
            }
        };
        let mut mimes = targets
            .iter()
            .filter_map(|(_, name)| SelectionTarget::mime_from_x11_name(name))
            .collect::<Vec<_>>();
        mimes.sort();
        mimes.dedup();
        if mimes.is_empty() {
            self.device.set_selection(None);
            if let Some(source) = previous {
                source.destroy();
            }
            return self.flush();
        }
        let marker = format!(
            "application/x-qq-clipboard-bridge;pid={};generation={generation}",
            id()
        );
        let data = SourceData {
            generation,
            owner,
            time,
            marker: marker.clone(),
        };
        let queue_handle = self.event_queue.handle();
        let source = match &self.manager {
            ManagerProxy::Ext(manager) => {
                let source = manager.create_data_source(&queue_handle, data);
                SourceProxy::Ext(source)
            }
            ManagerProxy::Wlr(manager) => {
                let source = manager.create_data_source(&queue_handle, data);
                SourceProxy::Wlr(source)
            }
        };
        for mime in mimes {
            source.offer(&mime);
        }
        source.offer(&marker);
        self.device.set_selection(Some(&source));
        self.state.marker = marker;
        self.source = Some(source);
        if let Some(source) = previous {
            source.destroy();
        }
        self.flush()
    }

    fn receive(&mut self, mime: &str) -> Result<Vec<u8>> {
        if mime.is_empty() || mime.len() > MAX_MIME_BYTES {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "clipboard MIME is invalid",
            ));
        }
        let offer = self.state.current_offer.clone().ok_or_else(|| {
            Error::new(
                ErrorKind::NotFound,
                "Wayland clipboard offer is unavailable",
            )
        })?;
        if !self.state.current_mimes.contains(&mime.to_owned()) {
            return Err(Error::new(
                ErrorKind::NotFound,
                "clipboard MIME is not offered",
            ));
        }
        let (read_fd, write_fd) =
            pipe().map_err(|error| Error::other(format!("clipboard pipe: {error}")))?;
        let mut reader = File::from(read_fd);
        let (sender, receiver) = sync_channel(1);
        thread::spawn(move || {
            let mut data = Vec::new();
            let mut buffer = [0_u8; 8192];
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(count) if data.len() + count <= MAX_TRANSFER_BYTES => {
                        data.extend_from_slice(&buffer[..count]);
                    }
                    Ok(_) => {
                        let _ = sender.send(Err(Error::new(
                            ErrorKind::InvalidData,
                            "Wayland clipboard transfer exceeded its size limit",
                        )));
                        return;
                    }
                    Err(error) => {
                        let _ = sender.send(Err(error));
                        return;
                    }
                }
            }
            let _ = sender.send(Ok(data));
        });
        offer.receive(mime, write_fd);
        self.flush()?;
        let deadline = Instant::now() + REMOTE_TRANSFER_TIMEOUT;
        loop {
            match receiver.try_recv() {
                Ok(result) => return result,
                Err(TryRecvError::Disconnected) => {
                    return Err(Error::new(
                        ErrorKind::BrokenPipe,
                        "clipboard reader thread stopped",
                    ));
                }
                Err(TryRecvError::Empty) => {}
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(Error::new(
                    ErrorKind::TimedOut,
                    "Wayland clipboard timed out",
                ));
            }
            self.dispatch(remaining.min(Duration::from_millis(25)))?;
        }
    }

    pub(crate) fn dispatch(&mut self, timeout: Duration) -> Result<()> {
        self.event_queue
            .dispatch_pending(&mut self.state)
            .map_err(|error| Error::new(ErrorKind::ConnectionAborted, error.to_string()))?;
        let mut descriptor = pollfd {
            fd: self.connection.as_fd().as_raw_fd(),
            events: POLLIN,
            revents: 0,
        };
        let timeout_ms = timeout.as_millis().min(i32::MAX as u128) as c_int;
        let result = unsafe { poll(&mut descriptor, 1, timeout_ms) };
        if result < 0 {
            return Err(Error::last_os_error());
        }
        if result > 0 {
            self.event_queue
                .blocking_dispatch(&mut self.state)
                .map_err(|error| Error::new(ErrorKind::ConnectionAborted, error.to_string()))?;
        }
        Ok(())
    }

    fn flush(&self) -> Result<()> {
        self.connection
            .flush()
            .map_err(|error| Error::new(ErrorKind::ConnectionAborted, error.to_string()))
    }

    fn bind_manager(
        globals: &GlobalList,
        queue_handle: &QueueHandle<WaylandState>,
    ) -> Result<ManagerProxy> {
        if let Ok(manager) = globals
            .bind::<ext::ext_data_control_manager_v1::ExtDataControlManagerV1, WaylandState, ()>(
                queue_handle,
                1..=1,
                (),
            )
        {
            return Ok(ManagerProxy::Ext(manager));
        }
        globals
            .bind::<wlr::zwlr_data_control_manager_v1::ZwlrDataControlManagerV1, WaylandState, ()>(
                queue_handle,
                1..=2,
                (),
            )
            .map(ManagerProxy::Wlr)
            .map_err(|error| {
                Error::new(
                    ErrorKind::Unsupported,
                    format!("no Wayland data-control protocol: {error}"),
                )
            })
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for WaylandState {
    extern "Rust" fn event(
        _state: &mut Self,
        _proxy: &WlRegistry,
        _event: RegistryEvent,
        _data: &GlobalListContents,
        _connection: &Connection,
        _queue_handle: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlSeat, ()> for WaylandState {
    extern "Rust" fn event(
        _state: &mut Self,
        _proxy: &WlSeat,
        _event: SeatEvent,
        _data: &(),
        _connection: &Connection,
        _queue_handle: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ext::ext_data_control_manager_v1::ExtDataControlManagerV1, ()> for WaylandState {
    extern "Rust" fn event(
        _state: &mut Self,
        _proxy: &ext::ext_data_control_manager_v1::ExtDataControlManagerV1,
        _event: ext::ext_data_control_manager_v1::Event,
        _data: &(),
        _connection: &Connection,
        _queue_handle: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wlr::zwlr_data_control_manager_v1::ZwlrDataControlManagerV1, ()> for WaylandState {
    extern "Rust" fn event(
        _state: &mut Self,
        _proxy: &wlr::zwlr_data_control_manager_v1::ZwlrDataControlManagerV1,
        _event: wlr::zwlr_data_control_manager_v1::Event,
        _data: &(),
        _connection: &Connection,
        _queue_handle: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ext::ext_data_control_device_v1::ExtDataControlDeviceV1, ()> for WaylandState {
    extern "Rust" fn event(
        state: &mut Self,
        _proxy: &ext::ext_data_control_device_v1::ExtDataControlDeviceV1,
        event: ext::ext_data_control_device_v1::Event,
        _data: &(),
        _connection: &Connection,
        _queue_handle: &QueueHandle<Self>,
    ) {
        match event {
            ext::ext_data_control_device_v1::Event::DataOffer { id } => {
                state.add_offer(id.id());
            }
            ext::ext_data_control_device_v1::Event::Selection { id } => {
                state.select_offer(id.map(OfferProxy::Ext));
            }
            ext::ext_data_control_device_v1::Event::Finished => {
                SelectionSnapshot::lock(&state.selection).set_unknown();
            }
            ext::ext_data_control_device_v1::Event::PrimarySelection { .. } => {}
            _ => {}
        }
    }
}

impl Dispatch<wlr::zwlr_data_control_device_v1::ZwlrDataControlDeviceV1, ()> for WaylandState {
    extern "Rust" fn event(
        state: &mut Self,
        _proxy: &wlr::zwlr_data_control_device_v1::ZwlrDataControlDeviceV1,
        event: wlr::zwlr_data_control_device_v1::Event,
        _data: &(),
        _connection: &Connection,
        _queue_handle: &QueueHandle<Self>,
    ) {
        match event {
            wlr::zwlr_data_control_device_v1::Event::DataOffer { id } => {
                state.add_offer(id.id());
            }
            wlr::zwlr_data_control_device_v1::Event::Selection { id } => {
                state.select_offer(id.map(OfferProxy::Wlr));
            }
            wlr::zwlr_data_control_device_v1::Event::Finished => {
                SelectionSnapshot::lock(&state.selection).set_unknown();
            }
            wlr::zwlr_data_control_device_v1::Event::PrimarySelection { .. } => {}
            _ => {}
        }
    }
}

impl Dispatch<ext::ext_data_control_offer_v1::ExtDataControlOfferV1, ()> for WaylandState {
    extern "Rust" fn event(
        state: &mut Self,
        proxy: &ext::ext_data_control_offer_v1::ExtDataControlOfferV1,
        event: ext::ext_data_control_offer_v1::Event,
        _data: &(),
        _connection: &Connection,
        _queue_handle: &QueueHandle<Self>,
    ) {
        if let ext::ext_data_control_offer_v1::Event::Offer { mime_type } = event {
            state.add_mime(proxy.id(), mime_type);
        }
    }
}

impl Dispatch<wlr::zwlr_data_control_offer_v1::ZwlrDataControlOfferV1, ()> for WaylandState {
    extern "Rust" fn event(
        state: &mut Self,
        proxy: &wlr::zwlr_data_control_offer_v1::ZwlrDataControlOfferV1,
        event: wlr::zwlr_data_control_offer_v1::Event,
        _data: &(),
        _connection: &Connection,
        _queue_handle: &QueueHandle<Self>,
    ) {
        if let wlr::zwlr_data_control_offer_v1::Event::Offer { mime_type } = event {
            state.add_mime(proxy.id(), mime_type);
        }
    }
}

impl Dispatch<ext::ext_data_control_source_v1::ExtDataControlSourceV1, SourceData>
    for WaylandState
{
    extern "Rust" fn event(
        state: &mut Self,
        _proxy: &ext::ext_data_control_source_v1::ExtDataControlSourceV1,
        event: ext::ext_data_control_source_v1::Event,
        data: &SourceData,
        _connection: &Connection,
        _queue_handle: &QueueHandle<Self>,
    ) {
        if let ext::ext_data_control_source_v1::Event::Send { mime_type, fd } = event {
            state.send_source(data, &mime_type, fd);
        }
    }
}

impl Dispatch<wlr::zwlr_data_control_source_v1::ZwlrDataControlSourceV1, SourceData>
    for WaylandState
{
    extern "Rust" fn event(
        state: &mut Self,
        _proxy: &wlr::zwlr_data_control_source_v1::ZwlrDataControlSourceV1,
        event: wlr::zwlr_data_control_source_v1::Event,
        data: &SourceData,
        _connection: &Connection,
        _queue_handle: &QueueHandle<Self>,
    ) {
        if let wlr::zwlr_data_control_source_v1::Event::Send { mime_type, fd } = event {
            state.send_source(data, &mime_type, fd);
        }
    }
}

fn tracing_message(message: &str, error: &Error) {
    eprintln!("qq-clipboard-bridge: {message}: {error}");
}
