# Raye Plus, Sparks, badges and storage: status and design

Legend: **done** = implemented and covered by tests. **UI** = visible in the client.
**planned** = designed here, not built.

## Plans and entitlements — done, UI

- `src/entitlements.rs`, `migrations/0008_entitlements.sql`. The server computes the tier and
  limits; the client only displays them (`GET /api/me/entitlements`, `GET /api/plans`).
- Everyone is on Free. A Raye Plus period is a `subscriptions` row, written by a server
  administrator for development, testing or a gift (`POST /api/admin/accounts/{id}/plus`). No
  one can grant themselves anything, administrators included. There is no billing and no
  payment data. `"purchase": "unavailable"` is returned and stated in the UI.
- Limits are configurable with `RAYE_COMMUNITY_TIER_LIMITS` (partial JSON per tier). Defaults:

| | Free | Plus |
|---|---|---|
| Upload | 250 MB | 5 GB |
| Storage quota | 2 GB | 25 GB |
| Screen share cap | 1080p60 | source (native) |
| Sparks | 0 | 2 |
| Animated avatar/banner, decorations, effects, profile colors, extra themes, custom emoji | no | yes (flags only) |

- Enforced today: the call server caps each person's stream preset at
  min(channel cap, plan cap) in the `welcome` message. Media flows peer to peer, so the
  encoder setting is applied by the client; the server cannot inspect P2P media. That is a
  limit of the architecture, not a gap.
- Not enforced yet (planned): upload size per plan at the media proxy (`deploy/media_proxy.py`,
  nginx `client_max_body_size` is 100 MB today), storage quotas, and the cosmetic flags (the
  features themselves do not exist yet).
- Grace period: `RAYE_COMMUNITY_PLUS_GRACE_DAYS` (3). Prices shown:
  `RAYE_COMMUNITY_PLUS_PRICES` (`CAD 4.99/month,CAD 49.99/year`).
- Future payment provider: a separate service writes `subscriptions` rows (`source = 'provider'`).
  The communication engine never calls it (see `docs/licensing.md`).

## Badges — done, UI (profile popover, Raye Plus page)

- 12 badges with original 16 px vector marks (`features/raye-voice/Badges.tsx`).
- Stored badges are awarded and revoked by administrators. Self-award is refused, as are
  derived badges and levels above `max_level`. Expiry is supported.
- Derived badges come from state and are never stored as owned: Raye Plus, with milestone level
  1/3/6/12/24/36/60 months of continuous membership (a gap within the grace period does not
  break a run); Spark Supporter.
- Launch badges: Early Member if the account was created before
  `RAYE_COMMUNITY_EARLY_MEMBER_UNTIL`. Early Supporter if a non-development Plus period started
  before `RAYE_COMMUNITY_EARLY_SUPPORTER_UNTIL`. Awarded at sign-in and kept permanently.
- Owners can hide or show their badges (`PUT /api/me/badges/{id}`).
- Planned: a badge management screen in server settings. Today administrators use the API.

## Raye Sparks — done, UI (server menu, Raye Plus page, server settings switch)

- Communities must be registered by an administrator (`PUT /api/admin/communities/{id}`, a
  switch in Server Settings › Overview).
- Allocation is serialized per account (row lock), so parallel requests cannot exceed the plan.
  The test fires 4 in parallel; exactly 2 succeed.
- Taking a Spark back needs the cooldown to have passed (`RAYE_COMMUNITY_SPARK_COOLDOWN_DAYS`, 7).
- Only Sparks of currently entitled members count. Cancellation or expiry stops them counting
  without deleting history, and renewal restores them.
- Levels: `RAYE_COMMUNITY_SPARK_LEVELS` (`2,7,14,30`). Sparks never grant permissions; they are
  not read by any authorization code.
- Planned: the per-level perks themselves (animated community icon, banner, extra emoji slots).
  The level is computed, but no perk is unlocked yet.

## Storage and large files — planned

Budget of the initial 2 TB volume, to be configurable:

| Use | Size |
|---|---|
| Persistent attachments | 1,300 GB |
| Images, videos, previews | 200 GB |
| Databases | 100 GB |
| Temporary uploads and caches | 100 GB |
| Operational reserve | 300 GB |

Backups go on separate storage.

Design:

1. Uploads go through the existing media proxy, which becomes chunked and resumable (a tus-style
   offset protocol). Memory stays bounded: chunks are streamed to disk and never buffered whole.
2. Before accepting a file, reserve quota atomically: `UPDATE ... SET reserved = reserved + $size
   WHERE used + reserved + $size <= quota`. Release on completion or failure; expired
   reservations are reclaimed by the existing media GC timer.
3. Each chunk is verified with SHA-256, and the whole file is verified at the end.
4. Optional client-side compression before encryption:
   - zstd for compressible files;
   - lossless WebP/AVIF only when it is smaller;
   - lossy transcoding (AV1/WebP) only when the person chooses it.

   Already-compressed files are stored as is and counted at full size.
5. Per-account accounting table, orphan sweep (files no longer referenced by any event) and
   temporary-file expiry. Persistent files are never deleted silently.
6. Large temporary P2P transfers over the call data channel when both people are online,
   labelled as temporary in the UI and distinct from stored attachments.

## Premium streaming — partly done

- The client already has presets up to `4k30` and `source`, clamped by the channel and now by
  the plan.
- Planned:
  - 1080p120, 1440p120, 4K60 and 4K120 presets;
  - an AV1 → VP9 → H.264 preference order based on `RTCRtpSender.getCapabilities` and
    `MediaCapabilities.encodingInfo`;
  - capture and encode probing before offering a preset, so high presets are only shown when
    they can really be met.

  No preset is offered unless the hardware and network actually sustain it.

## Attachment lifecycle (Raye Flow storage): done, server side

`src/media.rs`, `migrations/0009_media_lifecycle.sql`, `tests/media.rs` (3 tests; quota lock and
reference ownership verified failing when disabled).

- **Reserve → commit → reference.** Clients reserve bytes before uploading. The per-file plan
  limit and the storage quota are checked under a row lock, so parallel reservations cannot
  overshoot. The commit records the stored size (never more than reserved). Each message using
  the file adds a reference, which needs membership of the room.
- **Deletion.** Redacting a message drops its references; only the person who recorded a
  reference, or a server administrator, may drop it. When the last reference goes, the object
  stays recoverable for `RAYE_MEDIA_RETENTION_MINUTES` (24 h), then becomes `deleted`.
  - A deleted object stops counting against the quota and stops being served: nginx
    `auth_request` on downloads and thumbnails, in `deploy/nginx-matrix.conf`.
  - It cannot be referenced again (409).
  - Media shared by another message survives.
- **Abandoned uploads.** Expired reservations and committed files that were never sent
  (`RAYE_MEDIA_UNREFERENCED_MINUTES`, 30) are collected automatically.
- **Race safety.** Adding a reference locks the row and pushes its deadline. Collection is one
  `UPDATE … WHERE expires_at < now()`, which Postgres re-checks on the locked row.
- **Storage executor.** `POST /api/storage/collect` lists files to purge and
  `POST /api/storage/purged` confirms them. Both use the bearer `RAYE_MEDIA_EXECUTOR_TOKEN`,
  which must be at least 32 characters; without it the endpoints are disabled.
- **Encrypted rooms.** The object is the ciphertext; the server never has the keys.

Limitations (not done):

- The physical file purge is not wired. Removing a file from Tuwunel's media store needs its
  media-delete admin interface, which has not been verified. Until then, deleted objects are
  inaccessible and free in quota, but their bytes stay on disk.
- `deploy/media_gc.py` still evicts the oldest files when the media volume passes 90 % of its
  cap, **including files still referenced**. That contradicts the lifecycle rules. Proposal:
  replace eviction with the executor purge list, and alert when the disk is full. This needs
  approval, because it changes production behavior.
- `deploy/media_proxy.py` buffers whole uploads in memory, re-encodes images and videos lossily,
  and is capped at 100 MB by nginx. 5 GB uploads need a streaming, resumable upload path
  (chunks from `native/flow`, tus-style offsets) before the cap can rise. Not done.
- Copies already downloaded by recipients, and P2P transfers (never stored on the server), are
  outside server-side deletion.
- Browsers may keep cached media until they restart; the client drops its object URLs on reload.
