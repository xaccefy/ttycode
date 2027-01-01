//! Splits a terminal's output into printable characters and escape sequences, across reads.

pub enum Event<'a> {
    Print(char),
    Control(u8),
    Esc(u8),
    Csi { prefix: u8, params: &'a str, middle: &'a str, last: u8 },
    Osc(&'a [u8]),
    Dcs,
    Apc(&'a [u8]),
}

#[derive(Default)]
pub struct Parser {
    held: Vec<u8>,
}

enum Step {
    /// This many bytes made one event.
    Took(usize),
    /// The sequence goes on in the next read.
    More,
}

impl Parser {
    pub fn feed(&mut self, bytes: &[u8], mut each: impl FnMut(Event<'_>)) {
        self.held.extend_from_slice(bytes);
        let held = std::mem::take(&mut self.held);
        let mut at = 0;
        while at < held.len() {
            match step(&held[at..], &mut each) {
                Step::Took(n) => at += n.max(1),
                Step::More => break,
            }
        }
        self.held = held[at..].to_vec();
    }
}

fn step(buf: &[u8], each: &mut impl FnMut(Event<'_>)) -> Step {
    match buf[0] {
        0x1b => escape(buf, each),
        b @ (0..=0x1a | 0x1c..=0x1f | 0x7f) => {
            each(Event::Control(b));
            Step::Took(1)
        }
        first => {
            let len = match first {
                0..=0x7f => 1,
                0xc0..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf7 => 4,
                _ => 1,
            };
            if buf.len() < len {
                return Step::More;
            }
            if let Some(c) = std::str::from_utf8(&buf[..len]).ok().and_then(|s| s.chars().next()) {
                each(Event::Print(c));
            }
            Step::Took(len)
        }
    }
}

fn escape(buf: &[u8], each: &mut impl FnMut(Event<'_>)) -> Step {
    let Some(&kind) = buf.get(1) else { return Step::More };
    match kind {
        b'[' => {
            let mut at = 2;
            let prefix = match buf.get(at) {
                None => return Step::More,
                Some(&b @ (b'?' | b'>' | b'<' | b'=')) => {
                    at += 1;
                    b
                }
                Some(_) => 0,
            };
            let params = at;
            while buf.get(at).is_some_and(|b| (0x30..=0x3f).contains(b)) {
                at += 1;
            }
            let middle = at;
            while buf.get(at).is_some_and(|b| (0x20..=0x2f).contains(b)) {
                at += 1;
            }
            let Some(&last) = buf.get(at) else { return Step::More };
            each(Event::Csi {
                prefix,
                params: std::str::from_utf8(&buf[params..middle]).unwrap_or(""),
                middle: std::str::from_utf8(&buf[middle..at]).unwrap_or(""),
                last,
            });
            Step::Took(at + 1)
        }
        b']' | b'P' | b'_' | b'^' | b'X' => {
            let mut at = 2;
            loop {
                match buf.get(at) {
                    None => return Step::More,
                    Some(7) if kind == b']' => {
                        each(Event::Osc(&buf[2..at]));
                        return Step::Took(at + 1);
                    }
                    Some(0x1b) => match buf.get(at + 1) {
                        None => return Step::More,
                        Some(b'\\') => {
                            let body = &buf[2..at];
                            match kind {
                                b']' => each(Event::Osc(body)),
                                b'P' => each(Event::Dcs),
                                b'_' => each(Event::Apc(body)),
                                _ => {}
                            }
                            return Step::Took(at + 2);
                        }
                        Some(_) => at += 1,
                    },
                    Some(_) => at += 1,
                }
            }
        }
        b'(' | b')' | b'*' | b'+' | b'#' | b'%' | b' ' => {
            if buf.len() < 3 { Step::More } else { Step::Took(3) }
        }
        b => {
            each(Event::Esc(b));
            Step::Took(2)
        }
    }
}
