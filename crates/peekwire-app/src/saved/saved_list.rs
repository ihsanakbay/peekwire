//! What the user made for the proxy, shared with it and kept in a file between launches.

use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, RwLock, RwLockReadGuard},
};

use serde_json::Value;

/// Something a [`SavedList`] can write to its file.
pub trait Saved: Sized {
    /// What several of them are called.
    const NAME: &'static str;

    fn to_json(&self) -> Value;
    fn from_json(value: &Value) -> Option<Self>;
}

pub struct SavedList<T> {
    /// Where the list is saved. `None` keeps it only until Peekwire quits.
    path: Option<PathBuf>,
    shared: Arc<RwLock<Vec<T>>>,
}

impl<T> Default for SavedList<T> {
    fn default() -> Self {
        Self {
            path: None,
            shared: Arc::default(),
        }
    }
}

impl<T: Saved> SavedList<T> {
    /// Reads the saved list into `shared`, where the proxy finds it.
    pub fn load(path: PathBuf, shared: Arc<RwLock<Vec<T>>>) -> Self {
        let saved = fs::read_to_string(&path)
            .and_then(|text| Ok(serde_json::from_str::<Vec<Value>>(&text)?));
        let (list, problem) = match saved {
            Ok(saved) => {
                let list: Vec<T> = saved.iter().filter_map(T::from_json).collect();
                let damaged = saved.len() - list.len();
                (list, (damaged > 0).then(|| format!("{damaged} damaged")))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => (Vec::new(), None),
            Err(error) => (Vec::new(), Some(error.to_string())),
        };
        *shared.write().unwrap() = list;

        let mut path = Some(path);
        if let Some(problem) = problem {
            eprintln!("could not read all {}: {problem}", T::NAME);
            // The next change overwrites the file. Without a copy it has to stay as it is.
            path = path.filter(|path| match back_up(path) {
                Ok(backup) => {
                    eprintln!("kept the file as {}", backup.display());
                    true
                }
                Err(error) => {
                    eprintln!("changes will not be saved, the file has no backup: {error}");
                    false
                }
            });
        }
        Self { path, shared }
    }

    pub fn list(&self) -> RwLockReadGuard<'_, Vec<T>> {
        self.shared.read().unwrap()
    }

    pub fn update(&self, change: impl FnOnce(&mut Vec<T>)) {
        change(&mut self.shared.write().unwrap());
        if let Some(path) = &self.path {
            let list: Value = self.list().iter().map(T::to_json).collect();
            if let Err(error) = replace(path, &format!("{list:#}")) {
                eprintln!("could not save the {}: {error}", T::NAME);
            }
        }
    }
}

fn back_up(path: &Path) -> io::Result<PathBuf> {
    let backup = path.with_extension("bak");
    fs::copy(path, &backup)?;
    Ok(backup)
}

/// Writes the file next to the old one first, so that a crash cannot leave half of it.
pub fn replace(path: &Path, text: &str) -> io::Result<()> {
    let new = path.with_extension("new");
    let mut file = File::create(&new)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    fs::rename(new, path)
}

#[cfg(test)]
mod tests {
    use std::{env, process};

    use super::*;

    impl Saved for u64 {
        const NAME: &'static str = "numbers";

        fn to_json(&self) -> Value {
            (*self).into()
        }

        fn from_json(value: &Value) -> Option<Self> {
            value.as_u64()
        }
    }

    /// Loads a file with `text`, adds 3 and returns the list, the file and its backup.
    fn add_to(name: &str, text: &str) -> (Vec<u64>, String, Option<String>) {
        let dir = env::temp_dir().join(format!("peekwire-{name}-{}", process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("numbers.json");
        fs::write(&path, text).unwrap();

        let numbers = SavedList::load(path.clone(), Arc::default());
        numbers.update(|list| list.push(3));

        let list = numbers.list().clone();
        let saved = fs::read_to_string(&path).unwrap();
        let backup = fs::read_to_string(dir.join("numbers.bak")).ok();
        fs::remove_dir_all(dir).unwrap();
        (list, saved.split_whitespace().collect(), backup)
    }

    #[test]
    fn overwrites_a_good_file_without_a_backup() {
        assert_eq!(
            add_to("good", "[1, 2]"),
            (vec![1, 2, 3], "[1,2,3]".into(), None)
        );
    }

    #[test]
    fn backs_up_a_file_it_cannot_read() {
        for (name, text, list) in [
            ("half", "[1, 2", vec![3]),
            ("damaged", "[1, \"two\"]", vec![1, 3]),
        ] {
            let (loaded, _, backup) = add_to(name, text);
            assert_eq!(loaded, list);
            assert_eq!(backup.as_deref(), Some(text));
        }
    }
}
