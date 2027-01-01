//! `ttycode`: VS Code's workbench inside a terminal.

fn main() {
    let began = std::time::Instant::now();
    ttycode::frugal_memory();
    let args = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    std::process::exit(ttycode::cli::main(args, began));
}
