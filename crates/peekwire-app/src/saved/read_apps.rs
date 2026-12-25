//! The apps on this Mac whose https requests the user wants to read.

use serde_json::Value;

use super::saved_list::{Saved, SavedList};

pub type ReadApps = SavedList<String>;

impl Saved for String {
    const NAME: &'static str = "apps to read";

    fn to_json(&self) -> Value {
        self.as_str().into()
    }

    fn from_json(value: &Value) -> Option<Self> {
        value.as_str().map(Into::into)
    }
}
