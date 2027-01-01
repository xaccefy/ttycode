//! Prints how long painting a window takes: `cargo run --release --example paint`.
use std::time::Instant;
use ttycode::files::Files;
use ttycode::gfx::Screen;
use ttycode::theme::generate::Palette;
use ttycode::workbench::{App, Hit};

fn main() {
    let folder = std::env::args().nth(1).map(std::path::PathBuf::from).unwrap_or_else(|| std::env::current_dir().unwrap());
    let file = std::env::args().nth(2);
    let rounds: usize = std::env::args().nth(3).and_then(|n| n.parse().ok()).unwrap_or(200);
    let (jobs, _messages) = std::sync::mpsc::channel();
    let mut app = App::new(jobs, Palette::default(), Files::Local, vec![folder.clone()], false);
    app.start(Default::default());
    if let Some(file) = file {
        app.open(&folder.join(file), Default::default());
    }
    let mut screen = Screen::new((1440, 912), 1.0, &app.fonts(), app.color("editor.background")).unwrap();
    let mut frame = |app: &mut App| {
        let mut painter = screen.painter::<Hit>();
        app.measure = Some(screen.painter());
        app.paint(&mut painter);
        let drawn = screen.finish(painter);
        app.regions = drawn.regions;
    };
    frame(&mut app);
    let begun = Instant::now();
    for _ in 0..rounds {
        frame(&mut app);
    }
    println!("{:.2} ms a frame", begun.elapsed().as_secs_f64() * 1e3 / rounds as f64);
}
