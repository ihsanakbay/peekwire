//! The sizes of the panes, and the columns of the table and its order, kept in a file between
//! launches.

use std::{fs, io, path::PathBuf};

use rune_kit::SortDir;
use serde_json::{Map, Value, json};

use crate::{app::Peekwire, ui::requests::columns};

impl Peekwire {
    /// Lays the window out as saved in `path`, and has [`Self::save_layout`] save it there.
    pub fn restore_layout(&mut self, path: PathBuf) {
        let saved = fs::read_to_string(&path)
            .and_then(|text| Ok(serde_json::from_str::<Value>(&text)?))
            .unwrap_or_else(|error| {
                if error.kind() != io::ErrorKind::NotFound {
                    eprintln!("could not read the layout: {error}");
                }
                Value::Null
            });
        self.layout_file = Some(path);

        if let Some(ratio) = saved["sidebar"].as_f64() {
            self.sidebar_ratio = ratio as f32;
        }
        if let Some(ratio) = saved["table"].as_f64() {
            self.table_ratio = ratio as f32;
        }
        if let Some(is_shown) = saved["shows_sidebar"].as_bool() {
            self.shows_sidebar = is_shown;
        }
        for (column, width) in saved["widths"].as_object().into_iter().flatten() {
            if let Some(width) = width.as_f64() {
                self.table.set_column_width(column, width as f32);
            }
        }
        for column in texts(&saved["hidden"]) {
            self.table.hide_column(column);
        }
        self.table.set_column_order(texts(&saved["order"]));
        let sorted = saved["sort"]["column"].as_str();
        if let Some(column) = sorted.filter(|id| columns(true).iter().any(|it| it.id() == *id)) {
            let is_descending = saved["sort"]["descending"] == true;
            let direction = if is_descending {
                SortDir::Descending
            } else {
                SortDir::Ascending
            };
            self.table.set_sort(column, direction);
            self.exchanges.sort(column, is_descending);
        }
    }

    pub fn save_layout(&self) {
        let Some(path) = &self.layout_file else {
            return;
        };
        let columns = columns(true);
        let widths: Map<_, _> = columns
            .iter()
            .filter_map(|it| {
                Some((
                    it.id().to_string(),
                    self.table.column_width(it.id())?.into(),
                ))
            })
            .collect();
        let hidden: Vec<_> = columns
            .iter()
            .map(|it| it.id())
            .filter(|id| self.table.is_column_hidden(id))
            .collect();
        let layout = json!({
            "sidebar": self.sidebar_ratio,
            "table": self.table_ratio,
            "shows_sidebar": self.shows_sidebar,
            "widths": widths,
            "hidden": hidden,
            "order": self.table.column_order(),
            "sort": self.table.sort().map(|(column, direction)| json!({
                "column": column,
                "descending": direction == SortDir::Descending,
            })),
        });
        if let Err(error) = fs::write(path, format!("{layout:#}")) {
            eprintln!("could not save the layout: {error}");
        }
    }
}

fn texts(list: &Value) -> impl Iterator<Item = &str> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

#[cfg(test)]
mod tests {
    use std::{path::Path, sync::Arc};

    use rune::image::ImageCache;

    use super::*;

    fn peekwire(path: &Path) -> Peekwire {
        let mut state = Peekwire::new(
            String::new(),
            None,
            Default::default(),
            Default::default(),
            Default::default(),
            ImageCache::new(Arc::new(|| {})),
        );
        state.restore_layout(path.to_path_buf());
        state
    }

    #[test]
    fn remembers_the_layout() {
        let path = std::env::temp_dir().join(format!("peekwire-layout-{}", std::process::id()));
        let mut state = peekwire(&path);
        state.sidebar_ratio = 0.25;
        state.shows_sidebar = false;
        state.table.set_column_width("host", 240.);
        state.table.hide_column("size");
        state.table.set_column_order(["path", "started"]);
        state.table.set_sort("duration", SortDir::Descending);
        state.save_layout();

        let loaded = peekwire(&path);
        fs::remove_file(path).unwrap();

        assert_eq!(loaded.sidebar_ratio, 0.25);
        assert_eq!(loaded.table_ratio, state.table_ratio);
        assert!(!loaded.shows_sidebar);
        assert_eq!(loaded.table.column_width("host"), Some(240.));
        assert_eq!(loaded.table.column_width("path"), None);
        assert!(loaded.table.is_column_hidden("size"));
        assert!(!loaded.table.is_column_hidden("host"));
        assert_eq!(loaded.table.column_order(), ["path", "started"]);
        let sort = loaded.table.sort();
        assert_eq!(sort, Some(("duration", SortDir::Descending)));
    }
}
