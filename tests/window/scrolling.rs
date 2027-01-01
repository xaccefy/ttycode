//! Scrolling with the wheel. The terminal moves pictures it has: what it shows then has to be what
//! it shows when everything is sent anew.

use std::time::Duration;

use vterm::MouseAction;

use super::{Place, Window};

impl Window<'_> {
    /// Steps of the wheel in a row, as fingers or a hand make them. The bytes of pictures sent for it.
    fn wheel(&mut self, steps: i32, (x, y): (u32, u32)) -> u64 {
        let before = self.session.with(|t| t.graphics.transmitted_bytes);
        self.session.mouse(MouseAction::Move, 0, "", x, y).unwrap();
        for _ in 0..steps.abs() {
            self.session.mouse(if steps < 0 { MouseAction::WheelUp } else { MouseAction::WheelDown }, 0, "", x, y).unwrap();
            std::thread::sleep(Duration::from_millis(12));
        }
        self.settle();
        self.session.with(|t| t.graphics.transmitted_bytes) - before
    }

    fn same_as_anew(&mut self, what: &str) {
        self.settle();
        let shown = self.session.screenshot();
        let frames = self.session.frames().len();
        // To be told of a window size has everything sent again, as it may be another window.
        let pid = self.session.pid().to_string();
        assert!(std::process::Command::new("kill").args(["-WINCH", &pid]).status().unwrap().success());
        self.until("a new picture", || self.session.frames().len() > frames);
        self.settle();
        let anew = self.session.screenshot();
        let differ: Vec<usize> = (0..shown.rgba.len() / 4).filter(|n| shown.rgba[n * 4..n * 4 + 4] != anew.rgba[n * 4..n * 4 + 4]).collect();
        let place = |n: Option<&usize>| n.map(|n| (*n as u32 % shown.width, *n as u32 / shown.width));
        assert!(differ.is_empty(), "{what}: {} pixels differ, from {:?} to {:?}", differ.len(), place(differ.first()), place(differ.last()));
    }
}

#[test]
fn what_scrolled_looks_as_if_drawn_anew() {
    let place = Place::new("scrolling");
    let code: String = (0..700).map(|n| format!("/// Number {n}.\nfn number_{n}(text: &str) -> usize {{\n    let all = \"{}\";\n    all.len() + {n}\n}}\n\n", "ab cd ".repeat(n % 14))).collect();
    place.write("long.rs", &code);
    place.write("page.md", &(0..300).map(|n| format!("## Part {n}\n\nSome *words* about `{n}`, and a list:\n\n- one\n- two\n\n")).collect::<String>());
    for n in 0..120 {
        place.write(&format!("files/file{n:03}.txt"), "text\n");
    }
    let mut window = place.open(&["long.rs"]);
    let size = window.session.screenshot();
    let whole = u64::from(size.width * size.height * 4);
    let sent = window.wheel(20, (800, 400));
    assert!(sent < whole * 6, "{sent} bytes were sent for twenty steps, and {whole} is the whole window");
    window.same_as_anew("code, down");
    window.wheel(-7, (800, 400));
    window.same_as_anew("code, a part of the way back");
    window.wheel(300, (800, 400));
    window.same_as_anew("code, at the end");
    // Written in the middle of what was moved.
    window.keys("ctrl+g");
    window.text("1200");
    window.keys("enter");
    window.wheel(3, (800, 400));
    window.keys("end enter");
    window.text("let typed = 1;");
    window.same_as_anew("code that was written in");
    window.wheel(-2, (800, 400));
    window.same_as_anew("the same, scrolled again");

    window.keys("ctrl+p");
    window.text("page.md");
    window.keys("enter ctrl+shift+v");
    window.wheel(25, (800, 400));
    window.same_as_anew("a page");

    window.keys("ctrl+shift+e down down");
    window.wheel(6, (120, 300));
    window.same_as_anew("the list of files");
}
