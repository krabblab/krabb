//! Leases, the outbox queue, acknowledgements, retries, and seen-message records.

use super::*;

pub(super) fn lease(
    db: &Connection,
    params: &serde_json::Value,
) -> krabb_core::Result<serde_json::Value> {
    let name = params["name"]
        .as_str()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| krabb_core::Error::Denied("lease.name is required.".into()))?;

    let owner = params["owner"]
        .as_str()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| krabb_core::Error::Denied("lease.owner is required.".into()))?;

    // TTL is in seconds; 86,400 seconds is 24 hours.
    let ttl = params["ttl"].as_u64().unwrap_or(30).clamp(1, 86_400) as i64;
    let expires = now() + ttl;

    let count = db
        .execute(
            "INSERT INTO lease(name, owner, expires) VALUES(?1, ?2, ?3) ON CONFLICT(name) DO UPDATE SET owner = excluded.owner, expires = excluded.expires WHERE lease.expires <= ?4 OR lease.owner = excluded.owner",
            params![name, owner, expires, now()],
        )
        .map_err(|error| krabb_core::Error::Denied(format!("SQLite lease failed: {error}.")))?;

    Ok(serde_json::json!({"acquired": count == 1, "expires": expires}))
}

pub(super) fn release(
    db: &Connection,
    params: &serde_json::Value,
) -> krabb_core::Result<serde_json::Value> {
    let name = params["name"]
        .as_str()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| krabb_core::Error::Denied("release.name is required.".into()))?;

    let owner = params["owner"]
        .as_str()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| krabb_core::Error::Denied("release.owner is required.".into()))?;

    let count = db
        .execute("DELETE FROM lease WHERE name = ?1 AND owner = ?2", params![name, owner])
        .map_err(|error| krabb_core::Error::Denied(format!("SQLite release failed: {error}.")))?;

    Ok(serde_json::json!({"released": count == 1}))
}

pub(super) fn enqueue(
    db: &Connection,
    params: &serde_json::Value,
) -> krabb_core::Result<serde_json::Value> {
    let dedupe = key(params, "enqueue.key")?;
    let value = value(&params["value"], "enqueue.value")?;

    let existing = db
        .query_row("SELECT id FROM outbox WHERE dedupe = ?1", params![dedupe], |row| {
            row.get::<_, i64>(0)
        })
        .optional()
        .map_err(|error| {
            krabb_core::Error::Denied(format!("SQLite enqueue lookup failed: {error}."))
        })?;

    if let Some(id) = existing {
        return Ok(serde_json::json!({"id": id}));
    }

    let count: i64 =
        db.query_row("SELECT COUNT(*) FROM outbox", [], |row| row.get(0)).map_err(|error| {
            krabb_core::Error::Denied(format!("SQLite outbox count failed: {error}."))
        })?;

    if count >= LIMIT {
        return Err(krabb_core::Error::Denied(
            "SQLite outbox is full, and no message was discarded.".into(),
        ));
    }

    db.execute(
        "INSERT INTO outbox(dedupe, value, created) VALUES(?1, ?2, ?3) ON CONFLICT(dedupe) DO NOTHING",
        params![dedupe, value, now()],
    )
    .map_err(|error| krabb_core::Error::Denied(format!("SQLite enqueue failed: {error}.")))?;

    let id: i64 = db
        .query_row("SELECT id FROM outbox WHERE dedupe = ?1", params![dedupe], |row| row.get(0))
        .map_err(|error| {
            krabb_core::Error::Denied(format!("SQLite enqueue lookup failed: {error}."))
        })?;

    Ok(serde_json::json!({"id": id}))
}

pub(super) fn outbox(
    db: &Connection,
    params: &serde_json::Value,
) -> krabb_core::Result<serde_json::Value> {
    let limit = params["limit"].as_u64().unwrap_or(50).clamp(1, 100) as i64;

    let mut statement = db
        .prepare("SELECT id, dedupe, value, attempts FROM outbox ORDER BY id LIMIT ?1")
        .map_err(|error| krabb_core::Error::Denied(format!("SQLite outbox failed: {error}.")))?;

    let rows = statement
        .query_map(params![limit], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })
        .map_err(|error| {
            krabb_core::Error::Denied(format!("SQLite outbox read failed: {error}."))
        })?;

    let mut items = Vec::new();

    for row in rows {
        let (id, key, value, attempts) = row.map_err(|error| {
            krabb_core::Error::Denied(format!("SQLite outbox row failed: {error}."))
        })?;

        items.push(serde_json::json!({
            "id": id,
            "key": key,
            "value": serde_json::from_str::<serde_json::Value>(&value)?,
            "attempts": attempts,
        }));
    }

    Ok(serde_json::json!({"items": items}))
}

pub(super) fn ack(
    db: &Connection,
    params: &serde_json::Value,
) -> krabb_core::Result<serde_json::Value> {
    let id = params["id"]
        .as_i64()
        .filter(|value| *value > 0)
        .ok_or_else(|| krabb_core::Error::Denied("ack.id is required.".into()))?;

    let count = db
        .execute("DELETE FROM outbox WHERE id = ?1", params![id])
        .map_err(|error| krabb_core::Error::Denied(format!("SQLite ack failed: {error}.")))?;

    Ok(serde_json::json!({"acked": count == 1}))
}

pub(super) fn retry(
    db: &Connection,
    params: &serde_json::Value,
) -> krabb_core::Result<serde_json::Value> {
    let id = params["id"]
        .as_i64()
        .filter(|value| *value > 0)
        .ok_or_else(|| krabb_core::Error::Denied("retry.id is required.".into()))?;

    let count = db
        .execute("UPDATE outbox SET attempts = attempts + 1 WHERE id = ?1", params![id])
        .map_err(|error| krabb_core::Error::Denied(format!("SQLite retry failed: {error}.")))?;

    Ok(serde_json::json!({"retried": count == 1}))
}

pub(super) fn seen(
    db: &Connection,
    params: &serde_json::Value,
) -> krabb_core::Result<serde_json::Value> {
    let value = key(params, "seen.key")?;

    // TTL is in seconds; defaults to 24 hours and is capped at 30 days.
    let ttl = params["ttl"].as_u64().unwrap_or(86_400).clamp(1, 2_592_000) as i64;
    let now = now();

    db.execute("DELETE FROM seen WHERE expires <= ?1", params![now]).map_err(|error| {
        krabb_core::Error::Denied(format!("SQLite deduplication failed: {error}."))
    })?;

    let count = db
        .execute(
            "INSERT INTO seen(key, expires) VALUES(?1, ?2) ON CONFLICT(key) DO NOTHING",
            params![value, now + ttl],
        )
        .map_err(|error| {
            krabb_core::Error::Denied(format!("SQLite deduplication failed: {error}."))
        })?;

    Ok(serde_json::json!({"new": count == 1}))
}
