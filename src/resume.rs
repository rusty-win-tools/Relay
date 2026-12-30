use crate::batch::{self, Item, PARTS_DIR};
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256, digest::Output};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

pub type Hash = Output<Sha256>;
const MAGIC: &[u8; 8] = b"RLYpart1";
const SLOTS: u8 = 4;
const OWNER: &str = "relay.version";
const VERSION: &[u8] = b"Relay resume data v1\n";

pub struct Cache {
    root: PathBuf,
    owner: File,
    files: Vec<Parts>,
}

struct Block {
    hash: Hash,
    slot: u8,
    len: u64,
    modified: u64,
}

pub struct Parts {
    dir: PathBuf,
    used: Vec<Block>,
}

fn directory(parent: &Path, name: &str) -> Result<(PathBuf, bool)> {
    batch::check_path(parent)?;
    let path = parent.join(name);
    let created = match fs::create_dir(&path) {
        Ok(()) => true,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => false,
        Err(e) => return Err(e.into()),
    };
    batch::check_path(&path)?;
    ensure!(
        path.is_dir(),
        "Resume folder conflicts with an existing file."
    );
    Ok((path, created))
}

fn owner(root: &Path) -> Result<File> {
    let mut marker = batch::open_regular(&root.join(OWNER))?;
    marker.try_lock().context("Resume folder already in use")?;
    let mut version = [0; VERSION.len()];
    ensure!(
        marker.metadata()?.len() == VERSION.len() as u64
            && marker.read_exact(&mut version).is_ok()
            && version == VERSION,
        "Unrecognized resume folder."
    );
    Ok(marker)
}

impl Cache {
    pub fn open(dest: &Path) -> Result<Self> {
        let (root, created) = directory(dest, PARTS_DIR)?;
        if created {
            let mut marker = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(root.join(OWNER))?;
            marker.write_all(VERSION)?;
            marker.sync_all()?;
        }
        Ok(Self {
            owner: owner(&root)?,
            root,
            files: Vec::new(),
        })
    }

    pub fn file(&mut self, item: &Item) -> Result<&mut Parts> {
        let key = Sha256::digest(serde_json::to_vec(item)?);
        self.files.push(Parts {
            dir: directory(&self.root, &format!("{key:x}"))?.0,
            used: Vec::new(),
        });
        Ok(self.files.last_mut().unwrap())
    }

    pub fn retire(self, cancel: &AtomicBool) -> bool {
        let mut clean = true;
        for parts in self.files {
            clean &= parts.retire(cancel);
        }
        if clean
            && batch::check_path(&self.root).is_ok()
            && fs::read_dir(&self.root).is_ok_and(|mut entries| {
                entries.all(|e| e.is_ok_and(|entry| entry.file_name() == OWNER))
            })
        {
            drop(self.owner);
            if fs::remove_file(self.root.join(OWNER)).is_ok() {
                let _ = fs::remove_dir(self.root);
            }
        }
        clean
    }
}

impl Parts {
    fn path(&self, index: usize, hash: &Hash, slot: u8) -> PathBuf {
        self.dir.join(format!("{index:x}-{hash:x}-{slot}.part"))
    }

    // The file name is only a lookup hint. Never acknowledge local bytes without
    // checking the entire block against this connection's approved source.
    pub fn restore(&mut self, hash: Hash, bytes: &mut [u8]) -> bool {
        for slot in 0..SLOTS {
            let path = self.path(self.used.len(), &hash, slot);
            let Ok(mut file) = batch::open_regular(&path) else {
                continue;
            };
            let Ok(meta) = file.metadata() else {
                continue;
            };
            let mut magic = [0; MAGIC.len()];
            if meta.len() == (MAGIC.len() + bytes.len()) as u64
                && file.read_exact(&mut magic).is_ok()
                && &magic == MAGIC
                && file.read_exact(bytes).is_ok()
                && Sha256::digest(&*bytes) == hash
            {
                self.used.push(Block {
                    hash,
                    slot,
                    len: meta.len(),
                    modified: meta.last_write_time(),
                });
                return true;
            }
        }
        false
    }

    pub fn save(&mut self, hash: Hash, bytes: &[u8]) -> Result<()> {
        ensure!(
            Sha256::digest(bytes) == hash,
            "Resume block verification failed."
        );
        batch::check_path(&self.dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(&self.dir)?;
        tmp.write_all(MAGIC)?;
        tmp.write_all(bytes)?;
        tmp.as_file().sync_all()?;
        // Corrupt or occupied slots are never truncated or replaced.
        for slot in 0..SLOTS {
            let path = self.path(self.used.len(), &hash, slot);
            if fs::symlink_metadata(&path).is_ok() {
                continue;
            }
            match tmp.persist_noclobber(&path) {
                Ok(file) => {
                    drop(file);
                    let meta = fs::symlink_metadata(&path)?;
                    self.used.push(Block {
                        hash,
                        slot,
                        len: meta.len(),
                        modified: meta.last_write_time(),
                    });
                    return Ok(());
                }
                Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => tmp = e.file,
                Err(e) => return Err(e.error.into()),
            }
        }
        bail!("Conflicting resume files. Choose another destination or turn off resume.")
    }

    // Only retire blocks consumed by the published offer, not unrelated or
    // changed entries. Failure here must not invalidate a verified receipt.
    fn retire(self, cancel: &AtomicBool) -> bool {
        let mut clean = true;
        for (index, block) in self.used.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return false;
            }
            let path = self.path(index, &block.hash, block.slot);
            if batch::check_path(&path).is_err()
                || !fs::symlink_metadata(&path).is_ok_and(|meta| {
                    meta.is_file()
                        && meta.len() == block.len
                        && meta.last_write_time() == block.modified
                })
                || fs::remove_file(&path).is_err()
            {
                clean = false;
            }
        }
        if batch::check_path(&self.dir).is_ok() {
            let _ = fs::remove_dir(&self.dir);
        }
        clean
    }
}

pub fn folder(dest: &Path) -> Result<PathBuf> {
    let path = dest.join(PARTS_DIR);
    owner(&path).context("No accessible resume folder in this destination.")?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserved_folder_must_belong_to_relay_and_not_be_in_use() {
        let dest = batch::fixture();
        let cache = Cache::open(dest.path()).unwrap();
        let marker = cache.root.join(OWNER);
        assert!(Cache::open(dest.path()).is_err());
        drop(cache);
        assert!(Cache::open(dest.path()).is_ok());
        fs::write(&marker, b"not Relay").unwrap();
        assert!(Cache::open(dest.path()).is_err());
        assert_eq!(fs::read(marker).unwrap(), b"not Relay");
    }

    #[test]
    fn mismatched_payload_is_not_saved_and_changes_during_transfer_survive_cleanup() {
        let dest = batch::fixture();
        let mut cache = Cache::open(dest.path()).unwrap();
        let parts = cache
            .file(&Item {
                parts: vec!["file".into()],
                bytes: 4,
            })
            .unwrap();
        let hash = Sha256::digest(b"data");
        assert!(parts.save(hash, b"oops").is_err());
        assert!(fs::read_dir(&parts.dir).unwrap().next().is_none());
        parts.save(hash, b"data").unwrap();
        let path = parts.path(0, &hash, 0);
        fs::write(&path, b"changed").unwrap();
        assert!(!cache.retire(&AtomicBool::new(false)));
        assert_eq!(fs::read(path).unwrap(), b"changed");
    }
}
