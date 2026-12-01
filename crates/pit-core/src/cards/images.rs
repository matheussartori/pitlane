//! Images attached to a card, in its own folder beside the board.

use super::*;

/// Where a card's images live, beside the cards (not in the repository).
pub fn images_dir(repo: &Repo, id: u32) -> PathBuf {
    repo.board.join("images").join(id.to_string())
}

/// The media type of an image file Pitlane accepts, from its name.
pub fn image_type(name: &str) -> Option<&'static str> {
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => return None,
    })
}

/// The largest image a card takes; the Claude API refuses bigger ones.
pub const IMAGE_MAX: usize = 5 * 1024 * 1024;

/// Attaches an image to the card under a fresh name built from `name`; returns the card.
pub fn attach(repo: &Repo, id: u32, name: &str, bytes: &[u8]) -> Result<Card> {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    if image_type(name).is_none() {
        bail!("{name} is not a PNG, JPEG, GIF or WebP image");
    }
    if bytes.len() > IMAGE_MAX {
        bail!("{name} is over 5 MB");
    }
    let _lock = Lock::take(repo)?;
    let mut card = get(repo, id)?;
    let stem = slug(name.rsplit_once('.').map(|(s, _)| s).unwrap_or(name));
    let stem = if stem.is_empty() { "image".to_owned() } else { stem };
    let n = (1..).find(|n| !card.images.iter().any(|i| i.starts_with(&format!("{n}-")))).unwrap_or(1);
    let file = format!("{n}-{stem}.{ext}");
    let dir = images_dir(repo, id);
    fs::create_dir_all(&dir).with_context(|| format!("could not create {}", dir.display()))?;
    fs::write(dir.join(&file), bytes).with_context(|| format!("could not write {file}"))?;
    card.images.push(file);
    card.updated = timestamp(now_secs());
    write(&card)?;
    Ok(card)
}

/// Takes an image off the card and deletes its file.
pub fn detach(repo: &Repo, id: u32, file: &str) -> Result<Card> {
    if !crate::is_plain_name(file) {
        bail!("bad image name {file}");
    }
    let _lock = Lock::take(repo)?;
    let mut card = get(repo, id)?;
    let before = card.images.len();
    card.images.retain(|i| i != file);
    if card.images.len() == before {
        bail!("card #{id} has no image {file}");
    }
    let _ = fs::remove_file(images_dir(repo, id).join(file));
    card.updated = timestamp(now_secs());
    write(&card)?;
    Ok(card)
}

/// Where the images of a card's notes live.
pub fn note_images_dir(repo: &Repo, id: u32) -> PathBuf {
    images_dir(repo, id).join("notes")
}

/// Writes a note's images under fresh names built from theirs; returns the names. All or none:
/// a file that is not an image, or is too big, refuses the note.
pub(super) fn keep_note_images(repo: &Repo, id: u32, images: &[(String, Vec<u8>)]) -> Result<Vec<String>> {
    for (name, bytes) in images {
        if image_type(name).is_none() {
            bail!("{name} is not a PNG, JPEG, GIF or WebP image");
        }
        if bytes.len() > IMAGE_MAX {
            bail!("{name} is over 5 MB");
        }
    }
    if images.is_empty() {
        return Ok(Vec::new());
    }
    let dir = note_images_dir(repo, id);
    fs::create_dir_all(&dir).with_context(|| format!("could not create {}", dir.display()))?;
    let mut kept = Vec::new();
    for (name, bytes) in images {
        let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
        let stem = slug(name.rsplit_once('.').map(|(s, _)| s).unwrap_or(name));
        let stem = if stem.is_empty() { "image".to_owned() } else { stem };
        let n = (1..).find(|n| fs::read_dir(&dir).map_or(true, |d| !d.flatten().any(|e| e.file_name().to_string_lossy().starts_with(&format!("{n}-"))))).unwrap_or(1);
        let file = format!("{n}-{stem}.{ext}");
        fs::write(dir.join(&file), bytes).with_context(|| format!("could not write {file}"))?;
        kept.push(file);
    }
    Ok(kept)
}

/// The images that go to Claude with the card, in order: the card's own, then its notes'. Each
/// as (where it lives, its name as the briefing lists it).
pub fn context_images(repo: &Repo, card: &Card) -> Vec<(PathBuf, String)> {
    let own = images_dir(repo, card.id);
    let notes = note_images_dir(repo, card.id);
    let mut out: Vec<(PathBuf, String)> = card.images.iter().filter(|f| crate::is_plain_name(f)).map(|f| (own.join(f), f.clone())).collect();
    for n in &card.notes {
        out.extend(n.images.iter().filter(|f| crate::is_plain_name(f)).map(|f| (notes.join(f), format!("notes/{f}"))));
    }
    out
}

/// The card's images that are still on disk, its notes' after its own: (media type, bytes).
pub fn image_bytes(repo: &Repo, card: &Card) -> Vec<(&'static str, Vec<u8>)> {
    context_images(repo, card)
        .into_iter()
        .filter_map(|(p, name)| Some((image_type(&name)?, fs::read(p).ok()?)))
        .collect()
}

/// Where a card's questions keep the images they show (renders, screenshots to choose between):
/// copied from where the agent made them, so they outlive its worktree.
pub fn question_images_dir(repo: &Repo, id: u32) -> PathBuf {
    images_dir(repo, id).join("questions")
}

/// The most images one question shows, and the largest one it copies.
const QUESTION_IMAGES: usize = 8;
const QUESTION_IMAGE_MAX: u64 = 25 * 1024 * 1024;

/// The image files a question points at: the paths its asker gave, else the ones its text names.
/// In the text, an absolute path (or `~/…`) to an image counts, and so does a bare image name
/// after one, read in that path's folder ("a.webp and b.webp in the same folder").
pub(super) fn question_image_paths(given: &[String], text: &[&str]) -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let expand = |p: &str| -> Option<PathBuf> {
        match p.strip_prefix("~/") {
            Some(rest) => Some(home.as_ref()?.join(rest)),
            None => Path::new(p).is_absolute().then(|| PathBuf::from(p)),
        }
    };
    let is_image = |p: &Path| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| image_type(n).is_some()) && p.is_file();
    let mut out: Vec<PathBuf> = Vec::new();
    let push = |p: PathBuf, out: &mut Vec<PathBuf>| {
        if out.len() < QUESTION_IMAGES && !out.contains(&p) && is_image(&p) {
            out.push(p);
        }
    };
    for g in given {
        if let Some(p) = expand(g.trim()) {
            push(p, &mut out);
        }
    }
    if !given.is_empty() {
        return out;
    }
    let mut folder: Option<PathBuf> = None;
    for word in text.iter().flat_map(|t| t.split_whitespace()) {
        let w = word.trim_matches(|c: char| "`'\"()[]{}<>,;:!?*.".contains(c));
        if w.is_empty() {
            continue;
        }
        if let Some(p) = expand(w) {
            if image_type(w).is_some() {
                folder = p.parent().map(Path::to_path_buf);
                push(p, &mut out);
            } else if p.is_dir() {
                folder = Some(p);
            }
        } else if !w.contains('/')
            && image_type(w).is_some()
            && let Some(dir) = &folder
        {
            push(dir.join(w), &mut out);
        }
    }
    out
}

/// Copies a question's images into the card's folder as `<question>-<n>-<name>`; returns the
/// file names. An image that cannot be read is left out: the question still goes up.
pub(super) fn keep_question_images(repo: &Repo, id: u32, question: u32, paths: &[PathBuf]) -> Vec<String> {
    if paths.is_empty() {
        return Vec::new();
    }
    let dir = question_images_dir(repo, id);
    if fs::create_dir_all(&dir).is_err() {
        return Vec::new();
    }
    let mut kept = Vec::new();
    for p in paths {
        if fs::metadata(p).map_or(true, |m| m.len() > QUESTION_IMAGE_MAX) {
            continue;
        }
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else { continue };
        let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
        let stem = slug(name.rsplit_once('.').map(|(s, _)| s).unwrap_or(name));
        let file = format!("{question}-{}-{}.{ext}", kept.len() + 1, if stem.is_empty() { "image" } else { &stem });
        if fs::copy(p, dir.join(&file)).is_ok() {
            kept.push(file);
        }
    }
    kept
}
