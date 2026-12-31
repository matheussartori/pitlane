//! The image files a text cites by their path: an agent says where its picture is and has no way
//! to show it, so Pitlane finds the file and shows it.

use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

/// The largest file shown.
pub const PICTURE_MAX: u64 = 20 * 1024 * 1024;
const EXTS: [&str; 5] = [".png", ".jpg", ".jpeg", ".gif", ".webp"];
/// At most this many paths are looked up in one text.
const CITED_MAX: usize = 200;

/// The image paths `text` names, in order and once each, with relative ones under `cwd`.
/// Nothing is read: the files may not exist.
pub fn cited(text: &str, cwd: &Path, home: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for line in text.lines() {
        let low = line.to_ascii_lowercase();
        let mut ends: Vec<usize> = EXTS.iter().flat_map(|x| low.match_indices(x).map(|(i, _)| i + x.len())).collect();
        ends.sort_unstable();
        for end in ends {
            // `.pngx`, `.png/…` and `.png.bak` are something else; a full stop after it is not.
            let mut after = line[end..].chars();
            let next = after.next();
            if next.is_some_and(|c| c.is_alphanumeric() || matches!(c, '/' | '_' | '-'))
                || (next == Some('.') && after.next().is_some_and(char::is_alphanumeric))
            {
                continue;
            }
            for path in starts(&line[..end]).into_iter().filter_map(|p| place(p, cwd, home)) {
                if out.len() < CITED_MAX && !out.contains(&path) {
                    out.push(path);
                }
            }
        }
    }
    out
}

/// Where a path that ends here may start: after an open quote or bracket (it may have spaces
/// then), and after the last space.
fn starts(head: &str) -> Vec<&str> {
    let mut out = Vec::new();
    if let Some((i, c)) = head.char_indices().rev().find(|(_, c)| matches!(c, '`' | '"' | '\'' | '(' | '<')) {
        out.push(&head[i + c.len_utf8()..]);
    }
    let word = head.rsplit(|c: char| c.is_whitespace() || matches!(c, '`' | '"' | '\'' | '(' | '<')).next().unwrap_or(head);
    let word = word.trim_start_matches(['[', '*', '=']);
    if !out.contains(&word) {
        out.push(word);
    }
    out
}

fn place(path: &str, cwd: &Path, home: &Path) -> Option<PathBuf> {
    let path = path.trim().strip_prefix("file://").unwrap_or(path.trim());
    if path.is_empty() || path.contains("://") || path.starts_with("data:") {
        return None;
    }
    let full = match path.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => cwd.join(path),
    };
    // `a/../b.png` and `./b.png` are the same file as `b.png`.
    let mut flat = PathBuf::new();
    for c in full.components() {
        match c {
            Component::ParentDir => drop(flat.pop()),
            Component::CurDir => {}
            c => flat.push(c),
        }
    }
    flat.extension().is_some().then_some(flat)
}

/// When the image was written, if it is a file that can be shown and is not older than `since`:
/// a picture just made, not every icon of the project the text happens to name.
pub fn fresh(path: &Path, since: SystemTime) -> Option<SystemTime> {
    let m = std::fs::metadata(path).ok()?;
    let at = m.modified().ok()?;
    (m.is_file() && m.len() > 0 && m.len() <= PICTURE_MAX && at >= since).then_some(at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn names(text: &str) -> Vec<String> {
        cited(text, Path::new("/w"), Path::new("/home/me")).iter().map(|p| p.display().to_string()).collect()
    }

    #[test]
    fn finds_the_images_a_text_names() {
        assert_eq!(names("Saved to /tmp/a.png and ./out/b.JPG."), ["/tmp/a.png", "/w/out/b.JPG"]);
        assert_eq!(names("![the board](shots/board.webp)"), ["/w/shots/board.webp"]);
        assert_eq!(names("see `~/x/y.gif`, file:///tmp/z.jpeg"), ["/home/me/x/y.gif", "/tmp/z.jpeg"]);
        assert_eq!(names("a/../b.png b.png"), ["/w/b.png"]);
        assert!(names("\"/tmp/my shot.png\"").contains(&"/tmp/my shot.png".to_owned()));
        assert!(names("https://x.dev/a.png a.pngx a.png.bak .png data:image/a.png").is_empty());
        assert_eq!(names("\u{2502} ação/ó.png \u{2502}"), ["/w/ação/ó.png"]);
    }

    #[test]
    fn only_new_files_that_can_be_shown() {
        let dir = std::env::temp_dir().join(format!("pictures-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, empty) = (dir.join("a.png"), dir.join("empty.png"));
        std::fs::write(&a, b"x").unwrap();
        std::fs::write(&empty, b"").unwrap();
        let hour = Duration::from_secs(3600);
        assert!(fresh(&a, SystemTime::now() - hour).is_some());
        assert!(fresh(&a, SystemTime::now() + hour).is_none());
        assert!(fresh(&empty, SystemTime::UNIX_EPOCH).is_none());
        assert!(fresh(&dir, SystemTime::UNIX_EPOCH).is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
