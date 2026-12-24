use crate::format::SelectionTarget;
use libc::{c_int, poll, pollfd, POLLIN};
use std::{
    collections::HashMap,
    fmt::Display,
    io::{Error, ErrorKind, Result},
    os::fd::AsRawFd,
    time::{Duration, Instant},
};
use x11rb::{
    connect,
    connection::Connection,
    protocol::{
        xproto::{
            Atom, AtomEnum, ConnectionExt, CreateWindowAux, EventMask, GetPropertyReply, PropMode,
            SelectionNotifyEvent, Window, WindowClass, SELECTION_NOTIFY_EVENT,
        },
        Event,
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as PropertyConnectionExt,
};

pub(super) const MAX_TRANSFER_BYTES: usize = 32 * 1024 * 1024;
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(5);

pub(super) struct SelectionRequest {
    pub(super) requestor: Window,
    pub(super) target: Atom,
    pub(super) property: Atom,
    pub(super) time: u32,
}

pub(super) struct X11Bridge {
    connection: RustConnection,
    window: Window,
    clipboard: Atom,
    targets: Atom,
    incr: Atom,
    data_property: Atom,
    atom_type: Atom,
    integer_type: Atom,
    atoms: HashMap<String, Atom>,
}

impl X11Bridge {
    pub(super) fn connect() -> Result<Self> {
        let (connection, screen) = connect(None).map_err(|error| {
            Error::new(
                ErrorKind::ConnectionRefused,
                format!("X11 connect: {error}"),
            )
        })?;
        let root = connection.setup().roots[screen].root;
        let window = connection.generate_id().map_err(Self::connection_error)?;
        connection
            .create_window(
                0,
                window,
                root,
                0,
                0,
                1,
                1,
                0,
                WindowClass::INPUT_ONLY,
                0,
                &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
            )
            .map_err(Self::connection_error)?
            .check()
            .map_err(Self::connection_error)?;
        let clipboard = Self::intern(&connection, "CLIPBOARD")?;
        let targets = Self::intern(&connection, "TARGETS")?;
        let incr = Self::intern(&connection, "INCR")?;
        let data_property = Self::intern(&connection, "_QQ_WAYLAND_CLIPBOARD_DATA")?;
        let atom_type = AtomEnum::ATOM.into();
        let integer_type = AtomEnum::INTEGER.into();
        Ok(Self {
            connection,
            window,
            clipboard,
            targets,
            incr,
            data_property,
            atom_type,
            integer_type,
            atoms: HashMap::new(),
        })
    }

    pub(super) fn window(&self) -> Window {
        self.window
    }

    pub(super) fn targets_for_owner(
        &mut self,
        owner: Window,
        time: u32,
    ) -> Result<Vec<(Atom, String)>> {
        let atom_reply = self.convert(owner, self.targets, time)?;
        let Some(reply) = atom_reply else {
            return Ok(Vec::new());
        };
        if reply.type_ != self.atom_type || reply.format != 32 {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "X11 TARGETS reply has an unexpected type",
            ));
        }
        let mut result = Vec::new();
        for atom in reply
            .value32()
            .ok_or_else(|| Error::new(ErrorKind::InvalidData, "X11 TARGETS reply is not 32-bit"))?
        {
            let name = self.atom_name(atom)?;
            if SelectionTarget::mime_from_x11_name(&name).is_some() {
                result.push((atom, name));
                if result.len() >= 128 {
                    break;
                }
            }
        }
        Ok(result)
    }

    pub(super) fn read_target(
        &mut self,
        owner: Window,
        target: Atom,
        time: u32,
    ) -> Result<Vec<u8>> {
        let reply = self.convert(owner, target, time)?.ok_or_else(|| {
            Error::new(
                ErrorKind::NotFound,
                "X11 selection owner rejected the target",
            )
        })?;
        if reply.type_ == self.incr
            || reply.value.len() > MAX_TRANSFER_BYTES
            || reply.bytes_after > 0
        {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "X11 selection transfer exceeds its supported size",
            ));
        }
        Ok(reply.value)
    }

    pub(super) fn atom_for_name(&mut self, name: &str) -> Result<Atom> {
        if let Some(atom) = self.atoms.get(name) {
            return Ok(*atom);
        }
        let atom = Self::intern(&self.connection, name)?;
        self.atoms.insert(name.to_owned(), atom);
        Ok(atom)
    }

    pub(super) fn deliver(&self, request: SelectionRequest, value: &[u8]) -> Result<()> {
        let SelectionRequest {
            requestor,
            target,
            property,
            time,
        } = request;
        let property = if property == 0 { target } else { property };
        self.connection
            .change_property8(PropMode::REPLACE, requestor, property, target, value)
            .map_err(Self::connection_error)?
            .check()
            .map_err(Self::connection_error)?;
        self.notify(requestor, target, property, time)
    }

    pub(super) fn deliver_atoms(
        &mut self,
        request: SelectionRequest,
        names: &[String],
    ) -> Result<()> {
        let SelectionRequest {
            requestor,
            target,
            property,
            time,
        } = request;
        let atoms = names
            .iter()
            .map(|name| self.atom_for_name(name))
            .collect::<Result<Vec<_>>>()?;
        let property = if property == 0 { target } else { property };
        self.connection
            .change_property32(
                PropMode::REPLACE,
                requestor,
                property,
                self.atom_type,
                &atoms,
            )
            .map_err(Self::connection_error)?
            .check()
            .map_err(Self::connection_error)?;
        self.notify(requestor, target, property, time)
    }

    pub(super) fn deliver_timestamp(&self, request: SelectionRequest) -> Result<()> {
        let SelectionRequest {
            requestor,
            target,
            property,
            time,
        } = request;
        let property = if property == 0 { target } else { property };
        self.connection
            .change_property32(
                PropMode::REPLACE,
                requestor,
                property,
                self.integer_type,
                &[time],
            )
            .map_err(Self::connection_error)?
            .check()
            .map_err(Self::connection_error)?;
        self.notify(requestor, target, property, time)
    }

    pub(super) fn notify_failure(&self, request: SelectionRequest) -> Result<()> {
        self.notify(request.requestor, request.target, 0, request.time)
    }

    pub(super) fn connection_fd(&self) -> i32 {
        self.connection.stream().as_raw_fd()
    }

    pub(super) fn atom_name(&self, atom: Atom) -> Result<String> {
        self.connection
            .get_atom_name(atom)
            .map_err(Self::connection_error)?
            .reply()
            .map_err(Self::connection_error)
            .and_then(|reply| {
                String::from_utf8(reply.name).map_err(|error| {
                    Error::new(
                        ErrorKind::InvalidData,
                        format!("invalid X11 atom name: {error}"),
                    )
                })
            })
    }

    fn convert(&self, owner: Window, target: Atom, time: u32) -> Result<Option<GetPropertyReply>> {
        let current_owner = self
            .connection
            .get_selection_owner(self.clipboard)
            .map_err(Self::connection_error)?
            .reply()
            .map_err(Self::connection_error)?
            .owner;
        if current_owner != owner {
            return Err(Error::new(
                ErrorKind::Interrupted,
                "X11 clipboard owner changed",
            ));
        }
        self.connection
            .convert_selection(
                self.window,
                self.clipboard,
                target,
                self.data_property,
                time,
            )
            .map_err(Self::connection_error)?
            .check()
            .map_err(Self::connection_error)?;
        self.connection.flush().map_err(Self::connection_error)?;
        let deadline = Instant::now() + TRANSFER_TIMEOUT;
        loop {
            self.wait_readable(deadline)?;
            while let Some(event) = self
                .connection
                .poll_for_event()
                .map_err(Self::connection_error)?
            {
                if let Event::SelectionNotify(event) = event {
                    if event.requestor == self.window
                        && event.selection == self.clipboard
                        && event.target == target
                    {
                        let property = event.property;
                        if property == 0 {
                            return Ok(None);
                        }
                        let reply = self
                            .connection
                            .get_property(
                                true,
                                self.window,
                                property,
                                AtomEnum::ANY,
                                0,
                                ((MAX_TRANSFER_BYTES / 4) + 1) as u32,
                            )
                            .map_err(Self::connection_error)?
                            .reply()
                            .map_err(Self::connection_error)?;
                        if reply.bytes_after > 0 {
                            return Err(Error::new(
                                ErrorKind::InvalidData,
                                "X11 selection property exceeds its size limit",
                            ));
                        }
                        return Ok(Some(reply));
                    }
                }
            }
            if Instant::now() >= deadline {
                return Err(Error::new(
                    ErrorKind::TimedOut,
                    "X11 selection conversion timed out",
                ));
            }
        }
    }

    fn notify(&self, requestor: Window, target: Atom, property: Atom, time: u32) -> Result<()> {
        let event = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time,
            requestor,
            selection: self.clipboard,
            target,
            property,
        };
        self.connection
            .send_event(false, requestor, EventMask::NO_EVENT, event)
            .map_err(Self::connection_error)?
            .check()
            .map_err(Self::connection_error)?;
        self.connection.flush().map_err(Self::connection_error)
    }

    fn wait_readable(&self, deadline: Instant) -> Result<()> {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(Error::new(
                ErrorKind::TimedOut,
                "X11 selection conversion timed out",
            ));
        }
        let mut descriptor = pollfd {
            fd: self.connection_fd(),
            events: POLLIN,
            revents: 0,
        };
        let timeout = remaining.as_millis().min(i32::MAX as u128) as c_int;
        let ready = unsafe { poll(&mut descriptor, 1, timeout) };
        if ready < 0 {
            return Err(Error::last_os_error());
        }
        if ready == 0 {
            return Err(Error::new(
                ErrorKind::TimedOut,
                "X11 selection conversion timed out",
            ));
        }
        Ok(())
    }

    fn intern(connection: &RustConnection, name: &str) -> Result<Atom> {
        connection
            .intern_atom(false, name.as_bytes())
            .map_err(Self::connection_error)?
            .reply()
            .map(|reply| reply.atom)
            .map_err(Self::connection_error)
    }

    fn connection_error(error: impl Display) -> Error {
        Error::other(error.to_string())
    }
}
