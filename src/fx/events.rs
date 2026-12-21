//! Events (engine/events.rs and EngineCtx::handle_event).
//!
//! Each character keeps a list of registered (event, caller) entries, each
//! with its actions in registration order (one flat list), and a bitmask of
//! the events it subscribes to, so an emission nobody listens to costs one
//! bit test.
//! Actions run synchronously at the emission point, like upstream.

use std::collections::HashMap;

use crate::utils::geometry::Coord;

use super::{At, Engine, FxBuild, Hooks, Name, NONE};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Event {
    SegmentEntered,
    SegmentExited,
    PathActivated,
    PathComplete,
    PathHolding,
    SceneActivated,
    SceneComplete,
}

impl Event {
    #[inline]
    fn bit(self) -> u8 {
        1 << (self as u8)
    }
}

/// A waypoint as an event key: equal by value (coordinate, name and bezier
/// controls), like the old engine's WaypointKey. Bezier control lists are
/// interned, so equal controls have equal ids.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WaypointKey {
    pub coord: Coord,
    pub name: Name,
    /// Interned bezier control list, NONE when there is none.
    pub bezier: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Caller {
    Scene(Name),
    Path(Name),
    Waypoint(WaypointKey),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Action {
    ActivatePath(Name),
    ActivateScene(Name),
    DeactivatePath(Option<Name>),
    DeactivateScene(Option<Name>),
    ResetAppearance,
    SetLayer(i32),
    SetCoordinate(Coord),
    /// The effect's Hooks::callback with (id, arg).
    Callback(u32, i64),
}

/// What lookup and dispatch touch (4 entries per cache line).
#[derive(Clone, Copy)]
#[repr(C)]
struct Entry {
    /// (event, caller kind, caller name) in one word: a named caller's
    /// entry matches on it alone, a waypoint's also on `EntryCold::caller`.
    key: u64,
    next: u32,
    /// First action in registration order: a list through `ActionNode::next`.
    first: u32,
}

/// What only registration and waypoint matching touch.
struct EntryCold {
    /// The character's last entry (kept in its first entry only).
    tail: u32,
    last: u32,
    caller: Caller,
}

/// Entry::key.
#[inline(always)]
fn entry_key(event: Event, caller: Caller) -> u64 {
    let (kind, name) = match caller {
        Caller::Scene(name) => (0, name),
        Caller::Path(name) => (1, name),
        Caller::Waypoint(w) => (2, w.name),
    };
    event as u64 | kind << 8 | (name.0 as u64) << 32
}

/// Action stored in an `ActionNode`: carries resolved `(target, head)` inline
/// for `ActivatePath` and `ActivateScene` without growing `ActionNode` past 32
/// bytes (still fits inside the 16-byte payload of `SetCoordinate`/`Callback`).
#[derive(Clone, Copy)]
enum StoredAction {
    ActivatePath { name: Name, target: u32, head: u32 },
    ActivateScene { name: Name, target: u32, head: u32 },
    DeactivatePath(Option<Name>),
    DeactivateScene(Option<Name>),
    ResetAppearance,
    SetLayer(i32),
    SetCoordinate(Coord),
    Callback(u32, i64),
}

impl StoredAction {
    #[inline]
    fn matches(&self, action: Action) -> bool {
        match (*self, action) {
            (StoredAction::ActivatePath { name: a, .. }, Action::ActivatePath(b)) => a == b,
            (StoredAction::ActivateScene { name: a, .. }, Action::ActivateScene(b)) => a == b,
            (StoredAction::DeactivatePath(a), Action::DeactivatePath(b)) => a == b,
            (StoredAction::DeactivateScene(a), Action::DeactivateScene(b)) => a == b,
            (StoredAction::ResetAppearance, Action::ResetAppearance) => true,
            (StoredAction::SetLayer(a), Action::SetLayer(b)) => a == b,
            (StoredAction::SetCoordinate(a), Action::SetCoordinate(b)) => a == b,
            (StoredAction::Callback(a0, a1), Action::Callback(b0, b1)) => a0 == b0 && a1 == b1,
            _ => false,
        }
    }
}

struct ActionNode {
    action: StoredAction,
    next: u32,
}

const _: () = assert!(std::mem::size_of::<ActionNode>() <= 32);

#[derive(Default)]
pub struct EventStore {
    entries: Vec<Entry>,
    cold: Vec<EntryCold>,
    actions: Vec<ActionNode>,
}

impl Engine {
    #[inline]
    pub fn observes(&self, slot: u32, event: Event) -> bool {
        self.ch.subs[slot as usize] & event.bit() != 0
    }

    #[inline]
    fn event_entry(&self, slot: u32, event: Event, caller: Caller) -> Option<u32> {
        let key = entry_key(event, caller);
        let waypoint = matches!(caller, Caller::Waypoint(_));
        let mut e = self.ch.events[slot as usize];
        while e != NONE {
            let entry = self.events.entries.at(e);
            if entry.key == key && (!waypoint || self.events.cold.at(e).caller == caller) {
                return Some(e);
            }
            e = entry.next;
        }
        None
    }

    /// EventHandler.register_event: callers and targets that name a path or
    /// scene must exist, and an identical registration is an error.
    pub fn register_event(
        &mut self,
        slot: u32,
        event: Event,
        caller: Caller,
        action: Action,
    ) -> Result<(), String> {
        match caller {
            Caller::Path(name) if self.path_find(slot, name).is_none() => {
                return Err(format!("path not found: {}", self.names.to_string(name)));
            }
            Caller::Scene(name) if self.scene_find(slot, name).is_none() => {
                return Err(format!("scene not found: {}", self.names.to_string(name)));
            }
            _ => {}
        }
        let stored = match action {
            Action::ActivatePath(name) => {
                let Some(target) = self.path_find(slot, name) else {
                    return Err(format!("path not found: {}", self.names.to_string(name)));
                };
                StoredAction::ActivatePath {
                    name,
                    target,
                    head: self.ch.paths[slot as usize],
                }
            }
            Action::DeactivatePath(name) => {
                if let Some(n) = name {
                    if self.path_find(slot, n).is_none() {
                        return Err(format!("path not found: {}", self.names.to_string(n)));
                    }
                }
                StoredAction::DeactivatePath(name)
            }
            Action::ActivateScene(name) => {
                let Some(target) = self.scene_find(slot, name) else {
                    return Err(format!("scene not found: {}", self.names.to_string(name)));
                };
                StoredAction::ActivateScene {
                    name,
                    target,
                    head: self.ch.scenes[slot as usize],
                }
            }
            Action::DeactivateScene(name) => {
                if let Some(n) = name {
                    if self.scene_find(slot, n).is_none() {
                        return Err(format!("scene not found: {}", self.names.to_string(n)));
                    }
                }
                StoredAction::DeactivateScene(name)
            }
            Action::ResetAppearance => StoredAction::ResetAppearance,
            Action::SetLayer(layer) => StoredAction::SetLayer(layer),
            Action::SetCoordinate(coord) => StoredAction::SetCoordinate(coord),
            Action::Callback(id, arg) => StoredAction::Callback(id, arg),
        };
        self.register_event_resolved(slot, event, caller, action, stored)
    }

    fn register_event_resolved(
        &mut self,
        slot: u32,
        event: Event,
        caller: Caller,
        action: Action,
        stored: StoredAction,
    ) -> Result<(), String> {
        let node = self.events.actions.len() as u32;
        match self.event_entry(slot, event, caller) {
            Some(e) => {
                let mut a = self.events.entries[e as usize].first;
                while a != NONE {
                    if self.events.actions[a as usize].action.matches(action) {
                        return Err(format!(
                            "duplicate event registration: {:?} {:?}",
                            (event, caller),
                            action
                        ));
                    }
                    a = self.events.actions[a as usize].next;
                }
                self.events.actions.push(ActionNode {
                    action: stored,
                    next: NONE,
                });
                let cold = &mut self.events.cold[e as usize];
                self.events.actions[cold.last as usize].next = node;
                cold.last = node;
            }
            None => {
                self.events.actions.push(ActionNode {
                    action: stored,
                    next: NONE,
                });
                let id = self.events.entries.len() as u32;
                let key = entry_key(event, caller);
                self.events.entries.push(Entry {
                    key,
                    next: NONE,
                    first: node,
                });
                self.events.cold.push(EntryCold {
                    tail: id,
                    last: node,
                    caller,
                });
                // append, keeping registration order
                let list_head = self.ch.events[slot as usize];
                if list_head == NONE {
                    self.ch.events[slot as usize] = id;
                } else {
                    let tail =
                        std::mem::replace(&mut self.events.cold[list_head as usize].tail, id);
                    self.events.entries[tail as usize].next = id;
                }
            }
        }
        self.ch.subs[slot as usize] |= event.bit();
        Ok(())
    }

    /// Execute every action registered for (event, caller), in registration
    /// order, inline. The list is re-read per action: a callback may add to it.
    pub fn handle_event(&mut self, hooks: &mut dyn Hooks, slot: u32, event: Event, caller: Caller) {
        if !self.observes(slot, event) {
            return;
        }
        let Some(entry) = self.event_entry(slot, event, caller) else {
            return;
        };
        let mut a = self.events.entries.at(entry).first;
        while a != NONE {
            match self.events.actions.at(a).action {
                StoredAction::ActivatePath { name, target, head } => {
                    let path = if *self.ch.paths.at(slot) == head {
                        target
                    } else {
                        self.path_find(slot, name)
                            .expect("activate_path: path not found")
                    };
                    self.activate_path(hooks, slot, path);
                }
                StoredAction::ActivateScene { name, target, head } => {
                    if *self.ch.scenes.at(slot) == head {
                        self.activate_scene(hooks, slot, target);
                    } else {
                        self.activate_scene_name(hooks, slot, name);
                    }
                }
                StoredAction::DeactivatePath(name) => self.deactivate_path(slot, name),
                StoredAction::DeactivateScene(name) => self.deactivate_scene(slot, name),
                StoredAction::ResetAppearance => self.reset_appearance(slot),
                StoredAction::SetLayer(layer) => self.set_layer(slot, layer),
                StoredAction::SetCoordinate(coord) => self.set_coordinate(slot, coord),
                StoredAction::Callback(id, arg) => {
                    self.motion_settle();
                    self.motion_epoch = self.motion_epoch.wrapping_add(1);
                    hooks.callback(self, slot, id, arg)
                }
            }
            a = self.events.actions.at(a).next;
        }
    }

    /// Drop every registration of the character.
    pub fn event_clear(&mut self, slot: u32) {
        self.ch.events[slot as usize] = NONE;
        self.ch.subs[slot as usize] = 0;
    }

    /// Motion.chain_paths.
    pub fn chain_paths(&mut self, slot: u32, paths: &[Name], looping: bool) -> Result<(), String> {
        let n = paths.len();
        if n < 2 {
            return Ok(());
        }
        let head = self.ch.paths[slot as usize];
        const STACK_LEN: usize = 64;
        let mut stack = [NONE; STACK_LEN];
        let mut heap = Vec::new();
        let ids: &mut [u32] = if n <= STACK_LEN {
            &mut stack[..n]
        } else {
            heap.resize(n, NONE);
            &mut heap
        };
        if n <= STACK_LEN {
            let mut unresolved = n;
            let mut seq = 0usize;
            let mut p = head;
            while p != NONE && unresolved > 0 {
                let rec = &self.paths.recs[p as usize];
                let name = rec.name;
                if seq < n && paths[seq] == name && ids[seq] == NONE {
                    ids[seq] = p;
                    seq += 1;
                    unresolved -= 1;
                } else {
                    for (id, &want) in ids.iter_mut().zip(paths) {
                        if *id == NONE && want == name {
                            *id = p;
                            unresolved -= 1;
                        }
                    }
                }
                p = rec.next;
            }
            if unresolved > 0 {
                // Only reached if a path is missing or `paths` repeated a name
                // that took the sequential fast path above.
                for i in 0..n {
                    if ids[i] == NONE {
                        let want = paths[i];
                        if let Some(found) = paths
                            .iter()
                            .zip(ids.iter())
                            .find_map(|(&w, &id)| (w == want && id != NONE).then_some(id))
                        {
                            ids[i] = found;
                        }
                    }
                }
            }
        } else {
            let mut map: HashMap<Name, u32, FxBuild> = HashMap::default();
            let mut p = head;
            while p != NONE {
                let rec = &self.paths.recs[p as usize];
                map.insert(rec.name, p);
                p = rec.next;
            }
            for (id, &want) in ids.iter_mut().zip(paths) {
                if let Some(&p) = map.get(&want) {
                    *id = p;
                }
            }
        }
        for (pair, id_pair) in paths.windows(2).zip(ids.windows(2)) {
            if id_pair[0] == NONE {
                return Err(format!("path not found: {}", self.names.to_string(pair[0])));
            }
            if id_pair[1] == NONE {
                return Err(format!("path not found: {}", self.names.to_string(pair[1])));
            }
            self.register_event_resolved(
                slot,
                Event::PathComplete,
                Caller::Path(pair[0]),
                Action::ActivatePath(pair[1]),
                StoredAction::ActivatePath {
                    name: pair[1],
                    target: id_pair[1],
                    head,
                },
            )?;
        }
        if looping {
            self.register_event_resolved(
                slot,
                Event::PathComplete,
                Caller::Path(paths[n - 1]),
                Action::ActivatePath(paths[0]),
                StoredAction::ActivatePath {
                    name: paths[0],
                    target: ids[0],
                    head,
                },
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::ctx::Clock;
    use crate::engine::terminal::TerminalConfig;
    use crate::utils::rng::Rng;

    struct NoHooks;
    impl Hooks for NoHooks {}

    struct RecordHooks(Vec<u32>);
    impl Hooks for RecordHooks {
        fn callback(&mut self, _engine: &mut Engine, _slot: u32, id: u32, _arg: i64) {
            self.0.push(id);
        }
    }

    fn test_engine() -> (Engine, u32) {
        let config = TerminalConfig {
            ignore_terminal_dimensions: true,
            ..TerminalConfig::default()
        };
        let engine = Engine::new(
            "A",
            config,
            Rng::seeded(0),
            Clock::virtual_with_frame_rate(60),
        )
        .unwrap();
        let slot = engine.input_chars[0];
        (engine, slot)
    }

    fn add_path(e: &mut Engine, slot: u32, label: &str) -> (Name, u32) {
        let name = e.name(label);
        let id = e.path_new(slot, 1.0, None, None, 0, false, name).unwrap();
        e.path_new_waypoint(id, Coord::new(1, 1), None, Name::NONE)
            .unwrap();
        (name, id)
    }

    fn add_scene(e: &mut Engine, slot: u32, label: &str) -> (Name, u32) {
        let name = e.name(label);
        let id = e.scene_new(slot, name, false, None, None);
        let sym = e.sym("A");
        e.add_frame(id, sym, 1, None, 0).unwrap();
        (name, id)
    }

    #[test]
    fn chain_paths_stack_and_heap_branches() {
        for len in [64usize, 65] {
            // Non-looping
            let (mut e, slot) = test_engine();
            let mut names = Vec::with_capacity(len);
            let mut ids = Vec::with_capacity(len);
            for i in 0..len {
                let (name, id) = add_path(&mut e, slot, &format!("p{i}"));
                names.push(name);
                ids.push(id);
            }
            e.chain_paths(slot, &names, false).unwrap();
            let mut hooks = NoHooks;
            for i in 0..len - 1 {
                e.handle_event(&mut hooks, slot, Event::PathComplete, Caller::Path(names[i]));
                assert_eq!(e.ch.path[slot as usize], ids[i + 1]);
            }
            e.deactivate_path(slot, None);
            e.handle_event(
                &mut hooks,
                slot,
                Event::PathComplete,
                Caller::Path(names[len - 1]),
            );
            assert_eq!(e.ch.path[slot as usize], NONE);

            // Looping
            let (mut e, slot) = test_engine();
            let mut names = Vec::with_capacity(len);
            let mut ids = Vec::with_capacity(len);
            for i in 0..len {
                let (name, id) = add_path(&mut e, slot, &format!("p{i}"));
                names.push(name);
                ids.push(id);
            }
            e.chain_paths(slot, &names, true).unwrap();
            for i in 0..len {
                e.handle_event(&mut hooks, slot, Event::PathComplete, Caller::Path(names[i]));
                assert_eq!(e.ch.path[slot as usize], ids[(i + 1) % len]);
            }
        }
    }

    #[test]
    fn chain_paths_out_of_order_and_repeated() {
        // Out-of-order names with looping
        let (mut e, slot) = test_engine();
        let (p0, id0) = add_path(&mut e, slot, "p0");
        let (p1, id1) = add_path(&mut e, slot, "p1");
        let (p2, id2) = add_path(&mut e, slot, "p2");
        let (p3, id3) = add_path(&mut e, slot, "p3");
        e.chain_paths(slot, &[p2, p0, p3, p1], true).unwrap();
        let mut hooks = NoHooks;
        for (from, expected) in [(p2, id0), (p0, id3), (p3, id1), (p1, id2)] {
            e.handle_event(&mut hooks, slot, Event::PathComplete, Caller::Path(from));
            assert_eq!(e.ch.path[slot as usize], expected);
        }

        // Repeated path name without duplicating any (caller, action) pair
        let (mut e, slot) = test_engine();
        let (p0, id0) = add_path(&mut e, slot, "p0");
        let (p1, _id1) = add_path(&mut e, slot, "p1");
        let (p2, id2) = add_path(&mut e, slot, "p2");
        let (p3, id3) = add_path(&mut e, slot, "p3");
        e.register_event(slot, Event::PathActivated, Caller::Path(p1), Action::Callback(1, 0))
            .unwrap();
        e.register_event(slot, Event::PathActivated, Caller::Path(p3), Action::Callback(3, 0))
            .unwrap();
        e.chain_paths(slot, &[p0, p1, p2, p0, p3], false).unwrap();
        let mut rec = RecordHooks(Vec::new());
        e.handle_event(&mut rec, slot, Event::PathComplete, Caller::Path(p1));
        assert_eq!(e.ch.path[slot as usize], id2);
        e.handle_event(&mut rec, slot, Event::PathComplete, Caller::Path(p2));
        assert_eq!(e.ch.path[slot as usize], id0);
        e.handle_event(&mut rec, slot, Event::PathComplete, Caller::Path(p0));
        assert_eq!(e.ch.path[slot as usize], id3);
        assert_eq!(rec.0, vec![1, 3]);

        // Duplicate (caller, action) pair returns error and preserves earlier registrations
        let (mut e, slot) = test_engine();
        let (p0, id0) = add_path(&mut e, slot, "p0");
        let (p1, id1) = add_path(&mut e, slot, "p1");
        let err = e.chain_paths(slot, &[p0, p1, p0, p1], false).unwrap_err();
        assert!(
            err.starts_with("duplicate event registration:"),
            "unexpected error: {err}"
        );
        e.handle_event(&mut hooks, slot, Event::PathComplete, Caller::Path(p0));
        assert_eq!(e.ch.path[slot as usize], id1);
        e.handle_event(&mut hooks, slot, Event::PathComplete, Caller::Path(p1));
        assert_eq!(e.ch.path[slot as usize], id0);
    }

    #[test]
    fn chain_paths_missing_preserves_prior_registrations() {
        let mut hooks = NoHooks;

        // Stack branch (<= 64): missing after valid pair preserves p0 -> p1
        let (mut e, slot) = test_engine();
        let (p0, _id0) = add_path(&mut e, slot, "p0");
        let (p1, id1) = add_path(&mut e, slot, "p1");
        let missing = e.name("missing");
        let err = e.chain_paths(slot, &[p0, p1, missing], false).unwrap_err();
        assert_eq!(err, "path not found: missing");
        e.handle_event(&mut hooks, slot, Event::PathComplete, Caller::Path(p0));
        assert_eq!(e.ch.path[slot as usize], id1);
        assert!(e
            .event_entry(slot, Event::PathComplete, Caller::Path(p1))
            .is_none());

        // Caller is validated before action when both are missing
        let missing_a = e.name("missing_a");
        let missing_b = e.name("missing_b");
        let err = e
            .chain_paths(slot, &[missing_a, missing_b], false)
            .unwrap_err();
        assert_eq!(err, "path not found: missing_a");

        // Heap branch (> 64): 64 valid paths followed by a missing 65th
        let (mut e, slot) = test_engine();
        let mut names = Vec::with_capacity(65);
        let mut ids = Vec::with_capacity(64);
        for i in 0..64 {
            let (name, id) = add_path(&mut e, slot, &format!("p{i}"));
            names.push(name);
            ids.push(id);
        }
        let missing = e.name("missing64");
        names.push(missing);
        let err = e.chain_paths(slot, &names, false).unwrap_err();
        assert_eq!(err, "path not found: missing64");
        e.handle_event(&mut hooks, slot, Event::PathComplete, Caller::Path(names[0]));
        assert_eq!(e.ch.path[slot as usize], ids[1]);
        e.handle_event(&mut hooks, slot, Event::PathComplete, Caller::Path(names[62]));
        assert_eq!(e.ch.path[slot as usize], ids[63]);
        assert!(e
            .event_entry(slot, Event::PathComplete, Caller::Path(names[63]))
            .is_none());
    }

    #[test]
    fn cached_action_dispatch_and_clear_fallback() {
        let (mut e, slot) = test_engine();
        let (p0, _id_p0) = add_path(&mut e, slot, "p0");
        let (p1, id_p1) = add_path(&mut e, slot, "p1");
        let (s0, _id_s0) = add_scene(&mut e, slot, "s0");
        let (s1, id_s1) = add_scene(&mut e, slot, "s1");

        e.register_event(slot, Event::PathComplete, Caller::Path(p0), Action::ActivatePath(p1))
            .unwrap();
        e.register_event(
            slot,
            Event::SceneComplete,
            Caller::Scene(s0),
            Action::ActivateScene(s1),
        )
        .unwrap();

        let mut hooks = NoHooks;
        e.handle_event(&mut hooks, slot, Event::PathComplete, Caller::Path(p0));
        assert_eq!(e.ch.path[slot as usize], id_p1);
        e.handle_event(&mut hooks, slot, Event::SceneComplete, Caller::Scene(s0));
        assert_eq!(e.active_scene(slot), id_s1);

        // Clearing and recreating paths/scenes invalidates the cached head and falls back by name
        e.paths_clear(slot);
        let (_p1_new, new_id_p1) = add_path(&mut e, slot, "p1");
        assert_ne!(new_id_p1, id_p1);
        e.scenes_clear(slot);
        let (_s1_new, new_id_s1) = add_scene(&mut e, slot, "s1");
        assert_ne!(new_id_s1, id_s1);

        e.handle_event(&mut hooks, slot, Event::PathComplete, Caller::Path(p0));
        assert_eq!(e.ch.path[slot as usize], new_id_p1);
        e.handle_event(&mut hooks, slot, Event::SceneComplete, Caller::Scene(s0));
        assert_eq!(e.active_scene(slot), new_id_s1);
    }
}
