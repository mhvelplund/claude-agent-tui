//! A file picker drawn in the terminal, so it also works over SSH.

use std::{
    fs,
    path::{Path, PathBuf},
};

use ratatui::{
    Frame,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::{Constraint, Layout, Position, Rect},
    style::Stylize,
    text::Line,
    widgets::{List, ListState},
};

use crate::form::{FOCUSED, Hints, TextBox, typed};

#[derive(Clone, Debug, PartialEq)]
enum Entry {
    /// Choose the folder being shown.
    Here,
    Up,
    Folder(String),
    File(String),
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Open,
    Cancelled,
    Chosen(PathBuf),
}

pub struct Picker {
    /// Empty while choosing between Windows drives.
    folder: PathBuf,
    entries: Vec<Entry>,
    list: ListState,
    /// The file name, when picking a file to save.
    name: Option<TextBox>,
    /// Whether keys go to the list rather than the file name.
    in_list: bool,
    /// An existing file that Enter was pressed on once.
    overwrite: Option<PathBuf>,
    note: Option<String>,
    /// Where the list was last drawn.
    shown: Rect,
    hints: Hints,
}

impl Picker {
    pub fn folder(start: &Path) -> Self {
        Self::new(start, None)
    }

    pub fn save(start: &Path, name: &str) -> Self {
        Self::new(start, Some(TextBox::single(name)))
    }

    fn new(start: &Path, name: Option<TextBox>) -> Self {
        let mut picker = Self {
            folder: PathBuf::new(),
            entries: Vec::new(),
            list: ListState::default(),
            in_list: name.is_none(),
            name,
            overwrite: None,
            note: None,
            shown: Rect::ZERO,
            hints: Hints::default(),
        };
        // The folder may be gone by now; start from what is left of it.
        let start = start.ancestors().find(|p| p.is_dir());
        picker.go_to(start.unwrap_or(Path::new("/")).into());
        picker
    }

    fn go_to(&mut self, folder: PathBuf) {
        let mut entries = Vec::new();
        if folder.as_os_str().is_empty() {
            entries.extend(drives().map(Entry::Folder));
        } else {
            let found = match fs::read_dir(&folder) {
                Ok(found) => found,
                Err(error) => {
                    self.note = Some(format!("Can't open {}: {error}", folder.display()));
                    return;
                }
            };
            let (mut folders, mut files) = (Vec::new(), Vec::new());
            for entry in found.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                // The listing already has the type; only links need a (slow) look.
                let is_folder = match entry.file_type() {
                    Ok(kind) if !kind.is_symlink() => kind.is_dir(),
                    _ => entry.path().is_dir(),
                };
                if is_folder {
                    folders.push(name);
                } else {
                    files.push(name);
                }
            }
            folders.sort_by_key(|name| name.to_lowercase());
            files.sort_by_key(|name| name.to_lowercase());
            if self.name.is_none() {
                entries.push(Entry::Here);
                files.clear();
            }
            if parent(&folder).is_some() {
                entries.push(Entry::Up);
            }
            entries.extend(folders.into_iter().map(Entry::Folder));
            entries.extend(files.into_iter().map(Entry::File));
        }
        self.note = None;
        self.overwrite = None;
        // Going up selects the folder just left.
        let left = (parent(&self.folder).as_ref() == Some(&folder))
            .then(|| self.folder.file_name().unwrap_or(self.folder.as_os_str()))
            .map(|name| name.to_string_lossy().into_owned());
        let at = entries
            .iter()
            .position(|e| matches!((e, &left), (Entry::Folder(name), Some(left)) if name == left));
        self.list = ListState::default();
        self.list.select(Some(at.unwrap_or(0)));
        self.folder = folder;
        self.entries = entries;
    }

    fn go_up(&mut self) {
        if let Some(up) = parent(&self.folder) {
            self.go_to(up);
        }
    }

    fn move_by(&mut self, delta: isize) {
        let at = self.list.selected().unwrap_or(0);
        let last = self.entries.len().saturating_sub(1);
        self.list
            .select(Some(at.saturating_add_signed(delta).min(last)));
    }

    pub fn on_key(&mut self, key: KeyEvent) -> Outcome {
        self.note = None;
        if key.code != KeyCode::Enter {
            self.overwrite = None;
        }
        match key.code {
            KeyCode::Esc => return Outcome::Cancelled,
            KeyCode::Tab | KeyCode::BackTab if self.name.is_some() => self.in_list = !self.in_list,
            _ if self.in_list => return self.on_list_key(key),
            KeyCode::Enter => return self.save_here(),
            KeyCode::Up | KeyCode::Down => self.in_list = true,
            _ => {
                if let Some(name) = &mut self.name {
                    name.on_key(key);
                }
            }
        }
        Outcome::Open
    }

    /// A click on an entry is Enter on it; on a hint, the hint's key.
    pub fn click(&mut self, at: Position) -> Outcome {
        if let Some(key) = self.hints.at(at) {
            return self.on_key(key);
        }
        if self.shown.contains(at) {
            let index = self.list.offset() + usize::from(at.y - self.shown.y);
            if index < self.entries.len() {
                self.list.select(Some(index));
                (self.in_list, self.note, self.overwrite) = (true, None, None);
                return self.on_list_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            }
        } else if self.name.as_mut().is_some_and(|name| name.click(at)) {
            (self.in_list, self.note, self.overwrite) = (false, None, None);
        }
        Outcome::Open
    }

    /// The mouse wheel moves through the list.
    pub fn scroll(&mut self, delta: isize) {
        (self.in_list, self.note, self.overwrite) = (true, None, None);
        self.move_by(delta);
    }

    fn on_list_key(&mut self, key: KeyEvent) -> Outcome {
        match key.code {
            KeyCode::Up => self.move_by(-1),
            KeyCode::Down => self.move_by(1),
            KeyCode::PageUp => self.move_by(-10),
            KeyCode::PageDown => self.move_by(10),
            KeyCode::Home => self.move_by(isize::MIN),
            KeyCode::End => self.move_by(isize::MAX),
            KeyCode::Left | KeyCode::Backspace => self.go_up(),
            KeyCode::Enter | KeyCode::Right => {
                let entry = self.list.selected().and_then(|at| self.entries.get(at));
                match entry.cloned() {
                    Some(Entry::Here) if key.code == KeyCode::Enter => {
                        return Outcome::Chosen(self.folder.clone());
                    }
                    Some(Entry::Up) => self.go_up(),
                    Some(Entry::Folder(name)) => self.go_to(self.folder.join(name)),
                    Some(Entry::File(name)) => {
                        self.name = Some(TextBox::single(&name));
                        self.in_list = false;
                    }
                    Some(Entry::Here) | None => {}
                }
            }
            _ => {
                if let Some(c) = typed(key) {
                    self.jump(c);
                }
            }
        }
        Outcome::Open
    }

    /// Selects the next entry starting with a letter, wrapping around.
    fn jump(&mut self, c: char) {
        let at = self.list.selected().unwrap_or(0);
        let len = self.entries.len();
        let hit = (1..=len).map(|i| (at + i) % len).find(|i| {
            let (Entry::Folder(name) | Entry::File(name)) = &self.entries[*i] else {
                return false;
            };
            name.to_lowercase()
                .starts_with(&c.to_lowercase().to_string())
        });
        if hit.is_some() {
            self.list.select(hit);
        }
    }

    fn save_here(&mut self) -> Outcome {
        let name = self.name.as_ref().map(TextBox::text).unwrap_or_default();
        let path = self.folder.join(name.trim());
        self.note = if name.trim().is_empty() {
            Some("Type a file name.".into())
        } else if path.is_dir() {
            Some("That is a folder. Type a file name.".into())
        } else if !path.is_absolute() || !path.parent().is_some_and(Path::is_dir) {
            Some("That folder doesn't exist.".into())
        } else if path.exists() && self.overwrite.as_ref() != Some(&path) {
            self.overwrite = Some(path);
            Some("That file exists. Press Enter again to overwrite it.".into())
        } else {
            return Outcome::Chosen(path);
        };
        Outcome::Open
    }

    pub fn draw(&mut self, frame: &mut Frame, area: Rect) {
        let name_height = if self.name.is_some() { 2 } else { 0 };
        let [folder, list, name, foot] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(name_height),
            Constraint::Length(1),
        ])
        .areas(area);
        let shown = if self.folder.as_os_str().is_empty() {
            "Drives".into()
        } else {
            self.folder.display().to_string()
        };
        frame.render_widget(Line::from(shown).bold(), folder);

        let entries = self.entries.iter().map(|entry| match entry {
            Entry::Here => "[ use this folder ]".into(),
            Entry::Up => "..".into(),
            Entry::Folder(name) if name.ends_with(['/', '\\']) => name.clone(),
            Entry::Folder(name) => format!("{name}/"),
            Entry::File(name) => name.clone(),
        });
        let mut widget = List::new(entries);
        if self.in_list {
            widget = widget.highlight_style(FOCUSED);
        }
        frame.render_stateful_widget(widget, list, &mut self.list);
        self.shown = list;

        if let Some(text) = &mut self.name {
            let [_, line] = Layout::vertical([Constraint::Length(1); 2]).areas(name);
            let [label, field] =
                Layout::horizontal([Constraint::Length(11), Constraint::Min(1)]).areas(line);
            frame.render_widget("File name: ", label);
            text.draw(frame, field, !self.in_list);
        }
        let parts: &[(&str, KeyCode)] = match (self.name.is_some(), self.in_list) {
            (true, true) => &[
                ("enter open", KeyCode::Enter),
                ("← up", KeyCode::Left),
                ("tab file name", KeyCode::Tab),
                ("esc cancel", KeyCode::Esc),
            ],
            (true, false) => &[
                ("enter save", KeyCode::Enter),
                ("tab browse folders", KeyCode::Tab),
                ("esc cancel", KeyCode::Esc),
            ],
            (false, _) => &[
                ("enter open or choose", KeyCode::Enter),
                ("← up", KeyCode::Left),
                ("esc cancel", KeyCode::Esc),
            ],
        };
        let plain = |code| Some(KeyEvent::new(code, KeyModifiers::NONE));
        match &self.note {
            // The question about overwriting is also the button that answers it.
            Some(note) => {
                let key = self.overwrite.as_ref().and(plain(KeyCode::Enter));
                let part = (note.as_str().yellow(), key);
                self.hints.draw(frame, foot, [part]);
            }
            None => {
                let parts = parts.iter().map(|(text, code)| (text.dim(), plain(*code)));
                self.hints.draw(frame, foot, parts);
            }
        }
    }
}

/// Above a Windows drive is the list of drives, written as an empty path.
fn parent(folder: &Path) -> Option<PathBuf> {
    match folder.parent() {
        Some(up) => Some(up.into()),
        None if cfg!(windows) && !folder.as_os_str().is_empty() => Some(PathBuf::new()),
        None => None,
    }
}

fn drives() -> impl Iterator<Item = String> {
    ('A'..='Z')
        .map(|letter| format!("{letter}:\\"))
        .filter(|drive| Path::new(drive).exists())
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::KeyModifiers;

    use super::*;

    /// A folder with `apple/`, `Banana/inner/` and `notes.md`, removed when dropped.
    struct Tree(PathBuf);

    impl Tree {
        fn new(test: &str) -> Self {
            let root = std::env::temp_dir().join(format!("cat-{test}-{}", std::process::id()));
            fs::create_dir_all(root.join("apple")).unwrap();
            fs::create_dir_all(root.join("Banana").join("inner")).unwrap();
            fs::write(root.join("notes.md"), "x").unwrap();
            Self(root)
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn press(picker: &mut Picker, codes: &[KeyCode]) -> Outcome {
        codes
            .iter()
            .map(|code| picker.on_key(KeyEvent::new(*code, KeyModifiers::NONE)))
            .last()
            .unwrap()
    }

    #[test]
    fn choosing_a_folder() {
        let tree = Tree::new("choose");
        let mut picker = Picker::folder(&tree.0);
        let names = ["apple", "Banana"].map(|n| Entry::Folder(n.into()));
        assert_eq!(picker.entries[2..], names, "folders only, ignoring case");
        press(&mut picker, &[KeyCode::Char('b'), KeyCode::Enter]);
        assert_eq!(
            press(&mut picker, &[KeyCode::Enter]),
            Outcome::Chosen(tree.0.join("Banana"))
        );
    }

    #[test]
    fn going_up_selects_the_folder_just_left() {
        let tree = Tree::new("up");
        let mut picker = Picker::folder(&tree.0.join("Banana"));
        press(&mut picker, &[KeyCode::Left]);
        assert_eq!(picker.folder, tree.0);
        assert_eq!(picker.list.selected(), Some(3));
    }

    #[test]
    fn a_missing_start_folder_falls_back_to_its_parent() {
        let tree = Tree::new("missing");
        assert_eq!(Picker::folder(&tree.0.join("gone")).folder, tree.0);
    }

    #[test]
    fn saving_asks_before_overwriting() {
        let tree = Tree::new("save");
        let mut picker = Picker::save(&tree.0, "HANDOFF.md");
        assert_eq!(
            press(&mut picker, &[KeyCode::Enter]),
            Outcome::Chosen(tree.0.join("HANDOFF.md"))
        );
        let mut picker = Picker::save(&tree.0, "notes.md");
        assert_eq!(press(&mut picker, &[KeyCode::Enter]), Outcome::Open);
        // Any other key in between asks again.
        press(&mut picker, &[KeyCode::End]);
        assert_eq!(press(&mut picker, &[KeyCode::Enter]), Outcome::Open);
        assert_eq!(
            press(&mut picker, &[KeyCode::Enter]),
            Outcome::Chosen(tree.0.join("notes.md"))
        );
    }

    #[test]
    fn saving_in_another_folder_or_over_a_listed_file() {
        let tree = Tree::new("browse");
        let mut picker = Picker::save(&tree.0, "a.md");
        let into_apple = [
            KeyCode::Tab,
            KeyCode::Char('a'),
            KeyCode::Enter,
            KeyCode::Tab,
            KeyCode::Enter,
        ];
        assert_eq!(
            press(&mut picker, &into_apple),
            Outcome::Chosen(tree.0.join("apple").join("a.md"))
        );
        let mut picker = Picker::save(&tree.0, "a.md");
        press(&mut picker, &[KeyCode::Tab, KeyCode::End, KeyCode::Enter]);
        assert_eq!(picker.name.unwrap().text(), "notes.md");
    }

    #[test]
    fn bad_names_are_refused() {
        let tree = Tree::new("bad");
        for name in ["", "  ", "apple", "nowhere/a.md"] {
            let mut picker = Picker::save(&tree.0, name);
            let outcome = press(&mut picker, &[KeyCode::Enter, KeyCode::Enter]);
            assert_eq!(outcome, Outcome::Open, "{name:?}");
            assert!(picker.note.is_some());
        }
    }

    #[test]
    fn escape_cancels() {
        let mut picker = Picker::folder(&std::env::temp_dir());
        assert_eq!(press(&mut picker, &[KeyCode::Esc]), Outcome::Cancelled);
    }
}
