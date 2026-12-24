//! A small folder and its backup with something of everything, to see what the answers look
//! like. Made in the temporary folder and removed afterwards.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub struct Demo {
    root: PathBuf,
}

impl Demo {
    pub fn new() -> io::Result<Demo> {
        let name = format!("verify-backup-demo-{}", std::process::id());
        let root = std::env::temp_dir().join(name);
        fs::create_dir(&root)?;
        let demo = Demo { root };
        demo.fill()?;
        Ok(demo)
    }

    pub fn original(&self) -> PathBuf {
        self.root.join("Photos")
    }

    pub fn backup(&self) -> PathBuf {
        self.root.join("Backup")
    }

    fn fill(&self) -> io::Result<()> {
        let (a, b) = (self.original(), self.backup());
        for day in 1..=9u8 {
            let name = format!("2026-06/IMG_000{day}.jpg");
            let content = picture(day);
            write(&a.join(&name), &content, 100 - u64::from(day))?;
            write(&b.join(&name), &content, 100 - u64::from(day))?;
        }
        // a block that the drive lost
        let mut lost = picture(4);
        lost[8192..12288].fill(0);
        write(&b.join("2026-06/IMG_0004.jpg"), &lost, 96)?;
        // one that was cut off
        write(&b.join("2026-06/IMG_0007.jpg"), &picture(7)[..9000], 93)?;
        fs::remove_file(b.join("2026-06/IMG_0008.jpg"))?;
        write(&a.join("list.txt"), b"beach, harbour, storm", 1)?;
        write(&b.join("list.txt"), b"beach, harbour", 80)?;
        write(&a.join("2026-12/IMG_0010.jpg"), &picture(10), 1)
    }
}

impl Drop for Demo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Not really a picture, but never zeros.
fn picture(seed: u8) -> Vec<u8> {
    let byte = |i: usize| ((i * 31 + usize::from(seed) * 7) % 251 + 1) as u8;
    (0..20_000).map(byte).collect()
}

fn write(path: &Path, content: &[u8], days_ago: u64) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(path, content)?;
    let time = SystemTime::now() - Duration::from_secs(days_ago * 86_400);
    File::options().write(true).open(path)?.set_modified(time)
}
