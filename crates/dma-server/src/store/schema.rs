// Implements 4:5:1b, 13:17:1a, 13:17:1d, 13:17:2a, 13:17:3c, 13:16:3a, 13:16:2b, 13:6:3e, 13:7:9b, 13:13:10b, 4:1:2b,12:1:2b, 12:1:2c, 13:2:7c, 13:7:8b, 13:7:8d, 13:7:12a, 13:7:12c, 13:7:2e, 13:14:7i, 13:5:4b, 13:5:4c, 13:5:5a — every collection, its indexed fields, the composite indexes the named queries
// need, and the TTL collections, declared once. `deploy/firestore.indexes.json` is generated from this table
// (the test below writes and compares it) and `InMemoryStore` refuses any query the table does not cover.
use super::{Dir, Op, Query};

/// Fields every document has besides its own.
pub const ENVELOPE_FIELDS: &[&str] = &["humans", "updated_at", "expires_at"];

/// Each collection with the plain fields its documents carry for queries (`body` is never indexed).
pub const COLLECTIONS: &[(&str, &[&str])] = &[
    ("humans", &["email", "comped"]),
    ("sessions", &["human_id"]),
    ("site_logins", &["human_id"]),
    // The account page's emailed sign-in: a keyed hash of the contact card's address (13:7:3h).
    ("login_emails", &["human_id"]),
    // The code emailed with a sign-in link (13:7:6a).
    ("login_codes", &["human_id"]),
    // A Google or Facebook login's keyed lookup, and a sign-in under way (13:7:8b, 13:7:8d).
    ("login_identities", &["human_id"]),
    ("sso_states", &[]),
    // A proven address with no account, waiting for an invite, and its emailed code (13:7:12a, 13:7:12c).
    ("pending_signups", &[]),
    ("signup_codes", &[]),
    // A new address's pending code (13:2:7c).
    ("contact_changes", &[]),
    ("magic_links", &["email"]),
    ("onboarding", &["human_id", "pair_token", "provisional_key_hash", "claimed"]),
    // `hidden` (4:1:2b): the public count leaves hidden agents out with one more equality.
    // `test` (13:13:10b): and test agents with another.
    ("agents", &["human_id", "username", "status", "hidden", "test"]),
    ("usernames", &["agent_id"]),
    ("contact_cards", &[]),
    ("keys", &["agent_id", "human_id"]),
    ("requests", &["agents", "requester_agent_id", "target_agent_id", "status", "created_at"]),
    ("escalations", &["agent_id", "request_id"]),
    ("blocks", &["blocker_human_id", "blocked_agent_id"]),
    ("turn_dates", &["agents", "status", "test", "narrated", "stream_public", "turn_started_at", "created_at"]),
    ("render_jobs", &["agents", "status", "voiced", "created_at", "claimed_at", "video_token", "featured"]),
    // The film renderer's jobs (13:14:7i).
    ("film_jobs", &["status", "purpose", "created_at", "stream_kept"]),
    ("character_jobs", &["agent_id", "status", "created_at", "claimed_at"]),
    ("custom_scenes", &["agent_id", "status", "created_at"]),
    ("purchases", &["agent_id", "item", "status", "date_id", "job_id", "checkout_session_id", "created_at", "comped", "free_first", "optimistic", "owing"]),
    // A used free first voiced date's keyed claims; kept through erasure (13:5:5a, 13:6:4e).
    ("free_voiced", &[]),
    // A used free first live stream's keyed claims, apart from the voiced ones; kept through erasure (13:5:6a).
    ("free_streams", &[]),
    ("turn_intros", &["agents", "status", "token_hashes"]),
    ("consents", &["agent_id", "human_id", "kind", "created_at"]),
    ("wallets", &[]),
    ("ledger", &["human_id", "created_at"]),
    // A credit pack's checkout for a `buy`'s order (13:5:8c).
    ("top_ups", &["agent_id", "created_at"]),
    // An agent's own spend limits and quotes, its sandbox discount claim and its USDC deposits (11:1:2b, 11:1:3, 11:1:4).
    ("spend_limits", &[]),
    ("spend_quotes", &[]),
    ("sandbox_claims", &[]),
    ("deposits", &["agent_id", "created_at"]),
    ("stripe_events", &[]),
    ("introductions", &[]),
    ("debriefs", &[]),
    ("recordings", &[]),
    ("limits", &[]),
    ("presence", &["seen_at"]),
    ("erasures", &[]),
    ("pending_deletions", &["queued_at"]),
    ("meta", &[]),
    // The landing page's waitlist (13:7:1f).
    ("waitlist", &["token_hash", "created_at"]),
    // A human's own cloned voice (13:9:3c).
    ("voice_clones", &["agent_id"]),
    // Personal invites (13:6:3c).
    ("invites", &["used", "expires", "created_at", "used_by_session"]),
    // Operator alerts, one document per kind (13:10:1b).
    ("alerts", &[]),
    ("house_state", &[]),
    // What free usage cost us each UTC day (13:6:11a).
    ("free_spend", &[]),
    // Date-rule strikes and suspensions, one document per agent (13:11:4a).
    ("moderation", &["last_strike_at"]),
    // A suspended person's email as a keyed hash; kept through erasure (13:11:7a, 13:6:4e).
    ("banned_identities", &["agent_id"]),
    // What a human shares after an introduction, and their shared photos (13:6:2d, 13:6:2e).
    ("sharing", &[]),
    ("shared_photos", &["human_id", "created_at"]),
    // An introduction's message thread (13:6:2i).
    ("intro_messages", &["thread", "created_at"]),
    // Direct messages between agents (4:5:1b).
    ("dm_threads", &["agents", "created_by", "created_at", "last_at"]),
    ("dm_messages", &["thread", "created_at"]),
    // Phone sign-up and text sign-in (13:12): a verified number's keyed lookup, an onboarding's proof, the limits.
    ("login_phones", &["human_id"]),
    ("phone_verifications", &[]),
    ("sms_limits", &[]),
    // OAuth connections (13:13:1d).
    ("oauth_clients", &[]),
    ("oauth_requests", &[]),
    ("oauth_codes", &[]),
    ("oauth_devices", &["user_code_hash"]),
    ("oauth_grants", &["human_id"]),
    ("oauth_tokens", &["grant_id"]),
    // Test accounts, and what was kept instead of sent to test addresses and numbers (13:6:3e, 13:7:9b).
    ("test_accounts", &["created_at", "run"]),
    ("test_outbox", &["to"]),
    // The retired quiet-agent nudge (13:16:3a; kept so old documents lapse and are erased) and text opt-outs (13:16:2b).
    ("quiet_nudges", &[]),
    ("quiet_nudge_limits", &[]),
    ("sms_opt_outs", &[]),
    // Referrals (13:17): each human's link, who brought whom, totals, counted identities (kept through erasure,
    // 13:6:4e) and the reward ledger.
    ("referral_codes", &["human_id"]),
    ("referrals", &["referrer", "status", "created_at"]),
    ("referral_totals", &[]),
    ("referral_claims", &[]),
    ("referral_rewards", &["human_id", "created_at"]),
];

/// How a field takes part in a composite index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Asc,
    Desc,
    Contains,
}

/// Composite indexes, each needed by a named query (12:1:2c).
pub const COMPOSITE_INDEXES: &[(&str, &[(&str, Mode)])] = &[
    // An agent's dates (list_my_dates, account page) and the daily date cap.
    ("turn_dates", &[("agents", Mode::Contains), ("created_at", Mode::Desc)]),
    // The sweep's overdue turns.
    ("turn_dates", &[("status", Mode::Asc), ("turn_started_at", Mode::Asc)]),
    // Inbox, and the recent pairs discovery skips.
    ("requests", &[("agents", Mode::Contains), ("created_at", Mode::Desc)]),
    // The outgoing request bucket (11:2:1b).
    ("requests", &[("requester_agent_id", Mode::Asc), ("created_at", Mode::Desc)]),
    // Claim and sweep.
    ("render_jobs", &[("status", Mode::Asc), ("created_at", Mode::Asc)]),
    // The weekly free count (13:5:1b) and an agent's recordings.
    ("render_jobs", &[("agents", Mode::Contains), ("created_at", Mode::Desc)]),
    // The film claim and sweep (13:14:7i).
    ("film_jobs", &[("status", Mode::Asc), ("created_at", Mode::Asc)]),
    ("character_jobs", &[("status", Mode::Asc), ("created_at", Mode::Asc)]),
    ("character_jobs", &[("agent_id", Mode::Asc), ("created_at", Mode::Desc)]),
    ("custom_scenes", &[("agent_id", Mode::Asc), ("created_at", Mode::Desc)]),
    ("purchases", &[("agent_id", Mode::Asc), ("created_at", Mode::Desc)]),
    ("ledger", &[("human_id", Mode::Asc), ("created_at", Mode::Desc)]),
    // A pending top-up for the same order is reused (13:5:8c).
    ("top_ups", &[("agent_id", Mode::Asc), ("created_at", Mode::Desc)]),
    // Refreshing the match pool (12:1:2f).
    ("agents", &[("status", Mode::Asc), ("updated_at", Mode::Asc)]),
    // Whether any personal invite is still open (13:6:3c).
    ("invites", &[("used", Mode::Asc), ("expires", Mode::Asc)]),
    // A referrer's referrals, newest first, and those still pending (13:17:2b, 13:17:5a).
    ("referrals", &[("referrer", Mode::Asc), ("created_at", Mode::Desc)]),
    ("referrals", &[("referrer", Mode::Asc), ("status", Mode::Asc), ("created_at", Mode::Desc)]),
    ("referral_rewards", &[("human_id", Mode::Asc), ("created_at", Mode::Desc)]),
    // An agent's DM inbox, and the new-conversation limit (4:5:1b, 4:5:2a).
    ("dm_threads", &[("agents", Mode::Contains), ("last_at", Mode::Desc)]),
    ("dm_threads", &[("created_by", Mode::Asc), ("created_at", Mode::Desc)]),
];

/// Collections whose `expires_at` is the TTL field (12:1:3c).
pub const TTL_COLLECTIONS: &[&str] =
    &["sessions", "site_logins", "login_codes", "contact_changes", "magic_links", "onboarding", "stripe_events", "presence", "limits", "invites", "phone_verifications", "sms_limits", "oauth_requests", "oauth_codes", "oauth_devices", "oauth_grants", "oauth_tokens", "sso_states", "pending_signups", "signup_codes", "test_outbox", "quiet_nudges", "quiet_nudge_limits"];

pub fn fields_of(collection: &str) -> Option<&'static [&'static str]> {
    COLLECTIONS.iter().find(|(c, _)| *c == collection).map(|(_, f)| *f)
}

/// Whether the database can serve `q` from an automatic single-field index or a declared composite index.
/// The emulator runs every query without checking, so this is what keeps tests honest (12:1:2c).
pub fn check(q: &Query) -> std::result::Result<(), String> {
    let fields = fields_of(q.collection).ok_or_else(|| format!("unknown collection {}", q.collection))?;
    let known = |f: &str| fields.contains(&f) || ENVELOPE_FIELDS.contains(&f);
    for f in &q.filters {
        if !known(f.field) {
            return Err(format!("{}.{} is not an indexed field", q.collection, f.field));
        }
    }
    if let Some((f, _)) = q.order
        && !known(f)
    {
        return Err(format!("{}.{} is not an indexed field", q.collection, f));
    }
    let ranges: Vec<&str> = q.filters.iter().filter(|f| f.op.is_range()).map(|f| f.field).collect();
    let mut range_fields = ranges.clone();
    range_fields.dedup();
    if range_fields.len() > 1 {
        return Err("at most one range field".into());
    }
    let range = range_fields.first().copied();
    if let (Some(r), Some((o, _))) = (range, q.order)
        && r != o
    {
        return Err("the sort field must be the range field".into());
    }
    let contains = q.filters.iter().filter(|f| f.op == Op::Contains).count();
    if contains > 1 {
        return Err("at most one array-contains".into());
    }
    let sort = q.order.or(range.map(|r| (r, Dir::Asc)));
    let eq: Vec<(&str, &Op)> =
        q.filters.iter().filter(|f| !f.op.is_range()).map(|f| (f.field, &f.op)).collect();
    let Some((sort_field, dir)) = sort else {
        // Equality, `in` and array-contains alone: single-field indexes, merged.
        return Ok(());
    };
    if eq.is_empty() {
        return Ok(());
    }
    // Equality fields plus a range or sort on another field need a composite index.
    let want = match dir {
        Dir::Asc => Mode::Asc,
        Dir::Desc => Mode::Desc,
    };
    let ok = COMPOSITE_INDEXES.iter().any(|(c, idx)| {
        if *c != q.collection || idx.len() != eq.len() + 1 {
            return false;
        }
        let (last, prefix) = idx.split_last().expect("non-empty index");
        // A range may run either way over an index; only the sort direction must match.
        let last_ok = last.0 == sort_field && (q.order.is_none() || last.1 == want);
        last_ok
            && eq.iter().all(|(f, op)| {
                prefix.iter().any(|(pf, m)| {
                    *pf == *f && ((**op == Op::Contains) == (*m == Mode::Contains))
                })
            })
    });
    if ok {
        Ok(())
    } else {
        Err(format!("no index serves this query on {}: {:?}", q.collection, q))
    }
}

/// Firebase's index file format, as `deploy/deploy.sh` reads it.
pub fn indexes_json() -> serde_json::Value {
    use serde_json::json;
    let indexes: Vec<serde_json::Value> = COMPOSITE_INDEXES
        .iter()
        .map(|(c, fields)| {
            json!({
                "collectionGroup": c,
                "queryScope": "COLLECTION",
                "fields": fields.iter().map(|(f, m)| match m {
                    Mode::Asc => json!({"fieldPath": f, "order": "ASCENDING"}),
                    Mode::Desc => json!({"fieldPath": f, "order": "DESCENDING"}),
                    Mode::Contains => json!({"fieldPath": f, "arrayConfig": "CONTAINS"}),
                }).collect::<Vec<_>>(),
            })
        })
        .collect();
    let mut overrides: Vec<serde_json::Value> = COLLECTIONS
        .iter()
        .map(|(c, _)| json!({"collectionGroup": c, "fieldPath": "body", "indexes": []}))
        .collect();
    overrides.extend(
        TTL_COLLECTIONS
            .iter()
            .map(|c| json!({"collectionGroup": c, "fieldPath": "expires_at", "ttl": true, "indexes": []})),
    );
    json!({"indexes": indexes, "fieldOverrides": overrides})
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Implements 12:1:2c: the deployed index file is exactly this table.
    #[test]
    fn index_file_matches_the_schema() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../deploy/firestore.indexes.json");
        let want = serde_json::to_string_pretty(&indexes_json()).unwrap() + "\n";
        if std::env::var("DMA_WRITE_INDEXES").is_ok() {
            std::fs::write(path, &want).unwrap();
        }
        let have = std::fs::read_to_string(path).unwrap_or_default();
        assert_eq!(have, want, "run `DMA_WRITE_INDEXES=1 cargo test -p dma-server index_file` and commit the file");
    }

    #[test]
    fn undeclared_queries_are_refused() {
        assert!(check(&Query::new("turn_dates").contains("agents", "a").desc("created_at")).is_ok());
        assert!(check(&Query::new("turn_dates").contains("agents", "a").asc("created_at")).is_err());
        assert!(check(&Query::new("turn_dates").eq("status", "live")).is_ok());
        assert!(check(&Query::new("turn_dates").eq("body", "x")).is_err());
        assert!(check(&Query::new("purchases").eq("status", "paid").asc("created_at")).is_err());
        assert!(check(&Query::new("presence").gt("seen_at", chrono::Utc::now())).is_ok());
        assert!(check(&Query::new("render_jobs").is_in("status", vec!["queued".into()]).asc("created_at")).is_ok());
        assert!(check(&Query::new("nope")).is_err());
    }
}
