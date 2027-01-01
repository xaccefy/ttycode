//! `ttycode --serve`: shows the editor in a browser. The page is one canvas; what changed in each
//! frame is sent to it, and keys and the mouse come back.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::files::Files;
use crate::gfx::Screen;
use crate::term::input::{Button, Event, Key, KeyEvent, Mods, MouseEvent, MouseKind};
use crate::theme::generate::Palette;
use crate::workbench::{App, Hit, Message, Start};

const PAGE: &str = include_str!("serve.html");

/// What the program calls itself with, to go on serving when the command line is done.
pub const HERE: &str = "--serve-here";

/// Starts serving, tells the address and is done: `ttycode --shutdown` ends it.
pub fn command(args: Vec<String>) -> Result<i32, String> {
    use std::os::unix::process::CommandExt;
    // The colors of the terminal are only to be had from here.
    if !args.iter().any(|a| a == "--palette") {
        crate::cli::refresh_palette();
    }
    if args.iter().any(|a| a == "--prepare") {
        return Ok(0);
    }
    read_args(&args)?;
    let own = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut child = std::process::Command::new(own);
    child.arg(HERE).args(&args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
    // Out of the way of the terminal's signals.
    child.process_group(0);
    let mut child = child.spawn().map_err(|e| e.to_string())?;
    let mut line = String::new();
    if let Some(out) = child.stdout.take() {
        let _ = BufReader::new(out).read_line(&mut line);
    }
    if !line.starts_with("READY ") {
        return Err(if line.is_empty() { "could not start serving".into() } else { line.trim().to_string() });
    }
    print!("{line}");
    Ok(0)
}

#[derive(Default)]
struct Args {
    port: u16,
    path: Option<String>,
    palette: Option<String>,
}

fn read_args(args: &[String]) -> Result<Args, String> {
    let mut found = Args::default();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--port" => found.port = args.next().and_then(|p| p.parse().ok()).ok_or("--port needs a number")?,
            "--palette" => found.palette = Some(args.next().ok_or("--palette needs a value")?.clone()),
            // What the original passes along when it serves over ssh.
            "--import" => drop(args.next()),
            _ if arg.starts_with('-') => return Err(format!("unknown option {arg}")),
            _ => found.path = Some(arg.clone()),
        }
    }
    Ok(found)
}

/// The windows there are, to be closed in order when serving ends.
static WINDOWS: std::sync::Mutex<Vec<std::sync::mpsc::Sender<Message>>> = std::sync::Mutex::new(Vec::new());

fn close_windows() {
    let Ok(mut windows) = WINDOWS.lock() else { return };
    for window in windows.drain(..) {
        let (done, wait) = channel::<()>();
        let sent = window.send(Message::Finish(Box::new(move |app| {
            app.shut_down();
            app.quit = Some(0);
            drop(done);
        })));
        if sent.is_ok() {
            let _ = wait.recv_timeout(Duration::from_secs(2));
        }
    }
}

pub fn here(args: Vec<String>) -> Result<i32, String> {
    let begun = serve_here(&args);
    if let Err(error) = &begun {
        println!("{error}");
    }
    begun
}

fn serve_here(args: &[String]) -> Result<i32, String> {
    let args = read_args(args)?;
    let palette_file = args.palette.map_or_else(crate::paths::palette_cache, Into::into);
    let cwd = std::env::current_dir().unwrap_or_else(|_| crate::paths::home());
    let target = crate::paths::absolute(Path::new(args.path.as_deref().unwrap_or(".")), &cwd);
    let palette = std::fs::read_to_string(palette_file).ok().and_then(|t| serde_json::from_str::<Palette>(&t).ok()).unwrap_or_default();
    let listener = TcpListener::bind(("127.0.0.1", args.port)).map_err(|e| format!("could not listen: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let ends = crate::ipc::listen_as('s', |request, reply| {
        if request.shutdown {
            close_windows();
            reply.done();
            let _ = std::fs::remove_file(crate::paths::ipc_dir().join(format!("s{}.sock", std::process::id())));
            std::process::exit(0);
        }
    });
    let _ends = ends.map_err(|e| e.to_string())?;
    // Whoever has the address can run programs here, so nobody should be able to guess it.
    let token = token();
    println!("READY http://127.0.0.1:{port}/?token={token}");
    let _ = std::io::stdout().flush();
    for stream in listener.incoming().flatten() {
        let (token, target, palette) = (token.clone(), target.clone(), palette.clone());
        let _ = std::thread::Builder::new().name("browser".into()).stack_size(8 << 20).spawn(move || {
            let _ = answer(stream, &token, port, &target, palette);
        });
    }
    Ok(0)
}

fn token() -> String {
    let mut bytes = [0u8; 20];
    if let Ok(mut file) = std::fs::File::open("/dev/urandom") {
        let _ = file.read_exact(&mut bytes);
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Whether two texts are the same, in a time that does not tell where they differ.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |all, (a, b)| all | (a ^ b)) == 0
}

fn answer(mut stream: TcpStream, token: &str, port: u16, target: &Path, palette: Palette) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_nodelay(true)?;
    let mut lines = BufReader::new(stream.try_clone()?);
    let mut first = String::new();
    lines.read_line(&mut first)?;
    let address = first.split(' ').nth(1).unwrap_or("/").to_string();
    let (mut key, mut origin, mut host) = (String::new(), String::new(), String::new());
    loop {
        let mut line = String::new();
        if lines.read_line(&mut line)? == 0 || line.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            let value = value.trim().to_string();
            match name.to_ascii_lowercase().as_str() {
                "sec-websocket-key" => key = value,
                "origin" => origin = value,
                "host" => host = value,
                _ => {}
            }
        }
    }
    let (path, query) = address.split_once('?').unwrap_or((&address, ""));
    let given = query.split('&').find_map(|p| p.strip_prefix("token=")).unwrap_or_default();
    let refuse = |stream: &mut TcpStream, status: &str| write!(stream, "HTTP/1.1 {status}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
    // Another site may point a name of its own at this address: only ours will do.
    let hosts = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    if !hosts.contains(&host) || !same(given, token) || !origin.is_empty() && !hosts.iter().any(|h| origin == format!("http://{h}")) {
        return refuse(&mut stream, "403 Forbidden");
    }
    match path {
        "/" => write!(
            stream,
            "HTTP/1.1 200 OK\r\ncontent-type: text/html; charset=utf-8\r\ncontent-length: {}\r\ncache-control: no-store\r\nreferrer-policy: no-referrer\r\ncontent-security-policy: default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self' ws:\r\nconnection: close\r\n\r\n{PAGE}",
            PAGE.len()
        ),
        "/socket" if !key.is_empty() => {
            write!(stream, "HTTP/1.1 101 Switching Protocols\r\nupgrade: websocket\r\nconnection: Upgrade\r\nsec-websocket-accept: {}\r\n\r\n", accept(&key))?;
            stream.set_read_timeout(None)?;
            window(stream, lines, target, palette)
        }
        _ => refuse(&mut stream, "404 Not Found"),
    }
}

/// What proves to a browser that its request for a socket was understood.
fn accept(key: &str) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(sha1(format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes()))
}

fn sha1(data: &[u8]) -> [u8; 20] {
    let mut state: [u32; 5] = [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476, 0xc3d2_e1f0];
    let mut bytes = data.to_vec();
    bytes.push(0x80);
    bytes.resize(bytes.len().next_multiple_of(64) + if bytes.len() % 64 > 56 { 64 } else { 0 }, 0);
    let end = bytes.len();
    bytes[end - 8..].copy_from_slice(&(data.len() as u64 * 8).to_be_bytes());
    for block in bytes.chunks_exact(64) {
        let mut words = [0u32; 80];
        for (word, four) in words.iter_mut().zip(block.chunks_exact(4)) {
            *word = u32::from_be_bytes([four[0], four[1], four[2], four[3]]);
        }
        for i in 16..80 {
            words[i] = (words[i - 3] ^ words[i - 8] ^ words[i - 14] ^ words[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = state;
        for (i, word) in words.iter().enumerate() {
            let (f, k) = match i / 20 {
                0 => (b & c | !b & d, 0x5a82_7999),
                1 => (b ^ c ^ d, 0x6ed9_eba1),
                2 => (b & c | b & d | c & d, 0x8f1b_bcdc),
                _ => (b ^ c ^ d, 0xca62_c1d6u32),
            };
            let next = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(*word);
            (e, d, c, b, a) = (d, c, b.rotate_left(30), a, next);
        }
        for (sum, part) in state.iter_mut().zip([a, b, c, d, e]) {
            *sum = sum.wrapping_add(part);
        }
    }
    let mut out = [0; 20];
    for (four, word) in out.chunks_exact_mut(4).zip(state) {
        four.copy_from_slice(&word.to_be_bytes());
    }
    out
}

// Messages of the socket.

fn frame(kind: u8, data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x80 | kind];
    match data.len() {
        n @ 0..=125 => out.push(n as u8),
        n @ 126..=65535 => {
            out.push(126);
            out.extend((n as u16).to_be_bytes());
        }
        n => {
            out.push(127);
            out.extend((n as u64).to_be_bytes());
        }
    }
    out.extend_from_slice(data);
    out
}

/// Reads one message, put together from its parts; `None` when the socket was closed.
fn read_frame(from: &mut impl Read) -> Option<Vec<u8>> {
    let mut whole = Vec::new();
    loop {
        let mut head = [0u8; 2];
        from.read_exact(&mut head).ok()?;
        let length = match head[1] & 0x7f {
            126 => {
                let mut more = [0; 2];
                from.read_exact(&mut more).ok()?;
                u64::from(u16::from_be_bytes(more))
            }
            127 => {
                let mut more = [0; 8];
                from.read_exact(&mut more).ok()?;
                u64::from_be_bytes(more)
            }
            n => u64::from(n),
        };
        if length > 16 << 20 || head[1] & 0x80 == 0 {
            return None;
        }
        let mut mask = [0; 4];
        from.read_exact(&mut mask).ok()?;
        let mut data = vec![0; length as usize];
        from.read_exact(&mut data).ok()?;
        data.iter_mut().enumerate().for_each(|(i, b)| *b ^= mask[i % 4]);
        match head[0] & 0x0f {
            8 => return None,
            // Pings need no answer from here; browsers do not send them.
            9 | 10 => {}
            _ => {
                whole.extend(data);
                if head[0] & 0x80 != 0 {
                    return Some(whole);
                }
            }
        }
    }
}

enum Input {
    Event(Event),
    Size(u32, u32, f32),
    Shown,
}

fn mods(bits: u64) -> Mods {
    Mods { shift: bits & 1 != 0, alt: bits & 2 != 0, ctrl: bits & 4 != 0, meta: bits & 8 != 0 }
}

/// The key of a browser's event, as terminals would tell it.
fn key(name: &str, code: &str, mods: Mods) -> KeyEvent {
    let key = match name {
        "Enter" => Key::Enter,
        "Tab" => Key::Tab,
        "Backspace" => Key::Backspace,
        "Escape" => Key::Escape,
        "Delete" => Key::Delete,
        "Insert" => Key::Insert,
        "ArrowUp" => Key::Up,
        "ArrowDown" => Key::Down,
        "ArrowLeft" => Key::Left,
        "ArrowRight" => Key::Right,
        "Home" => Key::Home,
        "End" => Key::End,
        "PageUp" => Key::PageUp,
        "PageDown" => Key::PageDown,
        "ContextMenu" => Key::Menu,
        _ if name.len() > 1 && name.starts_with('F') && name[1..].parse::<u8>().is_ok() => Key::F(name[1..].parse().unwrap_or(1)),
        _ if name.chars().count() == 1 => {
            // Shortcuts go by the key itself, not by what it types with Shift.
            let plain = code.strip_prefix("Key").map(str::to_lowercase).or_else(|| code.strip_prefix("Digit").map(str::to_string));
            let typed = name.chars().next().unwrap_or(' ');
            let punctuation = match code {
                "Minus" => Some('-'),
                "Equal" => Some('='),
                "BracketLeft" => Some('['),
                "BracketRight" => Some(']'),
                "Backslash" => Some('\\'),
                "Semicolon" => Some(';'),
                "Quote" => Some('\''),
                "Backquote" => Some('`'),
                "Comma" => Some(','),
                "Period" => Some('.'),
                "Slash" => Some('/'),
                _ => None,
            };
            Key::Char(plain.and_then(|p| p.chars().next()).or(punctuation).unwrap_or(typed))
        }
        _ => Key::Other,
    };
    let text = (name.chars().count() == 1 && mods.types_text()).then(|| name.to_string());
    KeyEvent { key, mods, text }
}

fn read_input(message: &Value, held: &mut Option<Button>) -> Option<Input> {
    let number = |key: &str| message[key].as_f64().unwrap_or(0.0);
    let button = match message["button"].as_u64() {
        Some(1) => Button::Middle,
        Some(2) => Button::Right,
        _ => Button::Left,
    };
    let held_now = mods(message["mods"].as_u64().unwrap_or(0));
    let at = |kind| Input::Event(Event::Mouse(MouseEvent { kind, x: number("x") as i32, y: number("y") as i32, mods: held_now }));
    Some(match message["t"].as_str()? {
        "size" => Input::Size((number("w") as u32).clamp(200, 16_384), (number("h") as u32).clamp(120, 16_384), number("scale").clamp(0.5, 8.0) as f32),
        "shown" => Input::Shown,
        "focus" => Input::Event(Event::Focus(message["on"] == true)),
        "paste" => Input::Event(Event::Paste(message["text"].as_str()?.to_string())),
        "text" => Input::Event(Event::Key(KeyEvent { key: Key::Other, mods: Mods::NONE, text: Some(message["text"].as_str()?.to_string()) })),
        "key" => Input::Event(Event::Key(key(message["key"].as_str()?, message["code"].as_str().unwrap_or_default(), held_now))),
        "wheel" => at(MouseKind::Wheel(number("dx") as i32, number("dy") as i32)),
        "mouse" => match message["kind"].as_str()? {
            "down" => {
                *held = Some(button);
                at(MouseKind::Press(button))
            }
            "up" => {
                *held = None;
                at(MouseKind::Release(button))
            }
            _ if message["buttons"].as_u64() == Some(0) => {
                *held = None;
                at(MouseKind::Move)
            }
            _ => at(held.map_or(MouseKind::Move, MouseKind::Drag)),
        },
        _ => return None,
    })
}

/// One window, for as long as its page is open.
fn window(mut stream: TcpStream, mut from: BufReader<TcpStream>, target: &Path, palette: Palette) -> std::io::Result<()> {
    let (jobs, messages) = channel::<Message>();
    let (inputs, events) = channel::<Input>();
    let wake = jobs.clone();
    if let Ok(mut windows) = WINDOWS.lock() {
        // Those whose page was closed are gone.
        windows.retain(|w| w.send(Message::Signal).is_ok());
        windows.push(jobs.clone());
    }
    let _ = std::thread::Builder::new().name("browser input".into()).stack_size(256 << 10).spawn(move || {
        let mut held = None;
        while let Some(data) = read_frame(&mut from) {
            let input = serde_json::from_slice::<Value>(&data).ok().and_then(|v| read_input(&v, &mut held));
            if input.is_some_and(|i| inputs.send(i).is_err()) || wake.send(Message::Signal).is_err() {
                return;
            }
        }
        let _ = wake.send(Message::Finish(Box::new(|app| app.quit = Some(0))));
    });
    let mut start = Start::default();
    if target.is_dir() {
        start.folders.push(target.to_path_buf());
    } else {
        start.files.push(crate::ipc::OpenFile { path: target.to_path_buf(), ..Default::default() });
    }
    // The clipboard is that of the browser, which may be on another machine.
    let mut app = App::new(jobs, palette, Files::Local, start.folders.clone(), true);
    app.start(start);
    let outcome = show(&mut app, &mut stream, &messages, &events);
    app.shut_down();
    outcome
}

fn show(app: &mut App, stream: &mut TcpStream, messages: &Receiver<Message>, events: &Receiver<Input>) -> std::io::Result<()> {
    let mut screen: Option<Screen> = None;
    let (mut size, mut base) = ((0, 0), 1.0f32);
    let mut fonts = app.fonts();
    let (mut pointer, mut title) = ("", String::new());
    let mut sent: Option<Instant> = None;
    let mut dirty = false;
    loop {
        let ready = sent.is_none_or(|at| at.elapsed() > Duration::from_secs(1));
        if dirty && ready && size.0 > 0 {
            dirty = false;
            let scale = (base * 1.2f32.powf(app.config.number("window.zoomLevel") as f32)).clamp(0.4, 8.0);
            let back = app.color("editor.background").alpha(1.0);
            let screen = match &mut screen {
                Some(screen) => {
                    screen.resize(size, scale);
                    screen
                }
                none => none.insert(Screen::new(size, scale, &fonts, back).map_err(std::io::Error::other)?),
            };
            let wanted = app.fonts();
            if wanted != fonts {
                screen.set_fonts(&wanted);
                fonts = wanted;
            }
            screen.set_background(back, false);
            let mut painter = screen.painter::<Hit>();
            app.measure = Some(screen.painter());
            app.paint(&mut painter);
            let drawn = screen.finish(painter);
            app.regions = drawn.regions;
            let pixels = screen.pixels();
            for area in &drawn.changed {
                let mut rows = Vec::with_capacity((area.w * area.h * 4) as usize);
                for y in area.y..area.y + area.h {
                    let from = (y * pixels.width + area.x) as usize;
                    for pixel in &pixels.data[from..from + area.w as usize] {
                        rows.extend([(pixel >> 16) as u8, (pixel >> 8) as u8, *pixel as u8, 255]);
                    }
                }
                let mut data = Vec::new();
                for part in [area.x, area.y, area.w, area.h] {
                    data.extend((part as u16).to_le_bytes());
                }
                data.extend(miniz_oxide::deflate::compress_to_vec_zlib(&rows, 1));
                stream.write_all(&frame(2, &data))?;
            }
            let mut tell = |message: Value| stream.write_all(&frame(1, message.to_string().as_bytes()));
            if !drawn.changed.is_empty() {
                tell(json!({"t": "shown"}))?;
                sent = Some(Instant::now());
            }
            let shape = app.regions.iter().rev().find(|r| r.rect.contains(app.mouse.0, app.mouse.1)).map_or("default", |r| r.pointer.name());
            if shape != pointer {
                pointer = shape;
                tell(json!({"t": "cursor", "name": shape}))?;
            }
            let wanted = app.terminal_title();
            if wanted != title {
                tell(json!({"t": "title", "text": wanted}))?;
                title = wanted;
            }
            for text in std::mem::take(&mut app.clipboard.outgoing) {
                tell(json!({"t": "copy", "text": text}))?;
            }
        }
        let mut wait = app.wake.map(|at| at.saturating_duration_since(Instant::now())).unwrap_or(Duration::from_secs(3600));
        if dirty {
            wait = wait.min(Duration::from_millis(100));
        } else if app.coloring {
            wait = Duration::ZERO;
        }
        match messages.recv_timeout(wait.max(Duration::from_millis(1))) {
            Ok(message) => {
                let mut message = Some(message);
                while let Some(one) = message.take().or_else(|| messages.try_recv().ok()) {
                    if let Message::Finish(finish) = one {
                        finish(app);
                        dirty = true;
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) if app.idle() && !dirty => dirty = app.color_rest(),
            Err(RecvTimeoutError::Timeout) => {
                app.tick();
                dirty = true;
            }
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
        while let Ok(input) = events.try_recv() {
            match input {
                Input::Shown => sent = None,
                Input::Size(w, h, scale) => {
                    size = (w, h);
                    base = scale;
                    dirty = true;
                }
                Input::Event(event) => {
                    app.event(event);
                    dirty = true;
                }
            }
        }
        if app.quit.is_some() {
            let _ = stream.write_all(&frame(8, &[]));
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_handshake_is_that_of_the_standard() {
        assert_eq!(accept("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
        let hex = |data: &[u8]| sha1(data).iter().map(|b| format!("{b:02x}")).collect::<String>();
        assert_eq!(hex(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(hex(&[b'a'; 56]), "c2db330f6083854c99d4b5bfb6e8f29f201be699");
        assert_eq!(hex(&[b'a'; 200]), "e61cfffe0d9195a525fc6cf06ca2d77119c24a40");
    }

    #[test]
    fn messages_are_unmasked() {
        let mask = [1, 2, 3, 4];
        let part = |head: u8, text: &[u8]| {
            let mut out = vec![head, 0x80 | text.len() as u8];
            out.extend(mask);
            out.extend(text.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
            out
        };
        // In two parts, with a ping between them.
        let bytes = [part(0x01, b"hel"), part(0x89, b""), part(0x80, b"lo"), part(0x88, b"")].concat();
        let mut from = &bytes[..];
        assert_eq!(read_frame(&mut from).as_deref(), Some(&b"hello"[..]));
        assert_eq!(read_frame(&mut from), None);
        assert_eq!(&frame(1, &[7; 200])[..4], [0x81, 126, 0, 200]);
    }

    #[test]
    fn keys_of_a_browser_are_those_of_a_terminal() {
        let shift = mods(1);
        assert_eq!(key("A", "KeyA", shift), KeyEvent { key: Key::Char('a'), mods: shift, text: Some("A".into()) });
        assert_eq!(key("P", "KeyP", mods(5)), KeyEvent { key: Key::Char('p'), mods: mods(5), text: None });
        assert_eq!(key("F12", "F12", Mods::NONE).key, Key::F(12));
        assert_eq!(key("ArrowUp", "ArrowUp", Mods::NONE).key, Key::Up);
    }
}
