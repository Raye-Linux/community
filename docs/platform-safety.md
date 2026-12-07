# Raye Safety Center — Phase A backend status

Implemented in migration `0010_platform_safety.sql`, `src/platform.rs` and the auth integration.
The proprietary Safety Center consumes these endpoints. See the client handoff for workflows
and remaining authorization work.

## Authority domains

### Platform roles

`platform_roles.role` is one of:

- `platform_owner`
- `platform_admin`
- `trust_safety`
- `support`

The owner is identified only by the immutable account UUID in `RAYE_PLATFORM_OWNER_ID`. No
username/localpart is used for ownership. The owner cannot be replaced or revoked by an API.
Owner bootstrap is operational: set the UUID before first start, deploy migration 0010, and
verify `GET /api/platform/state` with that account. Do not set it from a user-controlled ticket.

Staff assignment is owner-only (`PUT /api/platform/staff/{account_id}`); staff cannot promote
or demote themselves. Revocation is owner-only and cannot target the configured owner.

### Community roles

`community_memberships` stores `owner`, `admin`, `moderator` and `member` per community. It is
separate from `platform_roles`. The existing centrally managed community role system in
`server_roles/member_roles` remains the compatibility path for the current community and is not
a source of platform authority. The old `/api/mod/*` endpoints remain the legacy primary-community
moderation surface; a later migration should move their moderator checks to the scoped table
before multiple independent communities are enabled.

## Global sanctions

`platform_sanctions` supports:

- warning (Support and above);
- timed suspension (Trust & Safety and above);
- permanent platform ban (Platform Administrator/Owner only).

Every sanction requires a non-empty reason, prevents self-targeting, refuses equal/higher platform
roles, deletes all target sessions and sends an immediate hub close event. `Viewer`/`Member`
authentication checks active global sanctions on every endpoint, including Matrix token, calls,
media and messaging. Revocation is audit logged.

Routes:

- `GET /api/platform/state` (includes the caller’s platform role and the active staff roster for owners)
- `POST /api/platform/sanctions/{account_id}`
- `DELETE /api/platform/sanctions/id/{sanction_id}`
- `PUT|DELETE /api/platform/staff/{account_id}`
- `GET|POST /api/platform/cases`
- `GET /api/platform/reports`, `POST /api/platform/reports/{id}`
- `GET|POST /api/platform/appeals`

## Cases, appeals and audit

`moderation_cases` has platform/community scope, target, severity, assignment, evidence and
status. `moderation_appeals` allows a sanctioned target to submit a statement; Trust & Safety
can list the queue. Reports reuse existing `reports` rows but platform staff access them through
separate `/api/platform/reports` handlers.

Existing `mod_log` rows now include `scope`, `case_id` and `permission_scope`. A PostgreSQL
`BEFORE UPDATE OR DELETE` trigger rejects mutations. This is append-only against application DML;
infrastructure/database superusers can still bypass it. That is the actual guarantee, not an
absolute immutability claim.

Platform records never contain private Matrix keys, recovery keys or decrypted encrypted message
content. Evidence is voluntary and must be submitted by the user or by an authorized message
report flow.

## Verification

`tests/platform.rs` verifies:

- a community administrator cannot access platform state or global sanctions;
- Trust & Safety can suspend but cannot permanently ban;
- support cannot sanction;
- the owner cannot self-promote or self-sanction;
- owner staff assignment works;
- global sanction deletion of sessions makes the old cookie unauthorized;
- platform audit records reject `UPDATE` and `DELETE`.

All backend tests pass (62 tests after this phase).

## Not yet implemented

- community-scoped kick/ban/timeout/warning endpoints replacing the legacy primary-community
  moderation surface;
- application/appeal decision UI and staff program workflows;
- stronger reauthentication for owner actions;
- production deployment of `RAYE_PLATFORM_OWNER_ID`.
