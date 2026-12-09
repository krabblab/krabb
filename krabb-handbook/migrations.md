# Home Migrations

How Krabb upgrades the data in `KRABB_HOME`. [Storage](../krabb-docs/storage.md) covers the
layout, retention, and custom paths.

## Table Of Contents

- [Schema Steps](#schema-steps)
- [Legacy State](#legacy-state)
- [Offline Migration](#offline-migration)

## Schema Steps

`schema.json` records the home schema. It is versioned apart from the application and the
plugin protocol, and a home without it is schema 0.

`krabb-migrations` holds an ordered registry, in which step `n` migrates schema `n` to
`n + 1`, so skipped releases run every intermediate step.

1. Each path the pending steps declare is copied to `.migration/` and verified byte for byte.
2. The `.migration.json` journal is committed.
3. The steps run. The daemon and every command that takes exclusive ownership of the state
   apply pending steps first.

| Situation | What Krabb Does |
| --- | --- |
| A step fails, or an interruption left a journal | Restores the recovery point before state is opened. |
| The home has a newer or unreadable schema | Refuses it before changing anything. `version`, `completion`, `service`, and `init --force` stay available. |

## Legacy State

- Existing root channel state, `krabb.db`, and `media/` stay usable until an offline migration
  moves them. New installations use the current layout.
- IPC clients can connect to a legacy daemon.
- The new daemon also acquires an existing legacy `daemon.lock`, to prevent concurrent
  writers. That legacy lock inode may stay at the root after migration.
- Metadata and plugin transaction locks stay beside the state they protect.

## Offline Migration

An offline migration must:

1. Lock both daemon locations and plugin and metadata state.
2. Reject conflicts between old and new state.
3. Back up the original data.
4. Update attachment references.
5. Publish newly hashed immutable records before the catalog references them.

> [!WARNING]
> An offline migration must never edit hash-named records in place.

- An interrupted migration leaves `.migration.json`, and the next exclusive owner restores the
  recovery point before opening state.
- Keep backups until you have checked chats, pending deliveries, memory, and schedules.
