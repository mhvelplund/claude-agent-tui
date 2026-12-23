//! CPU and memory of a process and all its descendants.

use std::collections::{HashMap, HashSet};

use anyhow::Result;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};

#[derive(Clone, Copy, Debug)]
pub struct Proc {
    pub pid: u32,
    pub parent: Option<u32>,
    /// Seconds since the epoch.
    pub start: u64,
    /// Percent of the whole machine.
    pub cpu: f32,
    pub mem: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Usage {
    pub cpu: f32,
    pub mem: u64,
}

/// `None` if `root` isn't running.
pub fn tree_usage(procs: &[Proc], root: u32) -> Option<Usage> {
    let mut children: HashMap<u32, Vec<&Proc>> = HashMap::new();
    for p in procs {
        if let Some(parent) = p.parent {
            children.entry(parent).or_default().push(p);
        }
    }
    let mut pending = vec![procs.iter().find(|p| p.pid == root)?];
    let mut seen = HashSet::from([root]);
    let mut total = Usage::default();
    while let Some(p) = pending.pop() {
        total.cpu += p.cpu;
        total.mem += p.mem;
        // A child older than its parent belongs to an earlier holder of the pid.
        for &child in children.get(&p.pid).into_iter().flatten() {
            if child.start >= p.start && seen.insert(child.pid) {
                pending.push(child);
            }
        }
    }
    Some(total)
}

/// Reads the process table. Keep one around: CPU use is measured between samples.
pub struct Sampler {
    system: System,
    cpus: f32,
}

impl Sampler {
    pub fn new() -> Result<Self> {
        let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
        Ok(Self {
            system: System::new()?,
            cpus: cpus as f32,
        })
    }

    pub fn sample(&mut self) -> Vec<Proc> {
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_cpu().with_memory(),
        );
        self.system
            .processes()
            .values()
            .map(|p| Proc {
                pid: p.pid().as_u32(),
                parent: p.parent().map(|pid| pid.as_u32()),
                start: p.start_time(),
                cpu: p.cpu_usage() / self.cpus,
                mem: p.memory(),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: u32, parent: u32, start: u64) -> Proc {
        Proc {
            pid,
            parent: Some(parent),
            start,
            cpu: 1.0,
            mem: 10,
        }
    }

    #[test]
    fn sums_every_descendant_but_no_one_else() {
        let procs = [p(1, 0, 5), p(2, 1, 6), p(3, 2, 7), p(9, 0, 5)];
        assert_eq!(tree_usage(&procs, 1), Some(Usage { cpu: 3.0, mem: 30 }));
    }

    #[test]
    fn ignores_orphans_of_a_reused_pid() {
        // 2 started before 1, so its recorded parent was an earlier process with pid 1.
        let procs = [p(1, 0, 50), p(2, 1, 6)];
        assert_eq!(tree_usage(&procs, 1), Some(Usage { cpu: 1.0, mem: 10 }));
    }

    #[test]
    fn survives_a_parent_cycle() {
        let procs = [p(1, 2, 5), p(2, 1, 5)];
        assert_eq!(tree_usage(&procs, 1), Some(Usage { cpu: 2.0, mem: 20 }));
    }

    #[test]
    fn missing_root_is_none() {
        assert_eq!(tree_usage(&[p(1, 0, 5)], 7), None);
    }
}
