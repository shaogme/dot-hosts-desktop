use crate::{
    shared::{SelectionSnapshot, SharedSelection},
    wayland::WaylandBridge,
    x11::X11Bridge,
};
use std::{
    io::{Error, ErrorKind, Result},
    sync::mpsc::{sync_channel, Receiver, SyncSender, TryRecvError, TrySendError},
    thread,
    time::Duration,
};

const COMMAND_CAPACITY: usize = 64;
const DISPATCH_INTERVAL: Duration = Duration::from_millis(20);

pub(crate) enum WorkerCommand {
    SetOwner {
        owner: u32,
        generation: u64,
        time: u32,
    },
    ConvertSelection {
        requestor: u32,
        target: u32,
        property: u32,
        time: u32,
    },
}

pub(crate) struct Worker;

impl Worker {
    pub(crate) fn start(selection: SharedSelection) -> Result<SyncSender<WorkerCommand>> {
        let (sender, receiver) = sync_channel(COMMAND_CAPACITY);
        let (ready_sender, ready_receiver) = sync_channel(1);
        let worker_selection = selection.clone();
        thread::Builder::new()
            .name("qq-clipboard-wayland".to_owned())
            .spawn(move || {
                let x11 = match X11Bridge::connect() {
                    Ok(connection) => connection,
                    Err(error) => {
                        let _ = ready_sender.send(Err(error.to_string()));
                        return;
                    }
                };
                let wayland = match WaylandBridge::connect(x11, worker_selection.clone()) {
                    Ok(connection) => connection,
                    Err(error) => {
                        let _ = ready_sender.send(Err(error.to_string()));
                        return;
                    }
                };
                let proxy_window = wayland.proxy_window();
                SelectionSnapshot::lock(&worker_selection).set_proxy_window(proxy_window);
                let _ = ready_sender.send(Ok(proxy_window));
                Self::run(receiver, wayland, worker_selection);
            })
            .map_err(|error| Error::other(format!("start clipboard worker: {error}")))?;
        match ready_receiver.recv_timeout(Duration::from_secs(3)) {
            Ok(Ok(_)) => Ok(sender),
            Ok(Err(message)) => Err(Error::new(ErrorKind::Unsupported, message)),
            Err(error) => Err(Error::new(
                ErrorKind::TimedOut,
                format!("clipboard worker startup timed out: {error}"),
            )),
        }
    }

    pub(crate) fn try_send(
        sender: &SyncSender<WorkerCommand>,
        command: WorkerCommand,
    ) -> Result<()> {
        sender.try_send(command).map_err(|error| match error {
            TrySendError::Full(_) => {
                Error::new(ErrorKind::WouldBlock, "clipboard request queue is full")
            }
            TrySendError::Disconnected(_) => {
                Error::new(ErrorKind::BrokenPipe, "clipboard worker is unavailable")
            }
        })
    }

    fn run(
        receiver: Receiver<WorkerCommand>,
        mut wayland: WaylandBridge,
        selection: SharedSelection,
    ) {
        loop {
            if let Err(error) = wayland.dispatch(Duration::ZERO) {
                SelectionSnapshot::lock(&selection).set_unknown();
                eprintln!("qq-clipboard-bridge: Wayland connection stopped: {error}");
                return;
            }
            match receiver.try_recv() {
                Ok(command) => {
                    if let Err(error) = Self::handle(command, &mut wayland) {
                        eprintln!("qq-clipboard-bridge: clipboard request failed: {error}");
                    }
                    continue;
                }
                Err(TryRecvError::Disconnected) => return,
                Err(TryRecvError::Empty) => {}
            }
            if let Err(error) = wayland.dispatch(DISPATCH_INTERVAL) {
                SelectionSnapshot::lock(&selection).set_unknown();
                eprintln!("qq-clipboard-bridge: Wayland connection stopped: {error}");
                return;
            }
        }
    }

    fn handle(command: WorkerCommand, wayland: &mut WaylandBridge) -> Result<()> {
        match command {
            WorkerCommand::SetOwner {
                owner,
                generation,
                time,
            } => wayland.set_owner(owner, generation, time),
            WorkerCommand::ConvertSelection {
                requestor,
                target,
                property,
                time,
            } => wayland.convert_selection(requestor, target, property, time),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Worker, WorkerCommand};
    use std::{io::ErrorKind, sync::mpsc::sync_channel};

    const COMMAND_CAPACITY: usize = 64;

    fn owner_command(generation: u64) -> WorkerCommand {
        WorkerCommand::SetOwner {
            owner: 1,
            generation,
            time: 0,
        }
    }

    #[test]
    fn command_queue_is_bounded_and_reports_disconnects() {
        let (sender, receiver) = sync_channel(COMMAND_CAPACITY);
        for generation in 0..COMMAND_CAPACITY as u64 {
            assert!(Worker::try_send(&sender, owner_command(generation)).is_ok());
        }
        assert_eq!(
            Worker::try_send(&sender, owner_command(100))
                .unwrap_err()
                .kind(),
            ErrorKind::WouldBlock
        );
        drop(receiver);
        assert_eq!(
            Worker::try_send(&sender, owner_command(101))
                .unwrap_err()
                .kind(),
            ErrorKind::BrokenPipe
        );
    }
}
