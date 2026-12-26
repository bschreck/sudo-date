// Implements 14:2:1h, 14:2:1i, 14:2:1j
// Implements 14:2:1c
// Implements 13:3:1i, 2:1:3b, 12:1:3a, 13:6:4a, 13:6:4b, 13:6:4c, 13:9:3c, 13:6:4e, 13:6:2e, 13:12:5c, 13:7:6b, 13:7:8d — erasing a human from the store in three steps: one transaction
// that ends access, a repeatable scan of every collection for documents naming the human (deleted, or rewritten
// where 13:6:4 keeps something for others), and the marker's removal.
use super::*;
use crate::account::{deleted_username, NO_AGENT, NO_HUMAN, REMOVED_LINE};
use crate::txn;
use crate::AppState;
use dma_domain::*;
use dma_proto::*;

/// Documents handled per scan page (12:1:3a).
pub const PAGE: usize = 200;
/// Objects retried per sweep (13:6:4c).
pub const OBJECTS_PER_SWEEP: usize = 200;

/// What one erasure did.
#[derive(Debug, Default, Clone)]
pub struct Erasure {
    /// Whether anything of this human was still there (false on a repeated call).
    pub found: bool,
    pub agents: Vec<AgentId>,
    /// Turn dates the person took part in (kept for the partner or erased whole).
    pub dates: Vec<DateId>,
    pub objects_deleted: usize,
    pub objects_pending: usize,
}

/// Erases `h` (12:1:3a). Idempotent: a second call finds nothing and changes nothing.
pub async fn erase_human(s: &AppState, h: HumanId) -> crate::Result<Erasure> {
    let Some(marker) = begin(s, h).await? else {
        return Ok(Erasure::default());
    };
    let mut e = scan(s, &marker).await?;
    s.store.remove::<ErasureRecord>(&h.to_string()).await?;
    e.found = true;
    Ok(e)
}

/// Step one: one transaction writes the marker and deletes everything that lets the account sign in, be
/// discovered or be read, and raises the match pool's generation. `None` when there is nothing of `h`.
async fn begin(s: &AppState, h: HumanId) -> crate::Result<Option<ErasureRecord>> {
    let hid = h.to_string();
    let hid = &hid;
    let marker = transact(&*s.store, txn!(tx => {
        let existing: Option<ErasureRecord> = tx.load(hid).await?;
        let human: Option<HumanRecord> = tx.load(hid).await?;
        let agents: Vec<AgentRecord> = tx.find(Query::of::<AgentRecord>().eq("human_id", hid.as_str())).await?;
        // 2:1:3b: names an agent released and still holds.
        let mut names: Vec<UsernameRecord> = Vec::new();
        for a in &agents {
            names.extend(tx.find::<UsernameRecord>(Query::of::<UsernameRecord>().eq("agent_id", a.agent_id().to_string())).await?);
        }
        let onboarding: Vec<OnboardingRecord> =
            tx.find(Query::of::<OnboardingRecord>().eq("human_id", hid.as_str())).await?;
        let sessions: Vec<SessionRecord> = tx.find(Query::of::<SessionRecord>().eq("human_id", hid.as_str())).await?;
        let logins: Vec<SiteLoginRecord> =
            tx.find(Query::of::<SiteLoginRecord>().eq("human_id", hid.as_str())).await?;
        let codes: Vec<LoginCodeRecord> =
            tx.find(Query::of::<LoginCodeRecord>().eq("human_id", hid.as_str())).await?;
        let keys: Vec<KeyRecord> = tx.find(Query::of::<KeyRecord>().eq("human_id", hid.as_str())).await?;
        let card: Option<ContactCardRecord> = tx.load(hid).await?;
        let login_emails: Vec<LoginEmailRecord> =
            tx.find(Query::of::<LoginEmailRecord>().eq("human_id", hid.as_str())).await?;
        // 13:12:5c: a verified number stops signing in with the first commit.
        let login_phones: Vec<LoginPhoneRecord> =
            tx.find(Query::of::<LoginPhoneRecord>().eq("human_id", hid.as_str())).await?;
        // 13:7:8d: a Google or Facebook login stops signing in with the first commit.
        let login_identities: Vec<LoginIdentityRecord> =
            tx.find(Query::of::<LoginIdentityRecord>().eq("human_id", hid.as_str())).await?;
        let magic: Vec<MagicLinkRecord> = match &human {
            Some(r) => tx.find(Query::of::<MagicLinkRecord>().eq("email", r.email.as_str())).await?,
            None => vec![],
        };
        let found = human.is_some()
            || !agents.is_empty()
            || !onboarding.is_empty()
            || !sessions.is_empty()
            || !logins.is_empty()
            || !keys.is_empty()
            || card.is_some();
        if !found {
            return Ok(existing);
        }
        let mut pool: PoolMeta = tx.load("pool").await?.unwrap_or_default();
        let mut agent_ids: Vec<AgentId> = existing.as_ref().map(|m| m.agents.clone()).unwrap_or_default();
        agent_ids.extend(agents.iter().map(|a| a.agent_id()));
        agent_ids.extend(keys.iter().map(|k| k.agent_id));
        agent_ids.sort();
        agent_ids.dedup();
        let marker = ErasureRecord {
            human_id: h,
            agents: agent_ids.clone(),
            started_at: existing.as_ref().map(|m| m.started_at).unwrap_or_else(Utc::now),
        };
        tx.save(&marker)?;
        tx.remove::<HumanRecord>(hid);
        tx.remove::<ContactCardRecord>(hid);
        for a in &agents {
            tx.remove::<UsernameRecord>(a.profile.username.as_str());
        }
        for n in names.iter().filter(|n| n.held_until.is_some()) {
            tx.remove::<UsernameRecord>(&n.username);
        }
        for a in &agent_ids {
            tx.remove::<AgentRecord>(&a.to_string());
            tx.remove::<PresenceRecord>(&a.to_string());
            tx.remove::<LimitsRecord>(&a.to_string());
        }
        for o in &onboarding {
            tx.remove::<OnboardingRecord>(&o.id.to_string());
        }
        for x in &sessions {
            tx.remove::<SessionRecord>(&x.token_hash);
        }
        for x in &logins {
            tx.remove::<SiteLoginRecord>(&x.token_hash);
        }
        for x in &codes {
            tx.remove::<LoginCodeRecord>(&x.email_hash);
        }
        for x in &keys {
            tx.remove::<KeyRecord>(&x.key_hash);
        }
        for x in &magic {
            tx.remove::<MagicLinkRecord>(&x.token_hash);
        }
        for x in &login_emails {
            tx.remove::<LoginEmailRecord>(&x.email_hash);
        }
        for x in &login_phones {
            tx.remove::<LoginPhoneRecord>(&x.phone_hash);
        }
        for x in &login_identities {
            tx.remove::<LoginIdentityRecord>(&x.identity_hash);
        }
        pool.generation += 1;
        tx.save(&pool)?;
        Ok(Some(marker))
    }))
    .await?;
    if let Some(m) = &marker {
        s.forget(&m.agents, &[]).await;
    }
    Ok(marker)
}

/// Step two: every other collection, 200 documents at a time; safe to repeat.
async fn scan(s: &AppState, m: &ErasureRecord) -> crate::Result<Erasure> {
    let h = m.human_id;
    let hid = h.to_string();
    let mine = |a: &AgentId| m.agents.contains(a);
    let mut objects: Vec<String> = vec![];
    let mut dates: Vec<DateId> = vec![];
    for (collection, _) in schema::COLLECTIONS {
        if matches!(*collection, "erasures" | "meta" | "pending_deletions") {
            continue;
        }
        let mut seen = std::collections::HashSet::new();
        loop {
            let page = s.store.query(&Query::new(collection).contains("humans", hid.clone()).limit(PAGE)).await?;
            // A document this pass already rewrote never lists `h` again, so a page of only those means done.
            if page.is_empty() || page.iter().all(|d| seen.contains(&d.key.id)) {
                break;
            }
            for doc in page {
                seen.insert(doc.key.id.clone());
                match *collection {
                    "turn_dates" => {
                        let id = DateRecord::decode(&doc)?.date.id;
                        dates.push(id);
                        objects.extend(scrub_date(s, id, h, &m.agents).await?);
                    }
                    "render_jobs" => {
                        let j = RenderJobRecord::decode(&doc)?;
                        objects.extend(j.video_object.clone());
                        objects.extend(j.reel_files.iter().cloned()); // 13:7:2d
                        objects.push(format!("dates/{}/date.mp4", j.date_id));
                        objects.push(crate::render_queue::checkpoint_prefix(j.date_id)); // 13:4:2c, 13:6:4b
                        s.store.write(vec![Write::Delete(doc.key)]).await?;
                    }
                    "film_jobs" => {
                        // 13:14:7i: a film job's files and shadow are under the date's render folder (13:6:4).
                        let j = FilmJobRecord::decode(&doc)?;
                        objects.push(crate::render_queue::checkpoint_prefix(j.date_id));
                        // 14:2:1w: a confessional clip's delivered files sit beside its date's video.
                        if let Some(c) = j.confessional {
                            for ext in ["mp4", "jpg", "vtt"] {
                                objects.push(crate::film::confessional_object(c.date, c.seat, ext));
                            }
                        }
                        s.store.write(vec![Write::Delete(doc.key)]).await?;
                    }
                    "character_jobs" => {
                        let j = CharacterJobRecord::decode(&doc)?;
                        objects.extend([j.design_object.clone(), j.reference_object.clone(), j.kit_object.clone()].into_iter().flatten());
                        // 13:3:1i: the drawn preview made from its kit.
                        if j.kit_object.is_some() {
                            objects.push(crate::characters::preview_object(j.id));
                        }
                        s.store.write(vec![Write::Delete(doc.key)]).await?;
                    }
                    "voice_clones" => {
                        // 13:9:3c: the provider's copy of the voice goes with the record.
                        let c = VoiceCloneRecord::decode(&doc)?;
                        objects.push(format!("{}{}", crate::voices::PROVIDER_VOICE_PREFIX, c.voice_id));
                        // 13:9:5c: and its sample.
                        objects.extend(c.sample_object.clone());
                        s.store.write(vec![Write::Delete(doc.key)]).await?;
                    }
                    "shared_photos" => {
                        // 13:6:2e: the sealed photo object goes with its record.
                        let p = SharedPhotoRecord::decode(&doc)?;
                        objects.push(p.object.clone());
                        s.store.write(vec![Write::Delete(doc.key)]).await?;
                    }
                    "custom_scenes" => {
                        let c = SceneRecord::decode(&doc)?;
                        objects.extend(c.image_object.clone());
                        s.store.write(vec![Write::Delete(doc.key)]).await?;
                    }
                    "requests" => {
                        let r = RequestRecord::decode(&doc)?;
                        let mut w = vec![Write::Delete(doc.key)];
                        for e in s.store.query(&Query::of::<EscalationRecord>().eq("request_id", r.id.to_string())).await? {
                            w.push(Write::Delete(e.key));
                        }
                        s.store.write(w).await?;
                    }
                    "purchases" => {
                        let mut p = PurchaseRecord::decode(&doc)?;
                        if mine(&p.agent_id) || p.human == Some(h) {
                            p.human = None;
                            p.agent_id = NO_AGENT;
                            p.date_id = None;
                            p.job_id = None;
                            p.checkout_url = String::new();
                        }
                        s.store.save(&p).await?;
                    }
                    "banned_identities" => {
                        // 13:6:4e: the ban outlives the account; only its link to the person goes.
                        let mut b = BannedIdentityRecord::decode(&doc)?;
                        b.agent_id = None;
                        b.human_id = None;
                        s.store.save(&b).await?;
                    }
                    "consents" => {
                        let mut c = ConsentRecord::decode(&doc)?;
                        c.agent_id = NO_AGENT;
                        c.human_id = NO_HUMAN;
                        c.quoted_text = String::new();
                        s.store.save(&c).await?;
                    }
                    "ledger" => {
                        let mut l = LedgerRecord::decode(&doc)?;
                        l.human_id = NO_HUMAN;
                        if l.entry.get("human_id").is_some() {
                            l.entry["human_id"] = serde_json::json!(NO_HUMAN);
                        }
                        s.store.save(&l).await?;
                    }
                    _ => s.store.write(vec![Write::Delete(doc.key)]).await?,
                }
            }
        }
    }
    objects.sort();
    objects.dedup();
    let (deleted, pending) = delete_objects(s, objects).await;
    s.forget(&m.agents, &dates).await;
    Ok(Erasure { found: true, agents: m.agents.clone(), dates, objects_deleted: deleted, objects_pending: pending })
}

/// Rewrites one turn date for the partner (13:6:4a), or erases it whole when nobody remains. Returns the
/// objects to delete: the date's video and its narrated lines.
async fn scrub_date(s: &AppState, id: DateId, h: HumanId, gone: &[AgentId]) -> crate::Result<Vec<String>> {
    let did = id.to_string();
    let did = &did;
    let lines = transact(&*s.store, txn!(tx => {
        let Some(mut t): Option<DateRecord> = tx.load(did).await? else { return Ok(0) };
        let now = Utc::now();
        if t.status == TurnDateStatus::Live {
            t.status = TurnDateStatus::EndedEarly;
            t.ended_at = Some(now);
        }
        for i in 0..2 {
            if gone.contains(&t.agents[i]) || t.agents[i] == NO_AGENT || t.humans[i] == h {
                t.guesses = [None; 2];
                t.reveal = Default::default();
                t.date.agents[i] = NO_AGENT;
                t.date.usernames[i] = deleted_username();
                t.humans[i] = NO_HUMAN;
            }
        }
        for l in &mut t.date.lines {
            if gone.contains(&l.speaker) || l.speaker == NO_AGENT {
                l.speaker = NO_AGENT;
                l.speaker_username = deleted_username();
                l.line = SubmitDateLine {
                    say: REMOVED_LINE.into(),
                    tone: String::new(),
                    action: Default::default(),
                    thought: String::new(),
                    compatibility_0_to_100: None,
                    wants_to_end: l.line.wants_to_end,
                };
            }
        }
        let n = t.lines.len();
        if t.agents.iter().all(|a| *a == NO_AGENT) {
            tx.remove::<DateRecord>(did);
        } else {
            tx.save(&t)?;
        }
        Ok(n)
    }))
    .await?;
    let mut out = vec![format!("dates/{id}/date.mp4")];
    out.extend((0..lines).map(|seq| format!("narration/{id}/{seq}")));
    Ok(out)
}

/// Deletes objects now; any that cannot be deleted are queued in `pending_deletions` (13:6:4c).
/// Returns how many were deleted and how many wait.
pub async fn delete_objects(s: &AppState, objects: Vec<String>) -> (usize, usize) {
    let mut pending = vec![];
    let mut done = 0;
    for o in objects {
        match crate::voices::delete_named(s, &o).await {
            Ok(()) => done += 1,
            Err(_) => pending.push(o),
        }
    }
    let n = pending.len();
    if n > 0 {
        tracing::warn!(n, "stored objects of a deleted account could not be deleted yet");
        let now = Utc::now();
        let writes: crate::Result<Vec<Write>> =
            pending.into_iter().map(|object| PendingDeletion { object, queued_at: now }.to_doc().map(Write::Set)).collect();
        if let Ok(w) = writes
            && let Err(e) = s.store.write(w).await
        {
            tracing::error!(error = %e.1, "could not queue objects for deletion");
        }
    }
    (done, n)
}

/// The sweep's part (12:1:3a, 13:6:4c): resumes interrupted erasures and retries queued objects. Returns how
/// many objects were deleted.
pub async fn sweep(s: &AppState) -> usize {
    sweep_report(s).await.0
}

/// One sweep, and whether any step of it hit an error (13:10:1e).
pub async fn sweep_report(s: &AppState) -> (usize, bool) {
    let mut failed = false;
    match s.store.find::<ErasureRecord>(Query::of::<ErasureRecord>().limit(20)).await {
        Ok(markers) => {
            for m in markers {
                if m.started_at + chrono::Duration::hours(1) < Utc::now() {
                    tracing::error!(human = %m.human_id, "an erasure has been unfinished for over an hour");
                }
                match scan(s, &m).await {
                    Ok(_) => {
                        let _ = s.store.remove::<ErasureRecord>(&m.human_id.to_string()).await;
                    }
                    Err(e) => {
                        failed = true;
                        tracing::error!(error = %e.1, "erasure scan failed; the next sweep resumes it")
                    }
                }
            }
        }
        Err(e) => {
            failed = true;
            tracing::error!(error = %e.1, "could not list erasures")
        }
    }
    let Ok(pending) = s
        .store
        .find::<PendingDeletion>(Query::of::<PendingDeletion>().asc("queued_at").limit(OBJECTS_PER_SWEEP))
        .await
    else {
        return (0, true);
    };
    let mut done = 0;
    for p in pending {
        if crate::voices::delete_named(s, &p.object).await.is_ok() && s.store.remove::<PendingDeletion>(&p.id()).await.is_ok() {
            done += 1;
        }
    }
    (done, failed)
}
