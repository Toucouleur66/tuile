// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright lapoule.dev

//! What a production's process may hold in memory, checked at start against
//! the machine's limit.
//!
//! A process that starts with budgets its memory cannot hold is killed for
//! memory mid-bake, with no word said. So everything it keeps is counted
//! before the first step is taken, and a plan that does not fit the limit
//! stops the process with the sum written out:
//!
//! - each kind of slot — a bake, a render — times the slots of it at once,
//!   each slot charged the largest of the ways it may be used (it runs one
//!   step at a time, so it holds one of them, never all);
//! - what the process holds once, whatever its slots: caches shared by
//!   every slot are counted once, never per slot;
//! - the tile store's budgets when its directories are in memory (a tmpfs):
//!   every byte written there is charged to the same limit as the heap.

use std::fmt;
use std::path::Path;

const GIB: u64 = 1 << 30;

/// Something held in memory, and how much of it at most.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    pub what: String,
    pub bytes: u64,
}

impl Held {
    pub fn new(what: impl Into<String>, bytes: u64) -> Self {
        Self {
            what: what.into(),
            bytes,
        }
    }
}

/// One kind of slot: how many of them at once, and the ways one may be
/// used, each what it holds together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slots {
    pub what: String,
    pub count: u64,
    pub ways: Vec<Vec<Held>>,
}

impl Slots {
    /// What one slot may hold at most: the largest of its ways.
    pub fn slot_bytes(&self) -> u64 {
        self.ways
            .iter()
            .map(|way| way.iter().map(|h| h.bytes).sum::<u64>())
            .max()
            .unwrap_or(0)
    }
}

/// The process's memory, as planned at start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryPlan {
    pub slots: Vec<Slots>,
    /// Held once for the process.
    pub once: Vec<Held>,
    /// The tile store's budgets, when its directories are in memory.
    pub store_in_memory: Option<Held>,
    /// The machine's limit; `None` when nothing is said, and nothing is
    /// checked.
    pub limit_bytes: Option<u64>,
}

/// A plan that does not fit its limit.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "the budgets need {:.1} GiB of memory ({plan}), the limit is {:.1} GiB: fewer slots at once, or smaller budgets",
    gib(.plan.needed_bytes()),
    gib(*.limit)
)]
pub struct DoesNotFit {
    pub plan: Box<MemoryPlan>,
    pub limit: u64,
}

impl MemoryPlan {
    /// The plan, refused when it does not fit its limit.
    pub fn checked(self) -> Result<Self, DoesNotFit> {
        match self.limit_bytes {
            Some(limit) if self.needed_bytes() > limit => Err(DoesNotFit {
                plan: Box::new(self),
                limit,
            }),
            _ => Ok(self),
        }
    }

    /// What the process may hold at most.
    pub fn needed_bytes(&self) -> u64 {
        let slots: u64 = self.slots.iter().map(|s| s.count * s.slot_bytes()).sum();
        let once: u64 = self.once.iter().map(|h| h.bytes).sum();
        slots + once + self.store_in_memory.as_ref().map_or(0, |h| h.bytes)
    }
}

fn gib(bytes: u64) -> f64 {
    bytes as f64 / GIB as f64
}

impl fmt::Display for MemoryPlan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "memory:")?;
        let mut sep = " ";
        for slots in &self.slots {
            write!(
                f,
                "{sep}{} {} × {:.2} GiB",
                slots.count,
                slots.what,
                gib(slots.slot_bytes())
            )?;
            let ways: Vec<String> = slots
                .ways
                .iter()
                .map(|way| {
                    way.iter()
                        .map(|h| format!("{:.2} GiB of {}", gib(h.bytes), h.what))
                        .collect::<Vec<_>>()
                        .join(" + ")
                })
                .collect();
            if !ways.is_empty() {
                write!(f, " ({})", ways.join(", or "))?;
            }
            sep = ", ";
        }
        for held in &self.once {
            write!(f, "{sep}{:.2} GiB of {}", gib(held.bytes), held.what)?;
            sep = ", ";
        }
        if let Some(store) = &self.store_in_memory {
            write!(
                f,
                "{sep}{:.1} GiB of {} in memory",
                gib(store.bytes),
                store.what
            )?;
        }
        match self.limit_bytes {
            Some(limit) => write!(
                f,
                ": {:.1} GiB of {:.1} GiB",
                gib(self.needed_bytes()),
                gib(limit)
            ),
            None => write!(f, ": {:.1} GiB (limit not said)", gib(self.needed_bytes())),
        }
    }
}

/// Whether `path` lies on a tmpfs, by `mountinfo` (`/proc/self/mountinfo`):
/// the mount with the longest mount point above it says.
pub fn on_tmpfs(path: &Path, mountinfo: &str) -> bool {
    let mut best: Option<(usize, bool)> = None;
    for line in mountinfo.lines() {
        let Some((left, right)) = line.split_once(" - ") else {
            continue;
        };
        let Some(point) = left.split_whitespace().nth(4) else {
            continue;
        };
        let fstype = right.split_whitespace().next().unwrap_or_default();
        if path.starts_with(point) && best.is_none_or(|(len, _)| point.len() >= len) {
            best = Some((point.len(), fstype == "tmpfs"));
        }
    }
    best.is_some_and(|(_, tmpfs)| tmpfs)
}

/// Whether any of `dirs` is in memory: on a tmpfs, by this process's mounts
/// (none read off Linux: nothing is then said to be in memory).
pub fn in_memory<'a>(dirs: impl IntoIterator<Item = &'a Path>) -> bool {
    let mountinfo = std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    dirs.into_iter().any(|dir| on_tmpfs(dir, &mountinfo))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1 << 20;

    /// Bakes of `bake` GiB with a 256 MiB download, or a film of 1.5 GiB.
    fn bakes(count: u64, bake: u64) -> Slots {
        Slots {
            what: "bakes".into(),
            count,
            ways: vec![
                vec![
                    Held::new("bake", bake * GIB),
                    Held::new("download", 256 * MIB),
                ],
                vec![Held::new("film", 3 * GIB / 2)],
            ],
        }
    }

    fn plan(slots: Vec<Slots>, store: Option<u64>, limit: Option<u64>) -> MemoryPlan {
        MemoryPlan {
            slots,
            once: vec![Held::new("tier cache", (1024 + 256) * MIB)],
            store_in_memory: store.map(|gib| Held::new("tiles", gib * GIB)),
            limit_bytes: limit,
        }
    }

    /// **What the process holds once is counted once, not once a slot**.
    #[test]
    fn what_every_slot_shares_is_counted_once_not_per_slot() {
        let one = plan(vec![bakes(1, 2)], None, None);
        let six = plan(vec![bakes(6, 2)], None, None);
        assert_eq!(one.needed_bytes(), 2 * GIB + 256 * MIB + 1280 * MIB);
        assert_eq!(
            six.needed_bytes() - one.needed_bytes(),
            5 * (2 * GIB + 256 * MIB),
            "a slot adds a bake and a download, never a cache"
        );
        assert!(six.to_string().contains("GiB of tier cache"), "{six}");
    }

    #[test]
    fn the_budgets_fit_the_memory_or_the_process_does_not_start() {
        let fits = plan(vec![bakes(4, 2)], None, Some(12 * GIB))
            .checked()
            .expect("fits 12 GiB");
        assert_eq!(fits.needed_bytes(), 4 * (2 * GIB + 256 * MIB) + 1280 * MIB);
        // The store in memory is counted, and no longer fits.
        let err = plan(vec![bakes(4, 2)], Some(12), Some(12 * GIB))
            .checked()
            .expect_err("12 GiB of tiles in memory");
        assert!(err.to_string().contains("tiles in memory"), "{err}");
        // Heavier bakes: two of them and the cache need 2 × 5.25 + 1.25 =
        // 11.75 GiB, past 11.5 GiB, within 12, and to the byte.
        let heavy = plan(vec![bakes(2, 5)], None, None);
        assert_eq!(heavy.needed_bytes(), 2 * (5 * GIB + 256 * MIB) + 1280 * MIB);
        assert!(plan(vec![bakes(2, 5)], None, Some(11 * GIB + GIB / 2))
            .checked()
            .is_err());
        assert!(plan(vec![bakes(2, 5)], None, Some(12 * GIB))
            .checked()
            .is_ok());
        let exact = heavy.needed_bytes();
        assert!(plan(vec![bakes(2, 5)], None, Some(exact)).checked().is_ok());
        assert!(plan(vec![bakes(2, 5)], None, Some(exact - 1))
            .checked()
            .is_err());
        // No limit said: nothing to check against.
        assert!(plan(vec![bakes(64, 5)], Some(12), None).checked().is_ok());
    }

    /// **A slot holds one of its ways, never all**: the larger is charged.
    #[test]
    fn a_slot_is_charged_the_larger_of_its_ways() {
        assert_eq!(bakes(1, 2).slot_bytes(), 2 * GIB + 256 * MIB);
        assert_eq!(
            bakes(1, 1).slot_bytes(),
            3 * GIB / 2,
            "1.25 GiB of bake, under a 1.5 GiB film"
        );
        let renders = Slots {
            what: "renders".into(),
            count: 2,
            ways: vec![vec![Held::new("render", 3 * GIB)]],
        };
        let both = plan(vec![bakes(6, 1), renders], None, None);
        assert_eq!(
            both.needed_bytes(),
            6 * (3 * GIB / 2) + 2 * 3 * GIB + 1280 * MIB
        );
        let said = both.to_string();
        assert!(
            said.contains("6 bakes") && said.contains("2 renders"),
            "{said}"
        );
    }

    #[test]
    fn a_directory_is_in_memory_when_its_nearest_mount_is_a_tmpfs() {
        let mountinfo = "\
22 1 0:21 / / rw,relatime - overlay overlay rw
30 22 0:25 / /tmp rw,nosuid - tmpfs tmpfs rw
31 22 8:1 /var/lib/volumes/tiles /tiles rw,relatime - ext4 /dev/sda1 rw
32 31 0:26 / /tiles/memory rw - tmpfs tmpfs rw,size=1048576k
";
        assert!(on_tmpfs(Path::new("/tmp/farm"), mountinfo));
        assert!(!on_tmpfs(Path::new("/tiles/projections"), mountinfo));
        assert!(on_tmpfs(Path::new("/tiles/memory/archives"), mountinfo));
        assert!(!on_tmpfs(Path::new("/work"), mountinfo));
    }
}
