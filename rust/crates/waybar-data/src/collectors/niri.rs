use crate::{format::Formatter, hub::Hub};
use niri_ipc::{
    socket::Socket,
    state::{EventStreamState, EventStreamStatePart},
    Event, Request, Response,
};
use std::{
    panic::{catch_unwind, AssertUnwindSafe},
    sync::Arc,
    thread,
    time::Duration,
};

pub(super) struct NiriCollector;

impl NiriCollector {
    pub(super) fn start(hub: Arc<Hub>) {
        thread::Builder::new()
            .name("waybar-data-niri".to_owned())
            .spawn(move || {
                let mut retry = Duration::from_millis(250);
                loop {
                    match event_stream(&hub, &mut retry) {
                        Ok(()) => retry = Duration::from_millis(250),
                        Err(error) => {
                            eprintln!(
                                "waybar-data collector niri: {error}; reconnecting in {retry:?}"
                            );
                            hub.publish("window", Formatter::unavailable(&error));
                            hub.publish("workspaces", Formatter::unavailable(&error));
                            thread::sleep(retry);
                            retry = (retry * 2).min(Duration::from_secs(5));
                        }
                    }
                }
            })
            .unwrap_or_else(|error| panic!("failed to start Niri collector: {error}"));
    }
}

fn event_stream(hub: &Hub, retry: &mut Duration) -> Result<(), String> {
    let mut socket = Socket::connect().map_err(|error| error.to_string())?;
    let response = socket
        .send(Request::EventStream)
        .map_err(|error| error.to_string())?;
    if !matches!(response, Ok(Response::Handled)) {
        return Err(format!("Niri rejected event stream request: {response:?}"));
    }
    let mut state = EventStreamState::default();
    let mut next_event = socket.read_events();
    loop {
        let event = next_event().map_err(|error| error.to_string())?;
        let window_changed = matches!(
            event,
            Event::WindowsChanged { .. }
                | Event::WindowOpenedOrChanged { .. }
                | Event::WindowClosed { .. }
                | Event::WindowFocusChanged { .. }
        );
        let workspaces_changed = matches!(
            event,
            Event::WorkspacesChanged { .. } | Event::WorkspaceActivated { .. }
        );
        if catch_unwind(AssertUnwindSafe(|| state.apply(event))).is_err() {
            return Err(
                "Niri event sequence could not be applied; requesting a fresh snapshot".to_owned(),
            );
        }
        *retry = Duration::from_millis(250);
        if window_changed {
            publish_window(hub, &state);
        }
        if workspaces_changed {
            publish_workspaces(hub, &state);
        }
    }
}

fn publish_window(hub: &Hub, snapshot: &EventStreamState) {
    let active = snapshot
        .windows
        .windows
        .values()
        .find(|window| window.is_focused);
    let Some(window) = active else {
        hub.publish(
            "window",
            Formatter::plain_state("", "No focused window", "inactive"),
        );
        return;
    };
    let title = window.title.as_deref().unwrap_or("Untitled window");
    let (icon, title) = rewrite_title(title);
    let title = truncate(&title, 30);
    let text = format!("{icon} {}", Formatter::escape_pango(&title));
    let tooltip = Formatter::escape_pango(window.title.as_deref().unwrap_or("Untitled window"));
    hub.publish("window", Formatter::state(text, tooltip, "active", None));
}

fn publish_workspaces(hub: &Hub, snapshot: &EventStreamState) {
    let mut workspaces: Vec<_> = snapshot.workspaces.workspaces.values().collect();
    workspaces.sort_by(|left, right| {
        left.output
            .cmp(&right.output)
            .then(left.idx.cmp(&right.idx))
            .then(left.id.cmp(&right.id))
    });
    let text = workspaces
        .iter()
        .map(|workspace| {
            let label = workspace
                .name
                .as_deref()
                .map(str::to_owned)
                .unwrap_or_else(|| workspace_icon(workspace.idx).to_owned());
            let label = Formatter::escape_pango(&label);
            if workspace.is_focused {
                format!("<span weight='bold' underline='single'>{label}</span>")
            } else if workspace.is_active {
                format!("<span weight='bold'>{label}</span>")
            } else {
                format!("<span alpha='55%'>{label}</span>")
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    let tooltip = if workspaces.is_empty() {
        "No workspaces reported by Niri".to_owned()
    } else {
        workspaces
            .iter()
            .map(|workspace| {
                let name = workspace.name.as_deref().unwrap_or("unnamed");
                let marker = if workspace.is_focused {
                    " · focused"
                } else {
                    ""
                };
                format!(
                    "{}{} · {}{marker}",
                    workspace.idx,
                    workspace
                        .output
                        .as_deref()
                        .map(|output| format!(" · {}", Formatter::escape_pango(output)))
                        .unwrap_or_default(),
                    Formatter::escape_pango(name)
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let class = if workspaces.iter().any(|workspace| workspace.is_focused) {
        "active"
    } else {
        "inactive"
    };
    hub.publish("workspaces", Formatter::state(text, tooltip, class, None));
}

fn rewrite_title(title: &str) -> (&'static str, String) {
    for (suffix, icon) in [
        (" - Mozilla Firefox", "🌎"),
        (" - Visual Studio Code", "󰨞"),
        (" - Discord", "󰙯"),
    ] {
        if let Some(prefix) = title.strip_suffix(suffix) {
            return (icon, prefix.to_owned());
        }
    }
    ("󰖯", title.to_owned())
}

fn workspace_icon(index: u8) -> &'static str {
    match index {
        1 => "󰲠",
        2 => "󰲢",
        3 => "󰲤",
        4 => "󰲦",
        5 => "󰲨",
        6 => "󰲪",
        7 => "󰲬",
        8 => "󰲮",
        9 => "󰲰",
        10 => "󰿬",
        _ => "",
    }
}

fn truncate(title: &str, maximum: usize) -> String {
    let mut characters = title.chars();
    let prefix: String = characters.by_ref().take(maximum).collect();
    if characters.next().is_some() {
        format!(
            "{}…",
            prefix
                .chars()
                .take(maximum.saturating_sub(1))
                .collect::<String>()
        )
    } else {
        prefix
    }
}
