//! Call topology planner. Pure and deterministic: the same peers, metrics and
//! previous plan always give the same plan, so every client converges on it.
//!
//! - `direct_mesh`: every peer connects to every other peer (1-on-1 DMs, calls
//!   of up to four, or when nobody qualifies/consents to relay).
//! - `hybrid_forward`: a few consenting, capable desktop peers ("relays") mesh
//!   with each other; every other peer ("leaf") connects to exactly one relay.
//!   Relays forward what their own leaves send to the other relays and to their
//!   other leaves, and what other relays send only to their own leaves, so no
//!   media can loop. Media stays DTLS-SRTP encrypted on each hop; a relay
//!   decrypts what it forwards (hop-by-hop, not end-to-end).

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

/// Calls of this size or smaller always use a direct mesh.
pub const MESH_MAX: usize = 4;
/// Upload a relay spends per leaf: echo-free Opus submix plus forwarded video layers.
pub const PER_LEAF_KBPS: u32 = 400;
/// Hard cap of leaves per relay, whatever its uplink.
pub const MAX_LEAVES_PER_RELAY: u32 = 8;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Telemetry {
    #[serde(default)]
    pub rtt_ms: f64,
    #[serde(default)]
    pub loss_pct: f64,
    #[serde(default)]
    pub jitter_ms: f64,
    #[serde(default)]
    pub upload_kbps: f64,
    #[serde(default)]
    pub download_kbps: f64,
    #[serde(default)]
    pub cpu_cores: u32,
    #[serde(default)]
    pub is_desktop: bool,
    /// "host" | "srflx" | "prflx" | "relay" | "unknown": the local candidate type in use.
    #[serde(default)]
    pub nat_type: String,
    /// WebRTC `qualityLimitationReason`: "none" | "bandwidth" | "cpu" | "other".
    #[serde(default)]
    pub quality_limitation: String,
    /// The user explicitly allowed this device to forward other people's media.
    #[serde(default)]
    pub relay_consent: bool,
    /// The user's upload cap for forwarding, in kbit/s.
    #[serde(default)]
    pub max_relay_kbps: u32,
}

impl Telemetry {
    /// Clamp what a client reported into sane ranges.
    pub fn sanitized(mut self) -> Self {
        let fin = |v: f64, max: f64| if v.is_finite() { v.clamp(0.0, max) } else { 0.0 };
        self.rtt_ms = fin(self.rtt_ms, 10_000.0);
        self.loss_pct = fin(self.loss_pct, 100.0);
        self.jitter_ms = fin(self.jitter_ms, 10_000.0);
        self.upload_kbps = fin(self.upload_kbps, 1_000_000.0);
        self.download_kbps = fin(self.download_kbps, 1_000_000.0);
        self.cpu_cores = self.cpu_cores.min(256);
        self.max_relay_kbps = self.max_relay_kbps.min(100_000);
        self.nat_type.truncate(16);
        self.quality_limitation.truncate(16);
        self
    }

    /// Leaves this peer could serve, 0 when it may not relay at all.
    /// `sticky` loosens thresholds for a current relay so the plan does not flap.
    pub fn relay_capacity(&self, sticky: bool) -> u32 {
        let (max_rtt, max_loss, max_jitter) = if sticky { (180.0, 4.0, 50.0) } else { (120.0, 2.0, 30.0) };
        let qualified = self.relay_consent
            && self.is_desktop
            && self.cpu_cores >= 4
            && self.nat_type != "relay"
            && self.quality_limitation != "cpu"
            && self.rtt_ms <= max_rtt
            && self.loss_pct <= max_loss
            && self.jitter_ms <= max_jitter;
        if !qualified {
            return 0;
        }
        let budget = (self.max_relay_kbps as f64).min(self.upload_kbps * 0.7);
        let cap = (budget / PER_LEAF_KBPS as f64).floor() as u32;
        if cap < 2 {
            0
        } else {
            cap.min(MAX_LEAVES_PER_RELAY)
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    DirectMesh,
    HybridForward,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct TopologyPlan {
    pub epoch: u64,
    pub mode: Mode,
    /// Session anchor: the longest-present peer, kept across changes while it stays.
    pub coordinator_id: Option<String>,
    pub relay_ids: Vec<String>,
    /// leaf peer -> relay peer it connects to.
    pub leaf_assignments: BTreeMap<String, String>,
    /// leaf peer -> relay to fail over to if its relay disappears.
    pub backup_assignments: BTreeMap<String, String>,
}

impl TopologyPlan {
    pub fn empty() -> Self {
        TopologyPlan {
            epoch: 0,
            mode: Mode::DirectMesh,
            coordinator_id: None,
            relay_ids: vec![],
            leaf_assignments: BTreeMap::new(),
            backup_assignments: BTreeMap::new(),
        }
    }

    fn same_shape(&self, other: &TopologyPlan) -> bool {
        self.mode == other.mode
            && self.coordinator_id == other.coordinator_id
            && self.relay_ids == other.relay_ids
            && self.leaf_assignments == other.leaf_assignments
            && self.backup_assignments == other.backup_assignments
    }
}

#[derive(Clone, Debug)]
pub struct PeerInput {
    pub peer_id: String,
    /// Join order: smaller joined earlier.
    pub seq: u64,
    pub telemetry: Option<Telemetry>,
}

/// Plans the call. `peers` must only hold peers that are present and not
/// leaving (a leave intent is a pre-handover: the peer is planned out first).
pub fn plan(prev: &TopologyPlan, peers: &[PeerInput], one_on_one_dm: bool) -> TopologyPlan {
    let mut sorted: Vec<&PeerInput> = peers.iter().collect();
    sorted.sort_by(|a, b| a.seq.cmp(&b.seq).then(a.peer_id.cmp(&b.peer_id)));
    let present: HashSet<&str> = sorted.iter().map(|p| p.peer_id.as_str()).collect();

    let coordinator_id = prev
        .coordinator_id
        .as_deref()
        .filter(|c| present.contains(c))
        .map(str::to_owned)
        .or_else(|| sorted.first().map(|p| p.peer_id.clone()));

    let mut next = TopologyPlan { epoch: prev.epoch, coordinator_id, ..TopologyPlan::empty() };
    if !one_on_one_dm && sorted.len() > MESH_MAX {
        if let Some((relays, leaves, backups)) = hybrid(prev, &sorted) {
            next.mode = Mode::HybridForward;
            next.relay_ids = relays;
            next.leaf_assignments = leaves;
            next.backup_assignments = backups;
        }
    }
    if !next.same_shape(prev) || prev.epoch == 0 {
        next.epoch = prev.epoch + 1;
    }
    next
}

type Hybrid = (Vec<String>, BTreeMap<String, String>, BTreeMap<String, String>);

fn hybrid(prev: &TopologyPlan, sorted: &[&PeerInput]) -> Option<Hybrid> {
    let was_relay = |id: &str| prev.relay_ids.iter().any(|r| r == id);
    let mut candidates: Vec<(&PeerInput, u32)> = sorted
        .iter()
        .filter_map(|p| {
            let cap = p.telemetry.as_ref()?.relay_capacity(was_relay(&p.peer_id));
            (cap > 0).then_some((*p, cap))
        })
        .collect();
    if candidates.is_empty() {
        return None;
    }
    candidates.sort_by(|(a, ca), (b, cb)| {
        let rtt = |p: &PeerInput| p.telemetry.as_ref().map(|t| t.rtt_ms).unwrap_or(f64::MAX);
        was_relay(&b.peer_id)
            .cmp(&was_relay(&a.peer_id))
            .then(cb.cmp(ca))
            .then(rtt(a).total_cmp(&rtt(b)))
            .then(a.peer_id.cmp(&b.peer_id))
    });

    // Fewest relays whose capacity covers every remaining peer; two when possible
    // so every leaf also has a backup.
    let n = sorted.len() as u32;
    let mut chosen: Vec<(&PeerInput, u32)> = vec![];
    for c in &candidates {
        let cap: u32 = chosen.iter().map(|(_, c)| c).sum();
        let leaves = n - chosen.len() as u32;
        if cap >= leaves && chosen.len() >= 2.min(candidates.len()) {
            break;
        }
        chosen.push(*c);
    }
    let cap: u32 = chosen.iter().map(|(_, c)| c).sum();
    if cap < n - chosen.len() as u32 {
        return None; // not enough consented capacity: honest fallback to a mesh
    }
    let mut relays: Vec<String> = chosen.iter().map(|(p, _)| p.peer_id.clone()).collect();
    relays.sort();
    let capacity: BTreeMap<&str, u32> = chosen.iter().map(|(p, c)| (p.peer_id.as_str(), *c)).collect();
    let mut load: BTreeMap<&str, u32> = capacity.keys().map(|k| (*k, 0)).collect();

    let mut leaves = BTreeMap::new();
    let leaf_peers: Vec<&&PeerInput> = sorted.iter().filter(|p| !capacity.contains_key(p.peer_id.as_str())).collect();
    // Keep previous assignments first, so a change elsewhere does not move a leaf.
    for p in &leaf_peers {
        if let Some(r) = prev.leaf_assignments.get(&p.peer_id) {
            let cap = capacity.get(r.as_str()).copied().unwrap_or(0);
            if let Some(l) = load.get_mut(r.as_str()) {
                if *l < cap {
                    *l += 1;
                    leaves.insert(p.peer_id.clone(), r.clone());
                }
            }
        }
    }
    for p in &leaf_peers {
        if leaves.contains_key(&p.peer_id) {
            continue;
        }
        let best = least_loaded(&load, &capacity, None)?;
        *load.get_mut(best).unwrap() += 1;
        leaves.insert(p.peer_id.clone(), best.to_owned());
    }
    let mut backups = BTreeMap::new();
    for (leaf, relay) in &leaves {
        if let Some(b) = least_loaded(&load, &capacity, Some(relay)) {
            backups.insert(leaf.clone(), b.to_owned());
        }
    }
    Some((relays, leaves, backups))
}

fn least_loaded<'a>(load: &BTreeMap<&'a str, u32>, capacity: &BTreeMap<&'a str, u32>, except: Option<&str>) -> Option<&'a str> {
    load.iter()
        .filter(|(r, l)| Some(**r) != except && **l < capacity[*r])
        .min_by(|(ra, la), (rb, lb)| {
            let fa = **la as f64 / capacity[*ra] as f64;
            let fb = **lb as f64 / capacity[*rb] as f64;
            fa.total_cmp(&fb).then(ra.cmp(rb))
        })
        .map(|(r, _)| *r)
        .or_else(|| {
            // Backups may exceed nominal capacity: they are only used briefly on failover.
            except.and_then(|e| load.keys().find(|r| **r != e).copied())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn good() -> Telemetry {
        Telemetry {
            rtt_ms: 30.0,
            loss_pct: 0.2,
            jitter_ms: 5.0,
            upload_kbps: 20_000.0,
            download_kbps: 50_000.0,
            cpu_cores: 8,
            is_desktop: true,
            nat_type: "host".into(),
            quality_limitation: "none".into(),
            relay_consent: true,
            max_relay_kbps: 4_000,
        }
    }

    fn peers(n: usize, t: impl Fn(usize) -> Option<Telemetry>) -> Vec<PeerInput> {
        (0..n).map(|i| PeerInput { peer_id: format!("p{i:02}"), seq: i as u64, telemetry: t(i) }).collect()
    }

    fn check_loop_free(p: &TopologyPlan, n: usize) {
        let relays: HashSet<&String> = p.relay_ids.iter().collect();
        assert_eq!(relays.len() + p.leaf_assignments.len(), n, "every peer is a relay or a leaf");
        for (leaf, relay) in &p.leaf_assignments {
            assert!(!relays.contains(leaf), "a leaf is never a relay");
            assert!(relays.contains(relay), "a leaf hangs off a relay");
            if let Some(b) = p.backup_assignments.get(leaf) {
                assert_ne!(b, relay);
                assert!(relays.contains(b));
            }
        }
    }

    #[test]
    fn small_calls_and_dms_are_direct_mesh() {
        let p = plan(&TopologyPlan::empty(), &peers(4, |_| Some(good())), false);
        assert_eq!(p.mode, Mode::DirectMesh);
        assert_eq!(p.coordinator_id.as_deref(), Some("p00"));
        assert_eq!(p.epoch, 1);
        let dm = plan(&TopologyPlan::empty(), &peers(2, |_| Some(good())), true);
        assert_eq!(dm.mode, Mode::DirectMesh);
    }

    #[test]
    fn five_or_more_with_consenting_desktops_forward() {
        for n in [5usize, 10, 20] {
            let p = plan(&TopologyPlan::empty(), &peers(n, |_| Some(good())), false);
            assert_eq!(p.mode, Mode::HybridForward, "{n}");
            assert!(p.relay_ids.len() >= 2);
            check_loop_free(&p, n);
            assert_eq!(p.backup_assignments.len(), p.leaf_assignments.len());
        }
    }

    #[test]
    fn nobody_relays_without_consent_or_capability() {
        let cases: Vec<Box<dyn Fn(&mut Telemetry)>> = vec![
            Box::new(|t| t.relay_consent = false),
            Box::new(|t| t.is_desktop = false),
            Box::new(|t| t.loss_pct = 9.0),
            Box::new(|t| t.rtt_ms = 400.0),
            Box::new(|t| t.quality_limitation = "cpu".into()),
            Box::new(|t| t.nat_type = "relay".into()),
            Box::new(|t| t.max_relay_kbps = 500),
            Box::new(|t| t.cpu_cores = 2),
        ];
        for edit in cases {
            let p = plan(&TopologyPlan::empty(), &peers(8, |_| { let mut t = good(); edit(&mut t); Some(t) }), false);
            assert_eq!(p.mode, Mode::DirectMesh);
            assert!(p.relay_ids.is_empty());
        }
        let none = plan(&TopologyPlan::empty(), &peers(8, |_| None), false);
        assert_eq!(none.mode, Mode::DirectMesh);
    }

    #[test]
    fn insufficient_consented_capacity_falls_back_to_mesh() {
        // One relay able to serve two leaves cannot carry eleven others.
        let p = plan(&TopologyPlan::empty(), &peers(12, |i| {
            let mut t = good();
            if i == 0 { t.max_relay_kbps = 800 } else { t.relay_consent = false }
            Some(t)
        }), false);
        assert_eq!(p.mode, Mode::DirectMesh);
    }

    #[test]
    fn upload_cap_bounds_leaves_per_relay() {
        let p = plan(&TopologyPlan::empty(), &peers(10, |_| { let mut t = good(); t.max_relay_kbps = 1_200; Some(t) }), false);
        assert_eq!(p.mode, Mode::HybridForward);
        let mut per: BTreeMap<&String, u32> = BTreeMap::new();
        for r in p.leaf_assignments.values() {
            *per.entry(r).or_default() += 1;
        }
        assert!(per.values().all(|c| *c <= 3), "{per:?}");
        check_loop_free(&p, 10);
    }

    #[test]
    fn same_input_same_plan_and_stable_epoch() {
        let ps = peers(9, |_| Some(good()));
        let a = plan(&TopologyPlan::empty(), &ps, false);
        let b = plan(&TopologyPlan::empty(), &ps, false);
        assert_eq!(a, b);
        let again = plan(&a, &ps, false);
        assert_eq!(again.epoch, a.epoch, "nothing changed, same epoch");
    }

    #[test]
    fn relay_loss_moves_leaves_without_touching_the_rest() {
        let ps = peers(10, |_| Some(good()));
        let a = plan(&TopologyPlan::empty(), &ps, false);
        let gone = a.relay_ids[0].clone();
        let rest: Vec<PeerInput> = ps.into_iter().filter(|p| p.peer_id != gone).collect();
        let b = plan(&a, &rest, false);
        assert!(b.epoch > a.epoch);
        assert!(!b.relay_ids.contains(&gone));
        check_loop_free(&b, 9);
        // Leaves of the surviving relays stay where they were.
        for (leaf, relay) in &a.leaf_assignments {
            if *relay != gone && b.leaf_assignments.contains_key(leaf) {
                assert_eq!(&b.leaf_assignments[leaf], relay);
            }
        }
    }

    #[test]
    fn coordinator_survives_until_it_leaves() {
        let ps = peers(3, |_| None);
        let a = plan(&TopologyPlan::empty(), &ps, false);
        assert_eq!(a.coordinator_id.as_deref(), Some("p00"));
        let b = plan(&a, &ps[1..], false);
        assert_eq!(b.coordinator_id.as_deref(), Some("p01"));
        let mut late = ps[1..].to_vec();
        late.push(PeerInput { peer_id: "a-new".into(), seq: 99, telemetry: None });
        let c = plan(&b, &late, false);
        assert_eq!(c.coordinator_id.as_deref(), Some("p01"));
    }

    #[test]
    fn telemetry_is_clamped() {
        let t = Telemetry { rtt_ms: f64::NAN, loss_pct: 500.0, max_relay_kbps: u32::MAX, ..good() }.sanitized();
        assert_eq!(t.rtt_ms, 0.0);
        assert_eq!(t.loss_pct, 100.0);
        assert_eq!(t.max_relay_kbps, 100_000);
    }
}
