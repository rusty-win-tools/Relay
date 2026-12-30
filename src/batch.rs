use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
use windows_sys::Win32::Storage::FileSystem::*;

pub const MAX_FILES: usize = 2048;
pub const MAX_MANIFEST: usize = 2 << 20;
pub const PARTS_DIR: &str = ".relay-resume-v1";
const MAX_TOTAL: u64 = 2 << 40;
const SKIP: u32 = FILE_ATTRIBUTE_REPARSE_POINT
    | FILE_ATTRIBUTE_OFFLINE
    | FILE_ATTRIBUTE_RECALL_ON_OPEN
    | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Item {
    pub parts: Vec<String>,
    pub bytes: u64,
}
impl Item {
    pub fn name(&self) -> String {
        self.parts.join("\\")
    }
    fn relative(&self) -> PathBuf {
        self.parts.iter().collect()
    }
}
#[derive(Clone)]
pub struct Source {
    pub item: Item,
    pub path: PathBuf,
    modified: u64,
}
impl Source {
    pub fn open(&self) -> Result<File> {
        let file = open_regular(&self.path)?;
        let meta = file.metadata()?;
        ensure!(
            meta.len() == self.item.bytes && meta.last_write_time() == self.modified,
            "{} changed. Add it again.",
            self.path.display()
        );
        Ok(file)
    }
}

fn allowed(name: &str) -> bool {
    if name.is_empty()
        || name.ends_with([' ', '.'])
        || name.encode_utf16().count() > 240
        || name.chars().any(|c| {
            c.is_control()
                || "<>:\"/\\|?*".contains(c)
                || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
    {
        return false;
    }
    let base = name
        .split('.')
        .next()
        .unwrap()
        .trim_end()
        .to_ascii_uppercase();
    if matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return false;
    }
    if let Some(rest) = base
        .strip_prefix("COM")
        .or_else(|| base.strip_prefix("LPT"))
    {
        return !(rest.chars().count() == 1 && "0123456789\u{b9}\u{b2}\u{b3}".contains(rest));
    }
    true
}
pub fn validate<'a>(items: impl IntoIterator<Item = &'a Item>) -> Result<(u64, Vec<u8>)> {
    let items: Vec<_> = items.into_iter().collect();
    ensure!(
        (1..=MAX_FILES).contains(&items.len()),
        "Choose 1 to {MAX_FILES} files."
    );
    let mut total = 0u64;
    let mut files = BTreeSet::new();
    let mut parents = BTreeSet::new();
    for item in &items {
        ensure!(
            (1..=32).contains(&item.parts.len()) && item.parts.iter().all(|part| allowed(part)),
            "Unsupported or unsafe Windows file name."
        );
        let name = item.name().to_lowercase();
        ensure!(
            name.encode_utf16().count() <= 768,
            "Relative path too long."
        );
        ensure!(
            !parents.contains(&name) && files.insert(name.clone()),
            "Conflicting name: {name}"
        );
        for (i, _) in name.match_indices('\\') {
            let parent = &name[..i];
            ensure!(
                !files.contains(parent),
                "A file conflicts with a folder: {parent}"
            );
            parents.insert(parent.to_owned());
        }
        total = total
            .checked_add(item.bytes)
            .context("Invalid transfer size")?;
        ensure!(total <= MAX_TOTAL, "The transfer limit is 2 TiB.");
    }
    let manifest = serde_json::to_vec(&items)?;
    ensure!(
        manifest.len() <= MAX_MANIFEST,
        "The file list is too large."
    );
    Ok((total, manifest))
}

pub fn check_path(path: &Path) -> Result<()> {
    ensure!(path.is_absolute(), "Choose an absolute path.");
    for part in path.ancestors() {
        ensure!(
            fs::symlink_metadata(part)?.file_attributes() & SKIP == 0,
            "Links and cloud placeholders are not transferred: {}",
            part.display()
        );
    }
    Ok(())
}
pub fn open_regular(path: &Path) -> Result<File> {
    check_path(path)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_SEQUENTIAL_SCAN)
        .share_mode(FILE_SHARE_READ)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.file_attributes() & SKIP == 0,
        "Expected an ordinary local file: {}",
        path.display()
    );
    Ok(file)
}
fn part(value: &OsStr) -> Result<String> {
    let name = value
        .to_str()
        .context("The file name is not valid Unicode.")?;
    ensure!(allowed(name), "Unsupported Windows file name: {name}");
    Ok(name.to_owned())
}
pub fn collect(
    paths: Vec<PathBuf>,
    queued: &[Source],
    cancel: &AtomicBool,
) -> Result<(Vec<Source>, u64)> {
    let mut result = Vec::new();
    let mut pending = Vec::new();
    ensure!(paths.len() <= MAX_FILES, "Choose up to {MAX_FILES} files.");
    for path in paths {
        ensure!(!cancel.load(Ordering::Relaxed), "Cancelled.");
        check_path(&path)?;
        ensure!(
            !path.ancestors().any(|p| p
                .file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case(PARTS_DIR))
                && p.is_dir()),
            "Relay's private resume folder cannot be sent."
        );
        let name = part(
            path.file_name()
                .context("Select files or folders, not a drive root.")?,
        )?;
        pending.push((path, vec![name]));
    }
    let mut visits = 0;
    while let Some((path, parts)) = pending.pop() {
        ensure!(!cancel.load(Ordering::Relaxed), "Cancelled.");
        let meta = fs::symlink_metadata(&path)?;
        ensure!(
            meta.file_attributes() & SKIP == 0,
            "Links and online-only files are not sent: {}",
            path.display()
        );
        if meta.is_dir() {
            ensure!(parts.len() < 32, "Folder nesting exceeds 32 levels.");
            for entry in fs::read_dir(&path)? {
                ensure!(!cancel.load(Ordering::Relaxed), "Cancelled.");
                visits += 1;
                ensure!(visits <= 8192, "Select a smaller folder.");
                let entry = entry?;
                if entry.file_name().eq_ignore_ascii_case(PARTS_DIR) && entry.file_type()?.is_dir()
                {
                    continue;
                }
                let mut names = parts.clone();
                names.push(part(&entry.file_name())?);
                pending.push((entry.path(), names));
            }
        } else {
            ensure!(
                meta.is_file() && queued.len() + result.len() < MAX_FILES,
                "Only regular files are supported, up to {MAX_FILES} per transfer."
            );
            let item = Item {
                parts,
                bytes: meta.len(),
            };
            result.push(Source {
                item,
                path,
                modified: meta.last_write_time(),
            });
        }
    }
    result.sort_unstable_by(|a, b| a.item.parts.cmp(&b.item.parts));
    ensure!(!result.is_empty(), "Choose a file or a non-empty folder.");
    let (total, _) = validate(queued.iter().chain(&result).map(|file| &file.item))?;
    Ok((result, total))
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}
pub fn space(dest: &Path, total: u64) -> Result<()> {
    check_path(dest)?;
    ensure!(dest.is_dir(), "Choose an existing destination folder.");
    let mut free = 0;
    if unsafe {
        GetDiskFreeSpaceExW(
            wide(dest).as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    ensure!(free >= total, "Insufficient free space in the destination.");
    Ok(())
}
pub struct Staging(tempfile::TempDir);
impl Staging {
    pub fn new(dest: &Path) -> Result<Self> {
        Ok(Self(
            tempfile::Builder::new()
                .prefix(".relay-")
                .rand_bytes(12)
                .tempdir_in(dest)?,
        ))
    }
    pub fn file(&self, item: &Item) -> Result<File> {
        let path = self.0.path().join(item.relative());
        let parent = path.parent().context("Missing parent")?;
        fs::create_dir_all(parent)?;
        check_path(parent)?;
        Ok(OpenOptions::new()
            .create_new(true)
            .write(true)
            .share_mode(0)
            .open(path)?)
    }
    pub fn publish(self) -> Result<PathBuf> {
        let path = self.0.path();
        let name = path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .replace(".relay-", "Relay-");
        let dest = path.with_file_name(name);
        // Same-volume publication: MoveFileW never replaces an existing file or directory.
        if unsafe { MoveFileW(wide(path).as_ptr(), wide(&dest).as_ptr()) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let _ = self.0.keep();
        Ok(dest)
    }
}

#[cfg(test)]
pub fn fixture() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix(".relay-test-")
        .tempdir_in(std::env::current_dir().unwrap())
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn item(parts: &[&str]) -> Item {
        Item {
            parts: parts.iter().map(|s| s.to_string()).collect(),
            bytes: 32,
        }
    }
    #[test]
    fn refuses_ambiguous_and_nonportable_targets() {
        for name in [
            ".",
            "..",
            "a:b",
            r"dir\name",
            "/foo",
            "Nul.txt",
            "Aux .exe",
            "LPT1",
            "com\u{b9}.txt",
            "item.",
            "bad\u{202e}name",
            "",
        ] {
            assert!(validate(&[item(&[name])]).is_err(), "{name}");
        }
        assert!(validate(&[item(&["A"]), item(&["a"])]).is_err());
        assert!(validate(&[item(&["a", "b"]), item(&["a"])]).is_err());
        assert!(validate(&[item(&["a"]), item(&["a", "b"])]).is_err());
        let files = [item(&["a", "image.png"]), item(&["b", "image.png"])];
        let (total, manifest) = validate(&files).unwrap();
        assert_eq!(total, 64);
        assert_eq!(
            serde_json::from_slice::<Vec<Item>>(&manifest).unwrap(),
            files
        );
    }
    #[test]
    fn extending_the_queue_checks_conflicts_against_previous_batches() {
        let root = fixture();
        let a = root.path().join("a.txt");
        let b = root.path().join("b.txt");
        fs::write(&a, b"one").unwrap();
        fs::write(&b, b"two").unwrap();
        let cancel = AtomicBool::new(false);
        let (queued, _) = collect(vec![a.clone()], &[], &cancel).unwrap();
        assert!(collect(vec![a], &queued, &cancel).is_err());
        let (added, total) = collect(vec![b], &queued, &cancel).unwrap();
        assert_eq!((added.len(), total), (1, 6));
    }
}
