# Role and badge display order

Raye Community separates **permissions** (`role`, from the Raye account) from **display chips** (the union of `role` and account `badges`).

## Canonical display order (highest to lowest)

Defined in `web/app.js` (`DISPLAY_ORDER`) and enforced by `web/roles.test.js`:

| Priority | Canonical ID | Absorbed badge alias | English label | French label | Chip class |
|---|---|---|---|---|---|
| 1 | `admin` | — | Admin | Admin | `.role.admin` |
| 2 | `staff` | `raye-team` | Raye Team | Raye Team | `.role.staff` |
| 3 | `moderator` | `moderator` | Moderator | Modérateur | `.role.moderator` |
| 4 | `developer` | — | Developer | Développeur | `.badge.developer` |
| 5 | `designer` | — | Designer | Designer | `.badge.designer` |
| 6 | `translator` | — | Translator | Traducteur | `.badge.translator` |
| 7 | `og-tester` | — | OG Tester | Testeur de la première heure | `.badge.og-tester` |
| 8 | `beta-tester` | — | Beta tester | Testeur bêta | `.badge.beta-tester` |
| 9 | `member` | — | Member | Membre | *(none beside name)* |

## Display rules

1. **Beside a name (message headers and the sidebar footer):** show **at most one chip** — the single highest entry from `DISPLAY_ORDER` that the person holds. A plain `member` with no badges shows no chip.
2. **Opened profile (`userCard`):** show **every distinct** role and badge the person holds, ordered from highest to lowest according to `DISPLAY_ORDER`. A plain `member` with no chips shows `Member` / `Membre` in the profile subtitle.
3. **Deduplication:** `role: "staff"` and badge `"raye-team"` collapse into a single `staff` (`Raye Team`) chip. `role: "moderator"` and badge `"moderator"` collapse into a single `moderator` chip. The same label never appears twice.
4. **Permissions are never derived from badges:** moderation controls and read-only channel access check `role` (`RANK`) only. Unknown badge identifiers are ignored.
