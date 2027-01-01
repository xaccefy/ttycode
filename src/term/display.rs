//! The scale of the displays of this machine: the terminal does not tell which part of its pixels
//! come from a high density display.

use std::collections::HashMap;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use wayland_client::protocol::{wl_output, wl_registry};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum, delegate_noop};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};

/// The different scales there are, empty when nothing tells, and how many pictures a second the
/// fastest display shows. A slow answer counts as none.
pub fn displays() -> (Vec<f32>, Option<f32>) {
    let (tell, told) = mpsc::sync_channel(1);
    let asked = std::thread::Builder::new().name("displays".into()).stack_size(256 << 10).spawn(move || {
        let _ = tell.send(wayland().unwrap_or_default());
    });
    let (mut scales, rate) = asked.ok().and_then(|_| told.recv_timeout(Duration::from_millis(200)).ok()).unwrap_or_default();
    if scales.is_empty() {
        scales.extend(x11());
    }
    scales.sort_by(f32::total_cmp);
    scales.dedup_by(|a, b| (*a - *b).abs() < 0.01);
    (scales, rate)
}

/// X11 has one scale for all displays, kept with the resources of the server.
fn x11() -> Option<f32> {
    std::env::var_os("DISPLAY").filter(|d| !d.is_empty())?;
    let out = std::process::Command::new("xrdb").arg("-query").stderr(std::process::Stdio::null()).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let dpi: f32 = text.lines().find_map(|line| line.strip_prefix("Xft.dpi:"))?.trim().parse().ok()?;
    (dpi > 0.0).then_some(dpi / 96.0)
}

#[derive(Default, Clone, Copy)]
struct Output {
    scale: i32,
    width: i32,
    height: i32,
    sideways: bool,
    /// Pictures in a thousand seconds.
    refresh: i32,
    logical: Option<i32>,
}

impl Output {
    fn scale(&self) -> Option<f32> {
        let width = if self.sideways { self.height } else { self.width };
        if width <= 0 {
            return None;
        }
        // The logical size tells fractional scales, which the output itself rounds up.
        Some(match self.logical.filter(|w| *w > 0) {
            Some(logical) => (width as f32 / logical as f32 * 120.0).round() / 120.0,
            None => self.scale.max(1) as f32,
        })
    }
}

#[derive(Default)]
struct Outputs {
    found: HashMap<u32, Output>,
    bound: Vec<(u32, wl_output::WlOutput)>,
    manager: Option<zxdg_output_manager_v1::ZxdgOutputManagerV1>,
}

fn wayland() -> Option<(Vec<f32>, Option<f32>)> {
    let name = std::env::var("WAYLAND_DISPLAY").ok().filter(|n| !n.is_empty())?;
    let path = if name.starts_with('/') { PathBuf::from(name) } else { PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join(name) };
    let connection = Connection::from_socket(UnixStream::connect(path).ok()?).ok()?;
    let mut queue = connection.new_event_queue::<Outputs>();
    let handle = queue.handle();
    connection.display().get_registry(&handle, ());
    let mut outputs = Outputs::default();
    queue.roundtrip(&mut outputs).ok()?;
    if let Some(manager) = &outputs.manager {
        for (id, output) in &outputs.bound {
            manager.get_xdg_output(output, &handle, *id);
        }
    }
    queue.roundtrip(&mut outputs).ok()?;
    let rate = outputs.found.values().map(|o| o.refresh).max().filter(|r| *r > 0).map(|r| r as f32 / 1000.0);
    Some((outputs.found.values().filter_map(Output::scale).collect(), rate))
}

impl Dispatch<wl_registry::WlRegistry, ()> for Outputs {
    fn event(state: &mut Self, registry: &wl_registry::WlRegistry, event: wl_registry::Event, (): &(), _: &Connection, handle: &QueueHandle<Self>) {
        let wl_registry::Event::Global { name, interface, version } = event else { return };
        if interface == wl_output::WlOutput::interface().name {
            state.found.insert(name, Output::default());
            state.bound.push((name, registry.bind(name, version.min(2), handle, name)));
        } else if interface == zxdg_output_manager_v1::ZxdgOutputManagerV1::interface().name {
            state.manager = Some(registry.bind(name, version.min(2), handle, ()));
        }
    }
}

impl Dispatch<wl_output::WlOutput, u32> for Outputs {
    fn event(state: &mut Self, _: &wl_output::WlOutput, event: wl_output::Event, id: &u32, _: &Connection, _: &QueueHandle<Self>) {
        use wl_output::Transform;
        let output = state.found.entry(*id).or_default();
        match event {
            wl_output::Event::Scale { factor } => output.scale = factor,
            wl_output::Event::Mode { flags: WEnum::Value(flags), width, height, refresh } if flags.contains(wl_output::Mode::Current) => {
                (output.width, output.height, output.refresh) = (width, height, refresh);
            }
            wl_output::Event::Geometry { transform: WEnum::Value(transform), .. } => {
                output.sideways = matches!(transform, Transform::_90 | Transform::_270 | Transform::Flipped90 | Transform::Flipped270);
            }
            _ => {}
        }
    }
}

impl Dispatch<zxdg_output_v1::ZxdgOutputV1, u32> for Outputs {
    fn event(state: &mut Self, _: &zxdg_output_v1::ZxdgOutputV1, event: zxdg_output_v1::Event, id: &u32, _: &Connection, _: &QueueHandle<Self>) {
        if let zxdg_output_v1::Event::LogicalSize { width, .. } = event {
            state.found.entry(*id).or_default().logical = Some(width);
        }
    }
}

delegate_noop!(Outputs: ignore zxdg_output_manager_v1::ZxdgOutputManagerV1);
