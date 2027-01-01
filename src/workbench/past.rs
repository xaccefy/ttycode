//! What was typed in a field before, for the arrow keys to go through.

/// More is not kept of a field.
const MOST: usize = 100;

#[derive(Debug, Clone, Default)]
pub struct Past {
    /// The last one last, each once.
    items: Vec<String>,
    /// The one that shows; past the end when none does.
    at: usize,
}

impl Past {
    pub fn new(items: impl IntoIterator<Item = String>) -> Past {
        let mut past = Past::default();
        items.into_iter().for_each(|item| past.add(&item));
        past
    }

    pub fn items(&self) -> &[String] {
        &self.items
    }

    /// Something took effect: it is the last from now on.
    pub fn add(&mut self, text: &str) {
        if !text.is_empty() {
            self.items.retain(|i| i != text);
            self.items.push(text.to_string());
            self.items.drain(..self.items.len().saturating_sub(MOST));
        }
        self.at = self.items.len().saturating_sub(1);
    }

    pub fn clear(&mut self) {
        *self = Past::default();
    }

    /// What was typed before the text that shows now.
    pub fn back(&mut self, now: &str) -> Option<String> {
        if !self.items.iter().any(|i| i == now) {
            self.add(now);
            if now.is_empty() {
                self.at = self.items.len();
            }
        }
        loop {
            self.at = self.at.checked_sub(1)?;
            match self.items.get(self.at) {
                Some(item) if item != now => return Some(item.clone()),
                Some(_) => {}
                None => return None,
            }
        }
    }

    /// What was typed after the text that shows now; past the last it is nothing.
    pub fn forward(&mut self, now: &str) -> Option<String> {
        if !self.items.iter().any(|i| i == now) {
            self.add(now);
        }
        loop {
            if self.at >= self.items.len() {
                return (!now.is_empty()).then(String::new);
            }
            self.at += 1;
            match self.items.get(self.at) {
                Some(item) if item != now => return Some(item.clone()),
                Some(_) => {}
                None => return (!now.is_empty()).then(String::new),
            }
        }
    }

    /// Whether nothing was typed after the text that shows now.
    pub fn is_last(&self, now: &str) -> bool {
        self.items.last().is_none_or(|last| last == now) || !self.items.iter().any(|i| i == now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_arrows_go_through_what_was_typed() {
        let mut past = Past::new(["one", "two", "one", ""].map(String::from));
        assert_eq!(past.items(), ["two", "one"]);
        assert_eq!(past.back("one").as_deref(), Some("two"));
        assert_eq!(past.back("two"), None);
        assert_eq!(past.forward("two").as_deref(), Some("one"));
        assert!(past.is_last("one"));
        // Past the last one the field is empty.
        assert_eq!(past.forward("one").as_deref(), Some(""));
        assert_eq!(past.back("").as_deref(), Some("one"));
        // What is being typed is not lost on the way back.
        assert_eq!(past.back("new").as_deref(), Some("one"));
        assert_eq!(past.forward("one").as_deref(), Some("new"));
        assert_eq!(Past::default().back(""), None);
    }
}
