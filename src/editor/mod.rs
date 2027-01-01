//! The text editor.

pub mod document;
pub mod edit;
pub mod emmet;
pub mod folding;
pub mod highlight;
pub mod inline;
pub mod lines;
pub mod markup;
pub mod snippet;
pub mod view;

pub use document::{Document, DocumentId};
pub use view::View;
