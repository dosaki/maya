//! Routines as other machines and the phone see them: one machine's copy
//! (`MachineRoutines`), the main's merge of every machine's (`RoutinesSnapshot`),
//! the requests on a routine (`RoutineOp`) and the banners not posted yet.

use super::{Question, Routine, RunRecord};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// How many recent banners a machine's copy carries.
pub const ALERTS_KEPT: usize = 20;
/// How long a banner stays in a machine's copy, in milliseconds.
pub const ALERT_FRESH_MS: u64 = 10 * 60_000;
/// On first sight of a machine, banners older than this are not posted.
pub const FIRST_SIGHT_MS: u64 = 2 * 60_000;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LiveRun {
    pub run: String,
    pub started: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RoutineRow {
    pub routine: Routine,
    pub schedule_text: String,
    pub next: Option<u64>,
    pub last: Option<RunRecord>,
    pub running: Option<LiveRun>,
    pub failures: u32,
    pub reaches_maya: bool,
}

/// A banner a routine's run asked for.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RoutineAlert {
    pub id: String,
    pub at: u64,
    pub title: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speak: Option<String>,
}

/// One machine's routines, what it sends the main.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MachineRoutines {
    pub machine: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub away: bool,
    #[serde(default)]
    pub routines: Vec<RoutineRow>,
    #[serde(default)]
    pub waiting: Vec<Question>,
    #[serde(default)]
    pub scheduler: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alerts: Vec<RoutineAlert>,
}

/// Every machine's routines, own machine first.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RoutinesSnapshot {
    #[serde(default)]
    pub machines: Vec<MachineRoutines>,
}

/// A request on a routine; the machine it is for travels beside it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum RoutineOp {
    RunNow { id: String },
    SetEnabled { id: String, enabled: bool },
    Stop { id: String },
    Answer { id: String, answer: String },
    Dismiss { id: String },
    History { id: String },
    Log { id: String, run: String },
}

/// The main's own machine first, then the others by name.
pub fn merged(own: Option<MachineRoutines>, remotes: impl IntoIterator<Item = MachineRoutines>) -> RoutinesSnapshot {
    let mut rest: Vec<MachineRoutines> = remotes.into_iter().collect();
    rest.sort_by(|a, b| a.machine.cmp(&b.machine));
    let mut machines: Vec<MachineRoutines> = own.into_iter().collect();
    machines.extend(rest);
    RoutinesSnapshot { machines }
}

/// The snapshot without `peer`'s own entry, so a peer never sees itself twice.
pub fn for_peer(snap: &RoutinesSnapshot, peer: &str) -> RoutinesSnapshot {
    RoutinesSnapshot { machines: snap.machines.iter().filter(|m| m.machine != peer).cloned().collect() }
}

/// The banners already posted, per machine.
#[derive(Default)]
pub struct SeenAlerts {
    seen: HashMap<String, HashSet<String>>,
}

impl SeenAlerts {
    /// The `(machine, alert)` pairs not posted yet. On first sight of a
    /// machine, alerts older than `FIRST_SIGHT_MS` are marked seen and left
    /// out, so a restart does not replay old banners. Ids a machine no longer
    /// lists are forgotten.
    pub fn fresh(&mut self, machines: &[MachineRoutines], now: u64) -> Vec<(String, RoutineAlert)> {
        let mut out = Vec::new();
        for m in machines {
            let first = !self.seen.contains_key(&m.machine);
            let seen = self.seen.entry(m.machine.clone()).or_default();
            let listed: HashSet<&str> = m.alerts.iter().map(|a| a.id.as_str()).collect();
            seen.retain(|id| listed.contains(id.as_str()));
            for a in &m.alerts {
                if seen.contains(&a.id) {
                    continue;
                }
                seen.insert(a.id.clone());
                if first && now.saturating_sub(a.at) > FIRST_SIGHT_MS {
                    continue;
                }
                out.push((m.machine.clone(), a.clone()));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merged_puts_own_first_then_by_name_and_for_peer_drops_its_entry() {
        let m = |n: &str| MachineRoutines { machine: n.into(), ..Default::default() };
        let s = merged(Some(m("Mac")), [m("zed"), m("laptop")]);
        assert_eq!(s.machines.iter().map(|x| x.machine.as_str()).collect::<Vec<_>>(), ["Mac", "laptop", "zed"]);
        assert_eq!(for_peer(&s, "laptop").machines.iter().map(|x| x.machine.as_str()).collect::<Vec<_>>(), ["Mac", "zed"]);
    }

    #[test]
    fn fresh_alerts_post_once_and_skip_old_ones_on_first_sight() {
        let a = |id: &str, at: u64| RoutineAlert { id: id.into(), at, title: "t".into(), body: "b".into(), speak: None };
        let now = 1_000_000_000;
        let mut seen = SeenAlerts::default();
        let one = MachineRoutines { machine: "laptop".into(), alerts: vec![a("old", now - FIRST_SIGHT_MS - 1), a("new", now - 1000)], ..Default::default() };
        assert_eq!(seen.fresh(std::slice::from_ref(&one), now).iter().map(|(_, x)| x.id.as_str()).collect::<Vec<_>>(), ["new"]);
        assert!(seen.fresh(std::slice::from_ref(&one), now).is_empty(), "a re-sent snapshot posts nothing");
        let two = MachineRoutines { alerts: vec![a("new", now - 1000), a("later", now - FIRST_SIGHT_MS - 5)], ..one.clone() };
        assert_eq!(seen.fresh(&[two], now).iter().map(|(m, x)| (m.as_str(), x.id.as_str())).collect::<Vec<_>>(), [("laptop", "later")], "after first sight, any new id posts");
    }

    #[test]
    fn forgotten_ids_leave_the_seen_set() {
        let a = |id: &str| RoutineAlert { id: id.into(), at: 10, title: "t".into(), body: "b".into(), speak: None };
        let mut seen = SeenAlerts::default();
        let with = MachineRoutines { machine: "m".into(), alerts: vec![a("x")], ..Default::default() };
        seen.fresh(std::slice::from_ref(&with), 10);
        seen.fresh(&[MachineRoutines { machine: "m".into(), ..Default::default() }], 10);
        assert!(seen.seen["m"].is_empty());
    }
}
