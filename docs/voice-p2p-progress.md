# Native voice / DMs / P2P — progress log (branch `feat/native-voice-p2p`)

Resume notes for the next session. Toolchains: `. ~/.cache/raye-dev/env.sh`.

## Verified facts (do not re-investigate)
- Baseline `cargo test --locked`: all green before this work.
- Baseline `tools/test-matrix-login.py`: passes.
- Baseline `tools/test-matrix-rooms.py`: FAILS before any change of this branch
  ("The repeat sign-in rejoined off-topic after the member left"): `matrix-sign-in.js`
  re-joins official rooms when `joined < targets` (commit c0c5a1f), and `check_grant`
  still expects PL 75 while `matrix-rooms.py` grants staff 90 / announcements 60.
  The bench is stale versus shipped behaviour.
- Cinny v4.12.8 already ships Element Call (`features/call`, `useCallEmbed`), which needs a
  LiveKit focus we do not run; Raye replaces it for call rooms (`room.isCallRoom()`).
- Cinny wraps the router in `<JotaiProvider>` without a store: engine state is exposed
  through an atom whose `onMount` subscribes to the singleton engine.
- folds icons available: Mic, MicMute, Headphone, HeadphoneMute, VideoCamera,
  VideoCameraMute, ScreenShare, Monitor, Phone, PhoneDown, VolumeHigh, VolumeMute,
  Category, Hash, HashLock, Plus, Setting, UserPlus, User...

## Design decisions
- `src/topology.rs`: pure planner (no I/O), unit-tested.
- Matrix membership verification goes through `calls::MembershipOracle`. Production
  (`AppState::new`) uses the Matrix admin API and FAILS CLOSED when no admin token is set.
  Integration tests inject a fixed-table oracle from `tests/common` via
  `AppState::with_membership` (test code only, never compiled into the binary).

## Status
- [ ] Backend (topology, permissions/meta, signaling auth, ICE/TURN, metrics, ring, group DMs)
- [ ] Provisioning voice channels
- [ ] Cinny engine + UI
- [ ] Build pipeline / QML
- [ ] Tests, E2E, screenshots, report
