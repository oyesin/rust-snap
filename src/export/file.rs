//! 只处理本次保存框返回的路径。打开父目录后，临时文件和目标都相对于同一个目录描述符操作。
use std::{ffi::OsStr, fs::File, io, path::Path};

use rustix::{
    fs::{
        AtFlags, FileType, Mode, OFlags, RenameFlags, Stat, fstat, openat, renameat_with, stat,
        statat, unlinkat,
    },
    io::Errno,
};

use super::SaveResult;

fn changed() -> io::Error {
    io::Error::other("保存目标已变化，请重新选择文件")
}

#[derive(PartialEq, Eq)]
struct Version {
    id: (i32, u64),
    length: i64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl From<Stat> for Version {
    fn from(s: Stat) -> Self {
        Self {
            id: (s.st_dev, s.st_ino),
            length: s.st_size,
            modified: (s.st_mtime, s.st_mtime_nsec),
            changed: (s.st_ctime, s.st_ctime_nsec),
        }
    }
}

impl Version {
    fn read(dir: &File, name: &OsStr) -> io::Result<Option<Self>> {
        match statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(s) if FileType::from_raw_mode(s.st_mode) == FileType::RegularFile => {
                Ok(Some(s.into()))
            }
            Ok(_) => Err(io::Error::other("只能保存到普通文件，请另选文件名")),
            Err(Errno::NOENT) => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    // 交换文件名本身可能改变 ctime。
    fn matches_after_swap(&self, dir: &File, name: &OsStr) -> bool {
        matches!(Self::read(dir, name), Ok(Some(v)) if
            v.id == self.id && v.length == self.length && v.modified == self.modified)
    }
}

struct Staged<'a> {
    dir: &'a File,
    name: String,
    file: File,
}

impl Drop for Staged<'_> {
    fn drop(&mut self) {
        // 写入失败或回滚后只清理自己创建的文件，不能误删交换出的其他版本。
        if let Ok(Some(current)) = Version::read(self.dir, self.name.as_ref())
            && let Ok(ours) = fstat(&self.file)
            && current.id == (ours.st_dev, ours.st_ino)
        {
            let _ = unlinkat(self.dir, &self.name, AtFlags::empty());
        }
    }
}

impl<'a> Staged<'a> {
    fn create(dir: &'a File) -> io::Result<Self> {
        let nonce = getrandom::u64().map_err(io::Error::other)?;
        let name = format!(".rustsnap-{nonce:016x}.tmp");
        let file = openat(
            dir,
            &name,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )?
        .into();
        Ok(Self { dir, name, file })
    }

    fn commit(&self, target: &OsStr, original: Option<Version>) -> io::Result<()> {
        let dir = self.dir;
        let temp: &OsStr = self.name.as_ref();
        let staged = Version::from(fstat(&self.file)?);
        if Version::read(dir, temp)?.as_ref() != Some(&staged)
            || Version::read(dir, target)? != original
        {
            return Err(changed());
        }
        let Some(old) = original else {
            // 即使有文件在最后一次检查之后出现，也不能覆盖。
            renameat_with(dir, temp, dir, target, RenameFlags::NOREPLACE)?;
            return Ok(());
        };

        self.swap_checked(target, &old, &staged)
    }

    fn swap_checked(&self, target: &OsStr, old: &Version, staged: &Version) -> io::Result<()> {
        // macOS RENAME_SWAP 原子交换，保留被换出的文件以核对最后一次检查与交换之间的竞争。
        let dir = self.dir;
        let temp: &OsStr = self.name.as_ref();
        let swap = || renameat_with(dir, temp, dir, target, RenameFlags::EXCHANGE);
        swap()?;
        if old.matches_after_swap(dir, temp) {
            if let Err(err) = unlinkat(dir, temp, AtFlags::empty()) {
                eprintln!("RustSnap：已保存，但无法清理旧文件 {}：{err}", self.name);
            }
            return Ok(());
        }
        if staged.matches_after_swap(dir, target) && swap().is_ok() {
            return Err(changed());
        }
        Err(io::Error::other(format!(
            "目标再次变化，无法安全回滚，请检查同目录下的 {}",
            self.name
        )))
    }
}

pub(super) fn save(
    selected: Option<&Path>,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<SaveResult> {
    let Some(path) = selected else {
        return Ok(SaveResult::Cancelled);
    };
    let parent = path.parent().ok_or_else(changed)?;
    let name = path.file_name().ok_or_else(changed)?;
    let dir = File::open(parent)?;
    let original = Version::read(&dir, name)?;
    let mut staged = Staged::create(&dir)?;
    write(&mut staged.file)?;
    staged.file.sync_all()?;
    if Version::from(stat(parent)?).id != Version::from(fstat(&dir)?).id {
        return Err(changed());
    }
    staged.commit(name, original)?;
    Ok(SaveResult::Saved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Write, os::unix::fs::symlink};
    use tempfile::tempdir;

    #[test]
    fn cancel_never_calls_writer_or_touches_files() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("existing.png");
        fs::write(&path, b"old").unwrap();
        assert_eq!(
            save(None, |_| panic!("cancelled")).unwrap(),
            SaveResult::Cancelled
        );
        assert_eq!(fs::read(path).unwrap(), b"old");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn confirmed_save_creates_then_replaces_only_the_selected_name() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("截图 04.png");
        let other = dir.path().join("other.png");
        assert_eq!(
            save(Some(&path), |f| f.write_all(b"old")).unwrap(),
            SaveResult::Saved
        );
        fs::hard_link(&path, &other).unwrap();
        let result = save(Some(&path), |f| {
            f.write_all(b"new")?;
            assert_eq!(fs::read(&path)?, b"old");
            f.write_all(b" data")
        });
        assert_eq!(result.unwrap(), SaveResult::Saved);
        assert_eq!(fs::read(path).unwrap(), b"new data");
        assert_eq!(fs::read(other).unwrap(), b"old");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn partial_write_failure_preserves_old_file_and_leaves_no_new_file() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("existing.png");
        fs::write(&path, b"old").unwrap();
        for target in [&path, &dir.path().join("new.png")] {
            let err = save(Some(target), |f| {
                f.write_all(b"partial")?;
                Err(io::ErrorKind::StorageFull.into())
            })
            .unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::StorageFull);
        }
        assert_eq!(fs::read(path).unwrap(), b"old");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn new_target_cannot_clobber_a_late_arrival() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("new.png");
        let result = save(Some(&path), |f| {
            f.write_all(b"mine")?;
            fs::write(&path, b"other")
        });
        assert!(result.is_err());
        assert_eq!(fs::read(path).unwrap(), b"other");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn edited_replaced_or_removed_target_requires_a_new_confirmation() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("existing.png");
        fs::write(&path, b"old").unwrap();
        let result = save(Some(&path), |f| {
            f.write_all(b"mine")?;
            fs::write(&path, b"edited")
        });
        assert!(result.is_err());
        assert_eq!(fs::read(&path).unwrap(), b"edited");

        let other = dir.path().join("other.png");
        fs::write(&other, b"second").unwrap();
        let result = save(Some(&path), |f| {
            f.write_all(b"mine")?;
            fs::rename(&other, &path)
        });
        assert!(result.is_err());
        assert_eq!(fs::read(&path).unwrap(), b"second");

        let result = save(Some(&path), |f| {
            f.write_all(b"mine")?;
            fs::remove_file(&path)
        });
        assert!(result.is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn race_between_last_check_and_swap_restores_the_other_version() {
        let folder = tempdir().unwrap();
        let path = folder.path().join("existing.png");
        let name = path.file_name().unwrap();
        fs::write(&path, b"old").unwrap();
        let dir = File::open(folder.path()).unwrap();
        let mut staged = Staged::create(&dir).unwrap();
        staged.file.write_all(b"mine").unwrap();
        let new = Version::from(fstat(&staged.file).unwrap());
        let old = Version::read(&dir, name).unwrap().unwrap();

        // 在目标核对与原子交换之间插入一次外部替换。
        let incoming = folder.path().join("incoming.png");
        fs::write(&incoming, b"other").unwrap();
        fs::rename(incoming, &path).unwrap();
        assert!(staged.swap_checked(name, &old, &new).is_err());
        drop(staged);
        assert_eq!(fs::read(&path).unwrap(), b"other");
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[test]
    fn symlink_is_never_followed_for_replacement() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("link.png");
        let other = dir.path().join("other.png");
        fs::write(&other, b"other").unwrap();
        symlink(&other, &path).unwrap();
        assert!(save(Some(&path), |_| panic!("symlink")).is_err());
        assert!(path.is_symlink());
        assert_eq!(fs::read(other).unwrap(), b"other");
    }

    #[test]
    fn replacing_parent_directory_aborts_and_cleans_original_directory() {
        let dir = tempdir().unwrap();
        let parent = dir.path().join("selected");
        let moved = dir.path().join("moved");
        fs::create_dir(&parent).unwrap();
        let path = parent.join("shot.png");
        fs::write(&path, b"old").unwrap();
        let result = save(Some(&path), |f| {
            f.write_all(b"mine")?;
            fs::rename(&parent, &moved)?;
            fs::create_dir(&parent)?;
            fs::write(&path, b"other")
        });
        assert!(result.is_err());
        assert_eq!(fs::read(path).unwrap(), b"other");
        assert_eq!(fs::read(moved.join("shot.png")).unwrap(), b"old");
        assert_eq!(fs::read_dir(moved).unwrap().count(), 1);
    }
}
