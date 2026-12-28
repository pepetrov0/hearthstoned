//! Linux takes a program's icon from a launcher entry, so the app writes its own.

use std::path::{Path, PathBuf};
use std::{env, fs, io};

use crate::realm;

const ICON: &str = include_str!("../assets/logo.svg");

/// Registers the app if it is in a game folder, so a build run elsewhere leaves no entry.
pub fn register() {
    let data = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env::home_dir().map(|home| home.join(".local/share")));
    if let (Some(data), Ok(exe)) = (data, env::current_exe()) {
        // Without the entry only the icon is missing, so failing is not worth a message.
        let _ = write(&exe, &data);
    }
}

fn write(exe: &Path, data: &Path) -> io::Result<()> {
    let has_game = exe.parent().is_some_and(realm::has_game);
    // Characters that would need escaping in the Exec line.
    let Some(exe) = exe
        .to_str()
        .filter(|p| has_game && !p.contains(|c: char| c.is_control() || "\"`$\\%".contains(c)))
    else {
        return Ok(());
    };
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName=Hearthstoned\n\
         Comment=Pick a World of Warcraft realm\nExec=\"{exe}\"\nIcon=hearthstoned\n\
         Categories=Game;\nStartupWMClass=hearthstoned\n"
    );
    update(
        &data.join("icons/hicolor/scalable/apps/hearthstoned.svg"),
        ICON,
    )?;
    update(&data.join("applications/hearthstoned.desktop"), &entry)
}

/// Writes only on a change, so the desktop does not reload on every start.
fn update(file: &Path, text: &str) -> io::Result<()> {
    if fs::read_to_string(file).is_ok_and(|old| old == text) {
        return Ok(());
    }
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(file, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registers_only_from_a_game_folder() {
        let dir = crate::test_dir("launcher");
        let exe = dir.join("hearthstoned");
        let data = dir.join("data");
        let entry = data.join("applications/hearthstoned.desktop");

        write(&exe, &data).unwrap();
        assert!(!entry.exists());

        fs::write(dir.join("WoW.exe"), "").unwrap();
        write(&dir.join("a$b"), &data).unwrap();
        assert!(!entry.exists());

        write(&exe, &data).unwrap();
        let text = fs::read_to_string(&entry).unwrap();
        assert!(text.contains(&format!("Exec=\"{}\"\n", exe.display())));
        fs::remove_dir_all(&dir).unwrap();
    }
}
