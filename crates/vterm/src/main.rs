//! Runs a program in the pretend terminal and follows a script of steps.
//!
//! ```text
//! vterm --size 150x45 --cell 9x19 --out DIR [--cwd DIR] [--remote] [--identity NAME] \
//!       --do "settle; shot start; key ctrl+p; type main; settle; shot palette" -- ttycode .
//! ```
//!
//! Steps, separated by `;` or new lines, from `--do` or the file after `--do-from`:
//! `settle [ms]`, `wait MS`, `key CHORD...`, `type TEXT`, `paste TEXT`, `click X Y`, `dblclick X Y`,
//! `rclick X Y`, `mclick X Y`, `move X Y`, `drag X Y X2 Y2`, `wheel DELTA X Y`, `resize COLS ROWS`,
//! `shot NAME`, `crop NAME X Y W H`, `mem`, `stats`, `text`, `layers PREFIX`, `exit`. A drag in parts is
//! `hold X Y`, `over X Y` and `drop X Y`. Keys held, such as `ctrl` or `ctrl+shift`, follow the place.
//!
//! For measuring: `start` tells how long the first picture took, `lag COUNT CHORD...` how long each
//! chord takes to change the picture, and `cpu MS` how much processor time is used meanwhile.

use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use vterm::{Config, Identity, MouseAction, Session, SessionOptions};

fn main() {
    if let Err(error) = run() {
        eprintln!("vterm: {error}");
        std::process::exit(1);
    }
}

fn pair(value: &str) -> Result<(u32, u32), String> {
    let (a, b) = value.split_once('x').ok_or_else(|| format!("{value} is not WxH"))?;
    Ok((a.parse().map_err(|_| "bad number")?, b.parse().map_err(|_| "bad number")?))
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let mut options = SessionOptions::default();
    let mut config = Config::default();
    let mut out = PathBuf::from(".");
    let mut script = String::from("settle; shot screen");
    let mut command: Vec<String> = Vec::new();
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--size" => (config.cols, config.rows) = pair(&value()?)?,
            "--cell" => config.cell = pair(&value()?)?,
            "--out" => out = PathBuf::from(value()?),
            "--cwd" => options.cwd = Some(PathBuf::from(value()?)),
            "--do" => script = value()?,
            "--do-from" => script = std::fs::read_to_string(value()?)?,
            "--identity" => config.identity = Identity(value()?),
            "--remote" => config.local = false,
            "--no-graphics" => config.graphics = false,
            "--legacy-keys" => config.kitty_keyboard = false,
            "--light" => {
                config.background = [255, 255, 255];
                config.foreground = [36, 41, 47];
            }
            "--env" => {
                let pair = value()?;
                let (name, value) = pair.split_once('=').ok_or("--env needs NAME=VALUE")?;
                options.env.push((name.into(), value.into()));
            }
            "--" => {
                command.extend(args.by_ref());
                break;
            }
            other => return Err(format!("unknown option {other}").into()),
        }
    }
    let (program, rest) = command.split_first().ok_or("no command after --")?;
    std::fs::create_dir_all(&out)?;
    options.config = config;
    let mut session = Session::spawn(program, rest, options)?;
    let second = Duration::from_secs(1);
    for step in script.split([';', '\n']).map(str::trim).filter(|s| !s.is_empty()) {
        let (name, rest) = step.split_once(' ').unwrap_or((step, ""));
        let numbers: Vec<i64> = rest.split_whitespace().filter_map(|n| n.parse().ok()).collect();
        let at = |i: usize| numbers.get(i).copied().unwrap_or(0).max(0) as u32;
        let held = rest.split_whitespace().last().filter(|word| word.parse::<i64>().is_err()).unwrap_or("");
        match name {
            "settle" => {
                let quiet = numbers.first().map_or(120, |ms| *ms as u64);
                if !session.settle(Duration::from_millis(quiet), 20 * second) {
                    eprintln!("vterm: the picture never settled");
                }
            }
            "wait" => std::thread::sleep(Duration::from_millis(u64::from(at(0)))),
            "key" => {
                for chord in rest.split_whitespace() {
                    session.key(chord)?;
                    std::thread::sleep(Duration::from_millis(8));
                }
            }
            "type" => session.text(rest)?,
            "paste" => session.paste(&rest.replace("\\n", "\n"))?,
            "click" | "dblclick" | "rclick" | "mclick" => {
                let button = match name {
                    "rclick" => 2,
                    "mclick" => 1,
                    _ => 0,
                };
                session.mouse(MouseAction::Move, 0, "", at(0), at(1))?;
                for _ in 0..if name == "dblclick" { 2 } else { 1 } {
                    session.mouse(MouseAction::Press, button, held, at(0), at(1))?;
                    session.mouse(MouseAction::Release, button, held, at(0), at(1))?;
                }
            }
            "move" => session.mouse(MouseAction::Move, 0, held, at(0), at(1))?,
            "hold" => session.mouse(MouseAction::Press, 0, held, at(0), at(1))?,
            "over" => session.mouse(MouseAction::Drag, 0, held, at(0), at(1))?,
            "drop" => {
                session.mouse(MouseAction::Drag, 0, held, at(0), at(1))?;
                session.mouse(MouseAction::Release, 0, held, at(0), at(1))?;
            }
            "drag" => {
                session.mouse(MouseAction::Press, 0, held, at(0), at(1))?;
                for step in 1..=8i64 {
                    let between = |from: u32, to: u32| (i64::from(from) + (i64::from(to) - i64::from(from)) * step / 8) as u32;
                    session.mouse(MouseAction::Drag, 0, held, between(at(0), at(2)), between(at(1), at(3)))?;
                    std::thread::sleep(Duration::from_millis(12));
                }
                session.mouse(MouseAction::Release, 0, held, at(2), at(3))?;
            }
            "wheel" => {
                let delta = numbers.first().copied().unwrap_or(1);
                let action = if delta < 0 { MouseAction::WheelUp } else { MouseAction::WheelDown };
                for _ in 0..delta.unsigned_abs() {
                    session.mouse(action, 0, "", at(1), at(2))?;
                }
            }
            "resize" => session.resize(at(0), at(1))?,
            "shot" => {
                let path = out.join(format!("{}.png", if rest.is_empty() { "screen" } else { rest }));
                std::fs::write(&path, session.screenshot().png())?;
                println!("{}", path.display());
            }
            "crop" => {
                let name = rest.split_whitespace().next().unwrap_or("crop");
                let path = out.join(format!("{name}.png"));
                std::fs::write(&path, session.screenshot().crop(at(0), at(1), at(2), at(3)).png())?;
                println!("{}", path.display());
            }
            "mem" => {
                let memory = session.memory();
                let mb = |bytes: u64| bytes as f64 / 1_048_576.0;
                println!("memory: {:.1} MB proportional, {:.1} MB resident", mb(memory.proportional), mb(memory.resident));
                let mut processes = memory.processes;
                processes.sort_by_key(|(_, _, bytes)| std::cmp::Reverse(*bytes));
                for (pid, name, bytes) in processes {
                    println!("  {:8.1} MB  {pid:7}  {}", mb(bytes), name.chars().take(110).collect::<String>());
                }
            }
            "stats" => session.with(|t| {
                println!(
                    "bytes {} frames {} images {} placements {} sent {} ({} bytes) modes {:?} title {:?} errors {:?}",
                    t.received,
                    t.frames,
                    t.graphics.image_count(),
                    t.graphics.placement_count(),
                    t.graphics.transmitted,
                    t.graphics.transmitted_bytes,
                    t.modes,
                    t.title,
                    t.graphics.errors,
                );
            }),
            "layers" => {
                for (n, (id, z, at, picture)) in session.with(|t| t.graphics.layers().into_iter().map(|(a, b, c, d)| (a, b, c, d.clone())).collect::<Vec<_>>()).into_iter().enumerate() {
                    let path = out.join(format!("{rest}{n}.png"));
                    std::fs::write(&path, picture.png())?;
                    println!("{} image {id} z {z} at {at:?} {}x{}", path.display(), picture.width, picture.height);
                }
            }
            "start" => {
                let took = session.frames().iter().map(|at| at.duration_since(session.started).as_secs_f64() * 1e3).collect::<Vec<_>>();
                println!("start: first frame after {:.1} ms, {} frames by {:.1} ms", took.first().unwrap_or(&f64::NAN), took.len(), took.last().unwrap_or(&f64::NAN));
            }
            "lag" => {
                for chord in rest.split_whitespace().skip(1) {
                    let mut took = Vec::new();
                    for _ in 0..at(0).max(1) {
                        if let Some(one) = session.time_to_frame(|s| s.key(chord))? {
                            took.push(one.as_secs_f64() * 1e3);
                        }
                        session.settle(Duration::from_millis(30), second);
                    }
                    took.sort_by(f64::total_cmp);
                    let part = |p: f64| took.get((p * took.len() as f64) as usize).or(took.last()).copied().unwrap_or(f64::NAN);
                    println!("lag {chord}: middle {:.1} ms, 95 of 100 within {:.1} ms, most {:.1} ms ({} of {})", part(0.5), part(0.95), part(1.0), took.len(), at(0).max(1));
                }
            }
            "cpu" => {
                let (own, others) = session.processor_time();
                let frames = session.frames().len();
                std::thread::sleep(Duration::from_millis(u64::from(at(0))));
                let (after, others_after) = session.processor_time();
                let share = |used: Duration| used.as_secs_f64() * 1e5 / f64::from(at(0).max(1));
                println!("cpu: {:.3} % of one processor, {:.3} % by what it started, {} frames", share(after.saturating_sub(own)), share(others_after.saturating_sub(others)), session.frames().len() - frames);
            }
            "text" => println!("{}", session.with(|t| t.text.clone())),
            "exit" => match session.wait_exit(5 * second) {
                Some(status) => println!("exited with {status}"),
                None => println!("still running"),
            },
            other => return Err(format!("unknown step {other}").into()),
        }
    }
    std::io::stdout().flush()?;
    Ok(())
}
