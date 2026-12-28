// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright lapoule.dev

//! Where a production keeps what it makes on an iPhone, an iPad or a Mac:
//! the app's own container, by the system's services.
//!
//! - the engine's history in Application Support: kept across launches,
//!   never purged by the system, left out of the device's backup (a
//!   production is made again, not restored);
//! - what the steps make — packs, tiles, parts, the film before it is
//!   handed over — in Caches: the system may purge it when space runs out,
//!   and the history then has those steps made again;
//! - the finished film in Documents, where the user keeps it: never purged,
//!   backed up, visible in the Files app when the app's property list
//!   shares its documents;
//! - on iOS, both readable once the device has been unlocked after it
//!   started, so that a production goes on with the screen locked.

use std::io;
use std::path::{Path, PathBuf};

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::{
    NSFileManager, NSNumber, NSSearchPathDirectory, NSSearchPathDomainMask, NSString, NSURL,
};

/// The app's directories for productions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppDirs {
    /// The engine's history: `<Application Support>/<app>/history`.
    pub history: PathBuf,
    /// What the steps make: `<Caches>/<app>/store`.
    pub store: PathBuf,
    /// The finished films: `<Documents>/Films`.
    pub films: PathBuf,
}

impl AppDirs {
    /// The directories of `app` (a reverse-DNS name, or any name unique to
    /// the app), made when they are not there, protected and left out of
    /// the backup.
    pub fn resolve(app: &str) -> io::Result<Self> {
        let support = system_dir(NSSearchPathDirectory::ApplicationSupportDirectory)?;
        let caches = system_dir(NSSearchPathDirectory::CachesDirectory)?;
        let documents = system_dir(NSSearchPathDirectory::DocumentDirectory)?;
        let dirs = Self {
            history: support.join(app).join("history"),
            store: caches.join(app).join("store"),
            films: documents.join("Films"),
        };
        for dir in [&dirs.history, &dirs.store] {
            std::fs::create_dir_all(dir)?;
            kept_out_of_backup(dir)?;
            readable_after_first_unlock(dir)?;
        }
        // The user's: backed up like the rest of their documents.
        std::fs::create_dir_all(&dirs.films)?;
        readable_after_first_unlock(&dirs.films)?;
        Ok(dirs)
    }

    /// The history file of a production named `instance`.
    pub fn history_of(&self, instance: &str) -> PathBuf {
        self.history.join(format!("{}.db", safe(instance)))
    }
}

/// A name a file may carry: letters, digits, `-`, `_` and `.` kept.
fn safe(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_' | '.' => c,
            _ => '_',
        })
        .collect()
}

fn system_dir(which: NSSearchPathDirectory) -> io::Result<PathBuf> {
    let manager = NSFileManager::defaultManager();
    let urls = manager.URLsForDirectory_inDomains(which, NSSearchPathDomainMask::UserDomainMask);
    urls.firstObject()
        .and_then(|url| url.path())
        .map(|path| PathBuf::from(path.to_string()))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "the system named no such directory",
            )
        })
}

fn ns_error(e: Retained<objc2_foundation::NSError>) -> io::Error {
    io::Error::other(e.localizedDescription().to_string())
}

fn kept_out_of_backup(dir: &Path) -> io::Result<()> {
    let url = NSURL::fileURLWithPath(&NSString::from_str(&dir.to_string_lossy()));
    let yes = NSNumber::new_bool(true);
    let value: &AnyObject = &yes;
    // SAFETY: an extern static the system defines, whose value is a
    // boolean NSNumber.
    unsafe {
        url.setResourceValue_forKey_error(
            Some(value),
            objc2_foundation::NSURLIsExcludedFromBackupKey,
        )
    }
    .map_err(ns_error)
}

#[cfg(target_os = "ios")]
fn readable_after_first_unlock(dir: &Path) -> io::Result<()> {
    use objc2_foundation::{
        NSDictionary, NSFileProtectionCompleteUntilFirstUserAuthentication, NSFileProtectionKey,
    };
    // SAFETY: extern statics the system defines.
    let (key, class) = unsafe {
        (
            NSFileProtectionKey,
            NSFileProtectionCompleteUntilFirstUserAuthentication,
        )
    };
    let class: &AnyObject = class;
    let attributes = NSDictionary::from_slices(&[key], &[class]);
    let path = NSString::from_str(&dir.to_string_lossy());
    // SAFETY: a file protection class is the value of its key.
    unsafe { NSFileManager::defaultManager().setAttributes_ofItemAtPath_error(&attributes, &path) }
        .map_err(ns_error)
}

/// A Mac's files have no protection classes.
#[cfg(not(target_os = "ios"))]
fn readable_after_first_unlock(_: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_production_s_name_becomes_a_file_name() {
        assert_eq!(safe("film-4"), "film-4");
        assert_eq!(safe("a/b c:d"), "a_b_c_d");
    }

    /// On the machine that runs the tests (a Mac), the directories are the
    /// app's own, made and left out of the backup.
    #[test]
    fn the_directories_are_the_app_s_own_and_made() {
        let dirs = AppDirs::resolve("dev.test.tuile-durable").expect("dirs");
        assert!(
            dirs.history.ends_with("dev.test.tuile-durable/history"),
            "{dirs:?}"
        );
        assert!(
            dirs.store.ends_with("dev.test.tuile-durable/store"),
            "{dirs:?}"
        );
        assert!(dirs.films.ends_with("Films"), "{dirs:?}");
        assert!(dirs.history.is_dir() && dirs.store.is_dir() && dirs.films.is_dir());
        assert_eq!(dirs.history_of("film/1"), dirs.history.join("film_1.db"));
    }
}
