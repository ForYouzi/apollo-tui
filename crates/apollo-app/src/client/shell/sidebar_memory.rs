//! Sidebar colors and workspace folds remembered per endpoint across restarts.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

pub(super) const WORKSPACE_SLOTS: usize = 4;
pub(super) const ITEM_SLOTS: usize = 4;
const CAP: usize = 512;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Ink {
    slot: u8,
    seq: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct SidebarMemory {
    workspace_inks: BTreeMap<String, Ink>,
    item_inks: BTreeMap<String, Ink>,
    folded_workspaces: BTreeSet<String>,
    next_seq: u64,
    #[serde(skip)]
    dirty: bool,
}

fn key(endpoint: &str, id: &str) -> String {
    format!("{endpoint}\t{id}")
}

impl SidebarMemory {
    /// Missing or unreadable memory starts fresh; malformed entries are skipped
    /// individually so valid entries still load without blocking startup.
    pub(super) fn load(preferences: &Path) -> Self {
        let Ok(bytes) = std::fs::read(preferences.with_extension("apollo-sidebar.json")) else {
            return Self::default();
        };
        let Ok(serde_json::Value::Object(root)) = serde_json::from_slice(&bytes) else {
            return Self::default();
        };
        let mut memory = Self::default();
        if let Some(next_seq) = root.get("next_seq").and_then(serde_json::Value::as_u64) {
            memory.next_seq = next_seq;
        }
        let parse_inks = |field: &str, max_slots: usize, next_seq: &mut u64| {
            let mut out = BTreeMap::new();
            let Some(entries) = root.get(field).and_then(serde_json::Value::as_object) else {
                return out;
            };
            for (k, v) in entries {
                let Ok(ink) = serde_json::from_value::<Ink>(v.clone()) else {
                    continue;
                };
                if usize::from(ink.slot) < max_slots {
                    *next_seq = (*next_seq).max(ink.seq);
                    out.insert(k.clone(), ink);
                }
            }
            out
        };
        memory.workspace_inks = parse_inks("workspace_inks", WORKSPACE_SLOTS, &mut memory.next_seq);
        memory.item_inks = parse_inks("item_inks", ITEM_SLOTS, &mut memory.next_seq);
        if let Some(folded) = root
            .get("folded_workspaces")
            .and_then(serde_json::Value::as_array)
        {
            for entry in folded {
                if let Some(k) = entry.as_str() {
                    memory.folded_workspaces.insert(k.to_owned());
                }
            }
        }
        memory
    }

    pub(super) fn store(&self, preferences: &Path) -> Result<(), String> {
        super::preferences::store_json(&preferences.with_extension("apollo-sidebar.json"), self)
    }

    /// Give new workspaces and items a stable slot. `workspaces` is the live,
    /// drawn order of one online endpoint; stored slots are never moved.
    pub(super) fn assign(&mut self, endpoint: &str, workspaces: &[(&str, &[&str])]) -> bool {
        let live: Vec<String> = workspaces.iter().map(|(ws, _)| key(endpoint, ws)).collect();
        let mut changed = place(
            &mut self.workspace_inks,
            &mut self.next_seq,
            &live,
            WORKSPACE_SLOTS,
        );
        let mut live_items = HashSet::new();
        for (_, items) in workspaces {
            let keys: Vec<String> = items.iter().map(|pane| key(endpoint, pane)).collect();
            changed |= place(&mut self.item_inks, &mut self.next_seq, &keys, ITEM_SLOTS);
            live_items.extend(keys);
        }
        let live: HashSet<String> = live.into_iter().collect();
        changed |= cap(&mut self.workspace_inks, endpoint, &live);
        changed |= cap(&mut self.item_inks, endpoint, &live_items);
        self.dirty |= changed;
        changed
    }

    /// Drop this endpoint's entries that are absent from a full online snapshot.
    /// Callers must skip offline or reconnecting endpoints so they keep their colors.
    pub(super) fn forget_closed(
        &mut self,
        endpoint: &str,
        live_workspaces: &[&str],
        live_panes: &[&str],
    ) -> bool {
        let prefix = key(endpoint, "");
        let workspaces: HashSet<String> =
            live_workspaces.iter().map(|ws| key(endpoint, ws)).collect();
        let panes: HashSet<String> = live_panes.iter().map(|pane| key(endpoint, pane)).collect();
        let before = (
            self.workspace_inks.len(),
            self.item_inks.len(),
            self.folded_workspaces.len(),
        );
        let keep = |live: &HashSet<String>, k: &String| !k.starts_with(&prefix) || live.contains(k);
        self.workspace_inks.retain(|k, _| keep(&workspaces, k));
        self.item_inks.retain(|k, _| keep(&panes, k));
        self.folded_workspaces.retain(|k| keep(&workspaces, k));
        let changed = before
            != (
                self.workspace_inks.len(),
                self.item_inks.len(),
                self.folded_workspaces.len(),
            );
        self.dirty |= changed;
        changed
    }

    pub(super) fn workspace_ink(&self, endpoint: &str, workspace_id: &str) -> Option<usize> {
        slot(&self.workspace_inks, &key(endpoint, workspace_id), WORKSPACE_SLOTS)
    }

    pub(super) fn item_ink(&self, endpoint: &str, pane_id: &str) -> Option<usize> {
        slot(&self.item_inks, &key(endpoint, pane_id), ITEM_SLOTS)
    }

    pub(super) fn is_folded(&self, endpoint: &str, workspace_id: &str) -> bool {
        self.folded_workspaces.contains(&key(endpoint, workspace_id))
    }

    pub(super) fn set_folded(&mut self, endpoint: &str, workspace_id: &str, folded: bool) -> bool {
        let k = key(endpoint, workspace_id);
        let changed = if folded {
            self.folded_workspaces.insert(k)
        } else {
            self.folded_workspaces.remove(&k)
        };
        self.dirty |= changed;
        changed
    }

    /// True after any change until the caller confirms persistence outside rendering.
    pub(super) fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub(super) fn clear_dirty(&mut self) {
        self.dirty = false;
    }
}

/// A slot outside the palette (hand-edited file) counts as unassigned.
fn slot(map: &BTreeMap<String, Ink>, k: &str, slots: usize) -> Option<usize> {
    map.get(k)
        .map(|ink| usize::from(ink.slot))
        .filter(|slot| *slot < slots)
}

/// Assign the lowest slot unused by the other live keys, else the least used.
fn place(map: &mut BTreeMap<String, Ink>, seq: &mut u64, live: &[String], slots: usize) -> bool {
    let mut used = vec![0usize; slots];
    for k in live {
        if let Some(slot) = slot(map, k, slots) {
            used[slot] += 1;
        }
    }
    let mut changed = false;
    for k in live {
        if slot(map, k, slots).is_some() {
            continue;
        }
        let pick = (0..slots).min_by_key(|s| used[*s]).unwrap_or(0);
        used[pick] += 1;
        *seq += 1;
        map.insert(
            k.clone(),
            Ink {
                slot: pick as u8,
                seq: *seq,
            },
        );
        changed = true;
    }
    changed
}

/// Bound the file: drop this endpoint's oldest non-live entries beyond CAP.
/// Live entries and other endpoints (which may be online) are never evicted.
fn cap(map: &mut BTreeMap<String, Ink>, endpoint: &str, live: &HashSet<String>) -> bool {
    let Some(excess) = map.len().checked_sub(CAP).filter(|n| *n > 0) else {
        return false;
    };
    let prefix = key(endpoint, "");
    let mut stale: Vec<(u64, String)> = map
        .iter()
        .filter(|(k, _)| k.starts_with(&prefix) && !live.contains(*k))
        .map(|(k, ink)| (ink.seq, k.clone()))
        .collect();
    stale.sort_unstable();
    stale.truncate(excess);
    for (_, k) in &stale {
        map.remove(k);
    }
    !stale.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws_inks(m: &SidebarMemory, endpoint: &str, ids: &[&str]) -> Vec<Option<usize>> {
        ids.iter().map(|id| m.workspace_ink(endpoint, id)).collect()
    }

    fn bare<'a>(ids: &[&'a str]) -> Vec<(&'a str, &'a [&'a str])> {
        ids.iter().map(|id| (*id, &[][..])).collect()
    }

    #[test]
    fn fresh_workspaces_take_slots_in_order_then_wrap_to_least_used() {
        let mut m = SidebarMemory::default();
        assert!(m.assign("local", &bare(&["w1", "w2", "w3", "w4", "w5", "w6"])));
        assert_eq!(
            ws_inks(&m, "local", &["w1", "w2", "w3", "w4", "w5", "w6"]),
            [Some(0), Some(1), Some(2), Some(3), Some(0), Some(1)]
        );
        assert!(!m.assign("local", &bare(&["w1", "w2", "w3", "w4", "w5", "w6"])));
    }

    #[test]
    fn closing_a_workspace_frees_its_slot_without_shifting_others() {
        let mut m = SidebarMemory::default();
        m.assign("local", &bare(&["w1", "w2", "w3", "w4"]));
        m.forget_closed("local", &["w1", "w3", "w4"], &[]);
        m.assign("local", &bare(&["w1", "w3", "w4", "w6"]));
        assert_eq!(
            ws_inks(&m, "local", &["w1", "w2", "w3", "w4", "w6"]),
            [Some(0), None, Some(2), Some(3), Some(1)]
        );
    }

    #[test]
    fn items_keep_distinct_slots_when_a_sibling_closes() {
        let mut m = SidebarMemory::default();
        m.assign("local", &[("w1", &["w1:p1", "w1:p2", "w1:p3", "w1:p4"][..])]);
        let inks = |m: &SidebarMemory| {
            ["w1:p1", "w1:p2", "w1:p3", "w1:p4", "w1:p5"]
                .map(|p| m.item_ink("local", p))
        };
        assert_eq!(inks(&m), [Some(0), Some(1), Some(2), Some(3), None]);
        m.forget_closed("local", &["w1"], &["w1:p1", "w1:p3", "w1:p4"]);
        m.assign("local", &[("w1", &["w1:p1", "w1:p3", "w1:p4", "w1:p5"][..])]);
        assert_eq!(inks(&m), [Some(0), None, Some(2), Some(3), Some(1)]);
    }

    #[test]
    fn item_slots_never_collide_within_a_workspace_up_to_four() {
        let mut m = SidebarMemory::default();
        // Another workspace's items do not consume this workspace's slots.
        m.assign(
            "local",
            &[
                ("w1", &["w1:p1", "w1:p2"][..]),
                ("w2", &["w2:p1", "w2:p2", "w2:p3", "w2:p4"][..]),
            ],
        );
        m.assign(
            "local",
            &[
                ("w1", &["w1:p2", "w1:p9", "w1:p1", "w1:p7"][..]),
                ("w2", &["w2:p1", "w2:p2", "w2:p3", "w2:p4"][..]),
            ],
        );
        for ws in ["w1", "w2"] {
            let slots: BTreeSet<_> = (1..=9)
                .filter_map(|n| m.item_ink("local", &format!("{ws}:p{n}")))
                .collect();
            assert_eq!(slots, BTreeSet::from([0, 1, 2, 3]), "{ws}");
        }
    }

    #[test]
    fn folds_are_independent_per_endpoint() {
        let mut m = SidebarMemory::default();
        assert!(m.set_folded("local", "w1", true));
        assert!(!m.set_folded("local", "w1", true));
        assert!(m.is_folded("local", "w1"));
        assert!(!m.is_folded("ssh:x", "w1"));
        m.set_folded("ssh:x", "w1", true);
        m.set_folded("local", "w1", false);
        assert!(!m.is_folded("local", "w1"));
        assert!(m.is_folded("ssh:x", "w1"));
    }

    #[test]
    fn forgetting_one_endpoint_keeps_other_endpoints_and_live_entries() {
        let mut m = SidebarMemory::default();
        m.assign("local", &[("w1", &["w1:p1"][..]), ("w2", &["w2:p1"][..])]);
        m.assign("ssh:x", &[("w1", &["w1:p1"][..]), ("w2", &["w2:p1"][..])]);
        m.set_folded("local", "w2", true);
        m.set_folded("ssh:x", "w2", true);
        assert!(m.forget_closed("local", &["w1"], &["w1:p1"]));
        assert!(!m.forget_closed("local", &["w1"], &["w1:p1"]));
        assert_eq!(ws_inks(&m, "local", &["w1", "w2"]), [Some(0), None]);
        assert_eq!(m.item_ink("local", "w1:p1"), Some(0));
        assert_eq!(m.item_ink("local", "w2:p1"), None);
        assert!(!m.is_folded("local", "w2"));
        assert_eq!(ws_inks(&m, "ssh:x", &["w1", "w2"]), [Some(0), Some(1)]);
        assert_eq!(m.item_ink("ssh:x", "w2:p1"), Some(0));
        assert!(m.is_folded("ssh:x", "w2"));
    }

    #[test]
    fn cap_drops_oldest_stale_entries_but_never_live_ones() {
        let mut m = SidebarMemory::default();
        let stale: Vec<String> = (0..600).map(|n| format!("old{n}")).collect();
        let stale_refs: Vec<&str> = stale.iter().map(String::as_str).collect();
        m.assign("local", &bare(&stale_refs));
        // Another endpoint is never evicted by a local assignment.
        m.assign("ssh:x", &bare(&["remote"]));
        let live: Vec<String> = (0..10).map(|n| format!("live{n}")).collect();
        let live_refs: Vec<&str> = live.iter().map(String::as_str).collect();
        // Old entries 0 and 1 are live again; they must survive the cap.
        let mut current = vec!["old0", "old1"];
        current.extend(&live_refs);
        m.assign("local", &bare(&current));
        assert!(m.workspace_inks.len() <= CAP);
        assert_eq!(m.workspace_ink("ssh:x", "remote"), Some(0));
        for id in &current {
            assert!(m.workspace_ink("local", id).is_some(), "{id} evicted");
        }
        assert_eq!(ws_inks(&m, "local", &["old0", "old1"]), [Some(0), Some(1)]);
        assert_eq!(m.workspace_ink("local", "old2"), None, "oldest stale dropped");
        assert!(m.workspace_ink("local", "old599").is_some(), "newest stale kept");
    }

    #[test]
    fn cap_never_evicts_live_entries_even_above_the_limit() {
        let mut m = SidebarMemory::default();
        let live: Vec<String> = (0..CAP + 20).map(|n| format!("w{n}")).collect();
        let refs: Vec<&str> = live.iter().map(String::as_str).collect();
        m.assign("local", &bare(&refs));
        assert_eq!(m.workspace_inks.len(), CAP + 20);
    }

    #[test]
    fn changes_mark_dirty_until_cleared() {
        let mut m = SidebarMemory::default();
        assert!(!m.is_dirty());
        m.assign("local", &bare(&["w1"]));
        assert!(m.is_dirty());
        m.clear_dirty();
        assert!(!m.is_dirty());
        m.assign("local", &bare(&["w1"]));
        assert!(!m.is_dirty(), "unchanged assignment stays clean");
        m.set_folded("local", "w1", true);
        assert!(m.is_dirty());
        m.clear_dirty();
        m.forget_closed("local", &[], &[]);
        assert!(m.is_dirty());
    }

    #[test]
    fn store_then_load_round_trips_and_bad_files_load_default() {
        let root = std::env::temp_dir().join(format!("apollo-sidebar-memory-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let prefs = root.join("prefs.json");
        assert_eq!(SidebarMemory::load(&prefs), SidebarMemory::default(), "missing");
        let mut m = SidebarMemory::default();
        m.assign("local", &[("w1", &["w1:p1"][..])]);
        m.set_folded("ssh:x", "w1", true);
        m.clear_dirty();
        m.store(&prefs).unwrap();
        assert!(root.join("prefs.apollo-sidebar.json").is_file());
        assert_eq!(SidebarMemory::load(&prefs), m);
        std::fs::write(root.join("prefs.apollo-sidebar.json"), b"{not json").unwrap();
        assert_eq!(SidebarMemory::load(&prefs), SidebarMemory::default(), "corrupt");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn load_skips_malformed_entries_and_preserves_valid_ones() {
        let root = std::env::temp_dir().join(format!(
            "apollo-sidebar-memory-partial-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let prefs = root.join("prefs.json");
        std::fs::write(
            root.join("prefs.apollo-sidebar.json"),
            br#"{
                "unknown_field": 123,
                "next_seq": "bad",
                "workspace_inks": {
                    "local\tws_1": {"slot": 2, "seq": 10},
                    "local\tws_bad_type": "broken",
                    "local\tws_bad_slot": {"slot": 99, "seq": 11}
                },
                "item_inks": {
                    "local\tp1": {"slot": 3, "seq": 15},
                    "local\tp_bad": {"slot": -1, "seq": 16}
                },
                "folded_workspaces": ["local\tws_1", 42, null]
            }"#,
        )
        .unwrap();
        let loaded = SidebarMemory::load(&prefs);
        assert_eq!(loaded.workspace_ink("local", "ws_1"), Some(2));
        assert_eq!(loaded.workspace_ink("local", "ws_bad_type"), None);
        assert_eq!(loaded.workspace_ink("local", "ws_bad_slot"), None);
        assert_eq!(loaded.item_ink("local", "p1"), Some(3));
        assert_eq!(loaded.item_ink("local", "p_bad"), None);
        assert!(loaded.is_folded("local", "ws_1"));
        assert!(loaded.next_seq >= 15);
        std::fs::remove_dir_all(root).unwrap();
    }
}
