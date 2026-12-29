// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! How many workers a page's film runs on, and how that number falls when a
//! worker's GPU gives out.
//!
//! A page has cores and a GPU it shares with everything else the machine
//! draws. Each render worker opens a device of its own and holds its
//! pictures and what it reads ahead on it, so the page runs as many render
//! workers as both allow: one core is left to the page, and the GPU's
//! budget — stated by the host, or the page's own guess — is divided by
//! what one render needs. Bakes need no GPU: they run on the cores the
//! renders leave, as many as the memory the page gives them holds, each
//! bounded to its share of it ([`Crew::bake_bound`]).
//!
//! The budget is a guess where nobody states it: a browser says nothing of
//! its GPU's memory. When a worker's device runs out of memory, or is lost,
//! the crew believes the GPU rather than the guess: it drops that worker,
//! and the budget falls to what the workers still alive hold, so that no
//! worker is started again in its place. A film goes on with one render
//! worker whatever is lost; a step a lost worker held is run again by the
//! film's engine, whose claim on it expires.
//!
//! Pure arithmetic: built and tested on every target.

/// What the page has to run its film on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Machine {
    /// The cores the browser says it has (`navigator.hardwareConcurrency`).
    pub cores: usize,
    /// The GPU's memory the film may take, in bytes.
    pub gpu_budget: u64,
    /// The memory the bakes may take together, in bytes.
    pub memory: u64,
}

impl Machine {
    /// The GPU budget a page guesses when its host states none: half the
    /// memory the browser says the machine has (`navigator.deviceMemory`,
    /// in gigabytes, which browsers round down and cap at 8), and 2 GB
    /// where it says nothing.
    pub fn guessed_budget(device_memory_gb: Option<f64>) -> u64 {
        (said_bytes(device_memory_gb) / 2.0) as u64
    }

    /// The memory the bakes take together when the host states none: a
    /// quarter of what the browser says the machine has, 1 GB where it says
    /// nothing. The GPU's half and the page's own are left alone.
    pub fn guessed_memory(device_memory_gb: Option<f64>) -> u64 {
        (said_bytes(device_memory_gb) / 4.0) as u64
    }

    /// The machine as the browser says it is: `navigator.hardwareConcurrency`
    /// and `navigator.deviceMemory`, the budgets guessed from it.
    pub fn said(cores: usize, device_memory_gb: Option<f64>) -> Self {
        Self {
            cores,
            gpu_budget: Self::guessed_budget(device_memory_gb),
            memory: Self::guessed_memory(device_memory_gb),
        }
    }
}

/// The bytes the browser says the machine has; 4 GB where it says nothing.
fn said_bytes(device_memory_gb: Option<f64>) -> f64 {
    let gb = device_memory_gb
        .filter(|gb| gb.is_finite() && *gb > 0.0)
        .unwrap_or(4.0);
    gb * f64::from(1u32 << 30)
}

/// What one bake holds at most, in bytes, when its share of the memory
/// allows it: past it, the tiles it has passed are let go
/// (`tuile_bake::hosted::Film::release_beyond`).
pub const BAKE_BYTES: u64 = 256 << 20;

/// What one bake is given at least, however many share the memory: below
/// it, a bake lets go of tiles it is about to read again.
pub const BAKE_FLOOR: u64 = 64 << 20;

/// What one render worker holds on its GPU, in bytes: an estimate, which a
/// host may state instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderNeed {
    pub width: u32,
    pub height: u32,
    pub supersample: u32,
    /// What the render reads ahead, at most (`ReadAhead::bytes`).
    pub ahead: u64,
}

/// Bytes per drawn sample: colour, depth, and the targets the passes write
/// between them, four bytes each.
const BYTES_PER_SAMPLE: u64 = 4 * 4;

impl RenderNeed {
    pub fn bytes(&self) -> u64 {
        let samples = u64::from(self.width)
            * u64::from(self.height)
            * u64::from(self.supersample.max(1)).pow(2);
        samples * BYTES_PER_SAMPLE + self.ahead
    }
}

/// How many render workers, and how many bakes beside them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    pub renders: usize,
    pub bakes: usize,
}

/// `min(cores − 1, GPU budget / need)` render workers, at least one; the
/// bakes on the cores they leave, as many as the memory holds
/// [`BAKE_BYTES`] for, at least one.
pub fn plan(machine: Machine, need: u64) -> Plan {
    let cores = machine.cores.saturating_sub(1).max(1);
    let fits = usize::try_from(machine.gpu_budget / need.max(1)).unwrap_or(usize::MAX);
    let renders = cores.min(fits).max(1);
    Plan {
        renders,
        bakes: bakes_beside(machine, renders),
    }
}

fn bakes_beside(machine: Machine, renders: usize) -> usize {
    let cores = machine.cores.saturating_sub(1).max(1);
    let held = usize::try_from(machine.memory / BAKE_BYTES).unwrap_or(usize::MAX);
    cores.saturating_sub(renders).min(held).max(1)
}

/// Why a worker's GPU gave out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Lost {
    /// An allocation was refused (`GPUOutOfMemoryError`).
    OutOfMemory,
    /// The device was taken away (`GPUDevice.lost`).
    DeviceLost,
}

/// The render workers a film runs on, as they are lost.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Crew {
    machine: Machine,
    need: u64,
    renders: usize,
    /// The bakes the host stated, if it did.
    bakes: Option<usize>,
    losses: Vec<Lost>,
}

/// How many workers a host states, in place of the machine's plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Count {
    pub renders: usize,
    pub bakes: usize,
}

impl Crew {
    pub fn new(machine: Machine, need: u64) -> Self {
        Self {
            machine,
            need,
            renders: plan(machine, need).renders,
            bakes: None,
            losses: Vec::new(),
        }
    }

    /// The crew the host states: `count` honoured as it is, whatever the
    /// cores; refused, saying why, when its renders' need passes the GPU's
    /// budget or its bakes cannot each be given [`BAKE_FLOOR`] of the
    /// memory, or when it states none of either.
    pub fn stated(machine: Machine, need: u64, count: Count) -> Result<Self, String> {
        const MB: u64 = 1 << 20;
        if count.renders == 0 || count.bakes == 0 {
            return Err(format!(
                "{} render and {} bake workers: a film needs one of each at least",
                count.renders, count.bakes
            ));
        }
        let gpu = need.saturating_mul(count.renders as u64);
        if gpu > machine.gpu_budget {
            return Err(format!(
                "{} render workers need {} MB of the GPU; its budget is {} MB",
                count.renders,
                gpu / MB,
                machine.gpu_budget / MB
            ));
        }
        let memory = BAKE_FLOOR.saturating_mul(count.bakes as u64);
        if memory > machine.memory {
            return Err(format!(
                "{} bake workers need {} MB at least; the bakes' memory is {} MB",
                count.bakes,
                memory / MB,
                machine.memory / MB
            ));
        }
        Ok(Self {
            machine,
            need,
            renders: count.renders,
            bakes: Some(count.bakes),
            losses: Vec::new(),
        })
    }

    /// The render workers to keep alive.
    pub fn renders(&self) -> usize {
        self.renders
    }

    /// The bakes to run beside them.
    pub fn bakes(&self) -> usize {
        self.bakes
            .unwrap_or_else(|| bakes_beside(self.machine, self.renders))
    }

    /// What each bake may hold, in bytes: its share of the memory, at most
    /// [`BAKE_BYTES`], at least [`BAKE_FLOOR`].
    pub fn bake_bound(&self) -> u64 {
        (self.machine.memory / self.bakes() as u64).clamp(BAKE_FLOOR, BAKE_BYTES)
    }

    /// The GPU's memory the crew now believes it may take.
    pub fn gpu_budget(&self) -> u64 {
        self.machine.gpu_budget
    }

    /// What was lost, in order.
    pub fn losses(&self) -> &[Lost] {
        &self.losses
    }

    /// A render worker's GPU gave out: the worker is dropped, never started
    /// again, and the budget falls to what those still alive hold. The last
    /// one is kept: a film is made on one worker, more slowly.
    pub fn lost(&mut self, why: Lost) -> usize {
        self.losses.push(why);
        self.renders = self.renders.saturating_sub(1).max(1);
        self.machine.gpu_budget = self
            .machine
            .gpu_budget
            .min(self.need.saturating_mul(self.renders as u64));
        self.renders
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1 << 30;

    #[test]
    fn the_renders_are_the_fewer_of_the_cores_and_the_budget() {
        let need = GB;
        let plan_of = |cores, gpu_budget| {
            plan(
                Machine {
                    cores,
                    gpu_budget,
                    memory: 100 * GB,
                },
                need,
            )
        };
        // Cores bound: eight cores, one left to the page.
        assert_eq!(plan_of(8, 100 * GB).renders, 7);
        // The budget bounds: three needs in it.
        assert_eq!(plan_of(8, 3 * GB + GB / 2).renders, 3);
        assert_eq!(plan_of(8, 3 * GB + GB / 2).bakes, 4);
        // At least one of each, whatever the machine.
        assert_eq!(
            plan_of(1, 0),
            Plan {
                renders: 1,
                bakes: 1
            }
        );
        assert_eq!(
            plan_of(2, 100 * GB),
            Plan {
                renders: 1,
                bakes: 1
            }
        );
        assert_eq!(
            plan(
                Machine {
                    cores: 4,
                    gpu_budget: GB,
                    memory: GB,
                },
                0
            )
            .renders,
            3
        );
    }

    #[test]
    fn a_need_counts_every_sample_and_what_is_read_ahead() {
        let need = RenderNeed {
            width: 1920,
            height: 1080,
            supersample: 2,
            ahead: 512 << 20,
        };
        assert_eq!(need.bytes(), 1920 * 1080 * 4 * 16 + (512 << 20));
        let none = RenderNeed {
            supersample: 0,
            ..need
        };
        assert_eq!(none.bytes(), 1920 * 1080 * 16 + (512 << 20), "one at least");
    }

    #[test]
    fn the_guess_is_half_the_memory_said() {
        assert_eq!(Machine::guessed_budget(Some(8.0)), 4 * GB);
        assert_eq!(Machine::guessed_budget(None), 2 * GB);
        assert_eq!(Machine::guessed_budget(Some(0.0)), 2 * GB);
        assert_eq!(Machine::guessed_budget(Some(f64::NAN)), 2 * GB);
    }

    #[test]
    fn the_bakes_memory_is_a_quarter_of_what_is_said() {
        assert_eq!(Machine::guessed_memory(Some(8.0)), 2 * GB);
        assert_eq!(Machine::guessed_memory(None), GB);
        assert_eq!(
            Machine::said(6, Some(8.0)),
            Machine {
                cores: 6,
                gpu_budget: 4 * GB,
                memory: 2 * GB,
            }
        );
    }

    #[test]
    fn the_bakes_are_as_many_as_their_memory_holds() {
        let machine = |memory| Machine {
            cores: 16,
            gpu_budget: 2 * GB,
            memory,
        };
        // Two renders; thirteen cores left, the memory bounds.
        assert_eq!(plan(machine(100 * GB), GB).bakes, 13);
        assert_eq!(plan(machine(BAKE_BYTES * 3 + 1), GB).bakes, 3);
        assert_eq!(plan(machine(0), GB).bakes, 1, "one at least");
    }

    #[test]
    fn each_bake_is_bounded_to_its_share_of_the_memory() {
        let crew = |memory| {
            Crew::new(
                Machine {
                    cores: 8,
                    gpu_budget: GB,
                    memory,
                },
                GB,
            )
        };
        // One render, six bakes.
        assert_eq!(crew(100 * GB).bakes(), 6);
        assert_eq!(crew(100 * GB).bake_bound(), BAKE_BYTES, "at most a bake's");
        // Less than a bake's: one bake, held to what there is.
        let short = crew(100 << 20);
        assert_eq!(short.bakes(), 1);
        assert_eq!(short.bake_bound(), 100 << 20);
        assert_eq!(crew(BAKE_FLOOR / 2).bake_bound(), BAKE_FLOOR, "a floor");
    }

    #[test]
    fn a_lost_worker_is_not_started_again() {
        let mut crew = Crew::new(
            Machine {
                cores: 8,
                gpu_budget: 6 * GB,
                memory: 4 * GB,
            },
            GB,
        );
        assert_eq!(crew.renders(), 6);
        assert_eq!(crew.bakes(), 1);
        assert_eq!(crew.lost(Lost::OutOfMemory), 5);
        // The budget is what five hold: a plan made again from it starts no
        // sixth.
        assert_eq!(crew.gpu_budget(), 5 * GB);
        assert_eq!(
            plan(
                Machine {
                    cores: 8,
                    gpu_budget: crew.gpu_budget(),
                    memory: 4 * GB,
                },
                GB
            )
            .renders,
            5
        );
        assert_eq!(crew.bakes(), 2, "a core given back to the bakes");
        assert_eq!(crew.lost(Lost::DeviceLost), 4);
        assert_eq!(crew.losses(), [Lost::OutOfMemory, Lost::DeviceLost]);
    }

    #[test]
    fn a_count_the_host_states_is_honoured_within_the_memory() {
        let machine = Machine {
            cores: 2,
            gpu_budget: 4 * GB,
            memory: GB,
        };
        // More than the cores say: honoured.
        let crew = Crew::stated(
            machine,
            GB,
            Count {
                renders: 3,
                bakes: 5,
            },
        )
        .expect("within the memory");
        assert_eq!((crew.renders(), crew.bakes()), (3, 5));
        assert_eq!(crew.bake_bound(), GB / 5, "each its share");
        // Past the GPU's budget, or the bakes' memory: refused, saying so.
        let gpu = Crew::stated(
            machine,
            GB,
            Count {
                renders: 5,
                bakes: 1,
            },
        )
        .expect_err("five renders of 1 GB in 4 GB");
        assert!(gpu.contains("5120 MB") && gpu.contains("4096 MB"), "{gpu}");
        let memory = Crew::stated(
            machine,
            GB,
            Count {
                renders: 1,
                bakes: 17,
            },
        )
        .expect_err("seventeen bakes of 64 MB in 1 GB");
        assert!(memory.contains("17 bake workers"), "{memory}");
        assert!(Crew::stated(
            machine,
            GB,
            Count {
                renders: 0,
                bakes: 1
            }
        )
        .is_err());
    }

    #[test]
    fn the_last_worker_is_kept() {
        let mut crew = Crew::new(
            Machine {
                cores: 2,
                gpu_budget: GB,
                memory: GB,
            },
            GB,
        );
        assert_eq!(crew.renders(), 1);
        assert_eq!(crew.lost(Lost::OutOfMemory), 1);
        assert_eq!(crew.lost(Lost::DeviceLost), 1);
        assert_eq!(crew.gpu_budget(), GB);
    }
}
