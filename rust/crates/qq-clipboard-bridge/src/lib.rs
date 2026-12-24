mod format;
mod shared;
mod wayland;
mod worker;
mod x11;

use libc::{c_char, c_int, c_ulong, c_void, dlsym, RTLD_NEXT};
use shared::{SelectionMode, SelectionSnapshot, SharedSelection};
use std::{
    env, fs,
    mem::transmute_copy,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{mpsc::SyncSender, Arc, Mutex, OnceLock},
};
use worker::WorkerCommand;

#[repr(C)]
pub struct Display {
    _opaque: [u8; 0],
}

type Atom = c_ulong;
type Window = c_ulong;
type Time = c_ulong;
type SetSelectionOwner = unsafe extern "C" fn(*mut Display, Atom, Window, Time) -> c_int;
type GetSelectionOwner = unsafe extern "C" fn(*mut Display, Atom) -> Window;
type ConvertSelection = unsafe extern "C" fn(*mut Display, Atom, Atom, Atom, Window, Time) -> c_int;
type InternAtom = unsafe extern "C" fn(*mut Display, *const c_char, c_int) -> Atom;

const CLIPBOARD_NAME: &[u8] = b"CLIPBOARD\0";

struct Originals {
    set_selection_owner: SetSelectionOwner,
    get_selection_owner: GetSelectionOwner,
    convert_selection: ConvertSelection,
    intern_atom: InternAtom,
}

struct Bridge {
    selection: SharedSelection,
    sender: SyncSender<WorkerCommand>,
}

static ORIGINALS: OnceLock<Option<Originals>> = OnceLock::new();
static BRIDGE: OnceLock<Option<Bridge>> = OnceLock::new();

impl Originals {
    fn load() -> Option<Self> {
        let set_selection_owner = Self::symbol(b"XSetSelectionOwner\0")?;
        let get_selection_owner = Self::symbol(b"XGetSelectionOwner\0")?;
        let convert_selection = Self::symbol(b"XConvertSelection\0")?;
        let intern_atom = Self::symbol(b"XInternAtom\0")?;
        Some(Self {
            set_selection_owner,
            get_selection_owner,
            convert_selection,
            intern_atom,
        })
    }

    fn symbol<T: Copy>(name: &'static [u8]) -> Option<T> {
        let address = unsafe { dlsym(RTLD_NEXT, name.as_ptr().cast::<c_char>()) };
        if address.is_null() {
            None
        } else {
            Some(unsafe { transmute_copy::<*mut c_void, T>(&address) })
        }
    }
}

impl Bridge {
    fn start() -> Option<Self> {
        if !Self::is_qq_wayland_main_process() {
            return None;
        }
        let selection = Arc::new(Mutex::new(SelectionSnapshot::new()));
        let sender = match worker::Worker::start(selection.clone()) {
            Ok(sender) => sender,
            Err(error) => {
                eprintln!("qq-clipboard-bridge: startup fallback: {error}");
                return None;
            }
        };
        Some(Self { selection, sender })
    }

    fn is_qq_wayland_main_process() -> bool {
        if env::var("QQ_WAYLAND_CLIPBOARD_BRIDGE").as_deref() != Ok("1")
            || env::var("XDG_SESSION_TYPE").as_deref() != Ok("wayland")
            || !Self::has_nonempty_environment("WAYLAND_DISPLAY")
            || !Self::has_nonempty_environment("DISPLAY")
        {
            return false;
        }
        let Ok(command_line) = fs::read("/proc/self/cmdline") else {
            return false;
        };
        let arguments = command_line
            .split(|byte| *byte == 0)
            .filter(|argument| !argument.is_empty())
            .map(|argument| String::from_utf8_lossy(argument).into_owned())
            .collect::<Vec<_>>();
        let wayland_ozone = arguments
            .iter()
            .any(|argument| argument == "--ozone-platform=wayland")
            || env::var("ELECTRON_OZONE_PLATFORM_HINT").as_deref() == Ok("wayland");
        Self::is_qq_wayland_command_line(&arguments, wayland_ozone)
    }

    fn has_nonempty_environment(name: &str) -> bool {
        env::var(name).is_ok_and(|value| !value.is_empty())
    }

    fn is_qq_wayland_command_line(arguments: &[String], wayland_ozone: bool) -> bool {
        if arguments.is_empty()
            || arguments.iter().any(|argument| {
                argument.starts_with("--type=")
                    || argument == "--utility"
                    || argument == "--zygote"
                    || argument == "--ozone-platform=x11"
            })
        {
            return false;
        }
        arguments[0].to_ascii_lowercase().contains("qq") && wayland_ozone
    }

    fn set_owner(&self, owner: Window, time: Time) {
        let owner_id = owner as u32;
        let generation = SelectionSnapshot::lock(&self.selection).update_from_x11(owner_id);
        let command = WorkerCommand::SetOwner {
            owner: owner_id,
            generation,
            time: time as u32,
        };
        if worker::Worker::try_send(&self.sender, command).is_err() {
            SelectionSnapshot::lock(&self.selection).set_unknown();
        }
    }

    fn convert_selection(
        &self,
        requestor: Window,
        target: Atom,
        property: Atom,
        time: Time,
    ) -> bool {
        let command = WorkerCommand::ConvertSelection {
            requestor: requestor as u32,
            target: target as u32,
            property: property as u32,
            time: time as u32,
        };
        worker::Worker::try_send(&self.sender, command).is_ok()
    }
}

fn originals() -> Option<&'static Originals> {
    ORIGINALS.get_or_init(Originals::load).as_ref()
}

fn bridge() -> Option<&'static Bridge> {
    BRIDGE.get_or_init(Bridge::start).as_ref()
}

fn is_clipboard(display: *mut Display, selection: Atom) -> bool {
    let Some(originals) = originals() else {
        return false;
    };
    let atom =
        unsafe { (originals.intern_atom)(display, CLIPBOARD_NAME.as_ptr().cast::<c_char>(), 1) };
    atom != 0 && atom == selection
}

#[no_mangle]
/// # Safety
/// `display` must be a live Xlib display pointer supplied by the caller.
pub unsafe extern "C" fn XSetSelectionOwner(
    display: *mut Display,
    selection: Atom,
    owner: Window,
    time: Time,
) -> c_int {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(originals) = originals() else {
            return 0;
        };
        let result = unsafe { (originals.set_selection_owner)(display, selection, owner, time) };
        if result != 0 && is_clipboard(display, selection) {
            if let Some(bridge) = bridge() {
                bridge.set_owner(owner, time);
            }
        }
        result
    }))
    .unwrap_or(0)
}

#[no_mangle]
/// # Safety
/// `display` must be a live Xlib display pointer supplied by the caller.
pub unsafe extern "C" fn XGetSelectionOwner(display: *mut Display, selection: Atom) -> Window {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(originals) = originals() else {
            return 0;
        };
        let owner = unsafe { (originals.get_selection_owner)(display, selection) };
        if !is_clipboard(display, selection) {
            return owner;
        }
        let Some(bridge) = bridge() else {
            return owner;
        };
        match SelectionSnapshot::lock(&bridge.selection).mode() {
            SelectionMode::Local { owner } => owner as Window,
            SelectionMode::Remote => {
                SelectionSnapshot::lock(&bridge.selection).proxy_window() as Window
            }
            SelectionMode::Unknown | SelectionMode::Empty => owner,
        }
    }))
    .unwrap_or(0)
}

#[no_mangle]
/// # Safety
/// `display` must be a live Xlib display pointer supplied by the caller.
pub unsafe extern "C" fn XConvertSelection(
    display: *mut Display,
    selection: Atom,
    target: Atom,
    property: Atom,
    requestor: Window,
    time: Time,
) -> c_int {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(originals) = originals() else {
            return 0;
        };
        if is_clipboard(display, selection) {
            if let Some(bridge) = bridge() {
                let remote = SelectionSnapshot::lock(&bridge.selection).is_remote();
                if remote && bridge.convert_selection(requestor, target, property, time) {
                    return 1;
                }
            }
        }
        unsafe {
            (originals.convert_selection)(display, selection, target, property, requestor, time)
        }
    }))
    .unwrap_or(0)
}
