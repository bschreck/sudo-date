// Implements 14:2:1d
// Implements 13:6:11, 13:6:11b, 13:6:11d, 13:17:5a, 13:16:3b, 13:16:2b, 13:6:3e, 13:7:9b, 13:7:9c, 13:13:10c, 13:13:10d, 13:4:2f, 13:12:2a, 13:12:5b, 12:1:1c, 12:1:2a, 12:1:2d, 12:1:2g, 12:1:4c, 12:2:1d, 13:6:3a, 13:6:3c, 13:6:3d, 13:11:1a, 13:11:4c, 13:11:7a, 13:11:7c, 13:7:1a, 13:7:7a, 13:8:7a, 13:8:7c, 13:7:8a, 13:7:11a, 13:3:4c, 13:3:4d
use dma_server::store::{SchemaMeta, StoreExt};
use dma_server::{AppState, ContactCardCipher, Store};
use std::sync::Arc;

fn encryption_key() -> anyhow::Result<[u8; 32]> {
    let encoded = std::env::var("DMA_ENCRYPTION_KEY_HEX").map_err(|_| {
        anyhow::anyhow!("DMA_ENCRYPTION_KEY_HEX is required with DMA_FIRESTORE_PROJECT")
    })?;
    let bytes = hex::decode(encoded)
        .map_err(|_| anyhow::anyhow!("DMA_ENCRYPTION_KEY_HEX must be 32 hexadecimal bytes"))?;
    bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("DMA_ENCRYPTION_KEY_HEX must be 32 hexadecimal bytes"))
}

/// 13:19:4a: `DMA_PUBLIC_ORIGIN`, or the local server's origin when it is unset.
fn public_origin_env() -> String {
    std::env::var("DMA_PUBLIC_ORIGIN")
        .ok()
        .filter(|o| !o.is_empty())
        .unwrap_or_else(|| "http://localhost:8080".into())
}

/// 13:19:4a: the origin an operator command writes into links and senders. Against a production store, or with a
/// real mail key, it must be named: a link to localhost must never reach a person. `deploy/ops.sh` copies it from
/// the live service, as before.
fn cli_origin() -> anyhow::Result<String> {
    if let Some(o) = std::env::var("DMA_PUBLIC_ORIGIN").ok().filter(|o| !o.is_empty()) {
        return Ok(o);
    }
    if std::env::var("DMA_FIRESTORE_PROJECT").is_ok_and(|v| !v.is_empty())
        || std::env::var("RESEND_API_KEY").is_ok_and(|v| !v.is_empty())
    {
        anyhow::bail!("set DMA_PUBLIC_ORIGIN (https://…), the address in links and emails; deploy/ops.sh sets it from the live service");
    }
    Ok(public_origin_env())
}

/// The banned-email hash key (13:11:7a), from `DMA_BAN_HASH_KEY_HEX` (Secret Manager `dma-ban-hash-key`).
fn ban_key() -> anyhow::Result<dma_server::moderation::BanKey> {
    let hex = std::env::var("DMA_BAN_HASH_KEY_HEX").map_err(|_| {
        anyhow::anyhow!(
            "set DMA_BAN_HASH_KEY_HEX (Secret Manager dma-ban-hash-key) to check or lift email bans"
        )
    })?;
    dma_server::moderation::BanKey::from_hex(&hex).map_err(|e| anyhow::anyhow!(e))
}

/// A store without `meta/schema` gets a fresh one (12:1:4c: the Cloud SQL import is gone).
async fn prepare(store: &dyn Store) -> anyhow::Result<()> {
    if store
        .load::<SchemaMeta>("schema")
        .await
        .map_err(|e| anyhow::anyhow!(e.1))?
        .is_some()
    {
        return Ok(());
    }
    store
        .save(&SchemaMeta {
            version: SchemaMeta::VERSION,
            imported_at: None,
            counts: Default::default(),
        })
        .await
        .map_err(|e| anyhow::anyhow!(e.1))
}

/// Implements 13:7:1f: `dma-server waitlist list|count|remove EMAIL`, the human's view of the waitlist.
async fn waitlist_command(
    project: Option<String>,
    emulator: bool,
    args: &[String],
) -> anyhow::Result<()> {
    if project.is_none() && !emulator {
        anyhow::bail!(
            "set DMA_FIRESTORE_PROJECT (or FIRESTORE_EMULATOR_HOST) to read the waitlist"
        );
    }
    let store = dma_server::store::firestore::FirestoreStore::connect(
        &project.unwrap_or_else(|| "demo-dma".into()),
    )
    .await?;
    let err = |e: dma_server::ApiError| anyhow::anyhow!(e.1);
    match (args.first().map(String::as_str), args.get(1)) {
        (Some("list") | None, _) => {
            for r in dma_server::waitlist::all(&store).await.map_err(err)? {
                println!("{}\t{}", r.created_at.format("%Y-%m-%d %H:%M UTC"), r.email);
            }
        }
        (Some("count"), _) => println!(
            "{}",
            dma_server::waitlist::all(&store).await.map_err(err)?.len()
        ),
        (Some("remove"), Some(email)) => {
            let removed = dma_server::waitlist::remove(&store, email)
                .await
                .map_err(err)?;
            println!(
                "{}",
                if removed {
                    "removed"
                } else {
                    "not on the list"
                }
            );
        }
        _ => anyhow::bail!("usage: dma-server waitlist [list | count | remove EMAIL]"),
    }
    Ok(())
}

/// Implements 13:6:3d: `dma-server invite send EMAIL [--days N] [--dry-run] | list`, personal invites.
async fn invite_command(
    project: Option<String>,
    emulator: bool,
    args: &[String],
) -> anyhow::Result<()> {
    use dma_server::invites::{self, Command};
    let err = |e: dma_server::ApiError| anyhow::anyhow!(e.1);
    let command = invites::parse(args).map_err(|e| anyhow::anyhow!(e))?;
    let from = std::env::var("DMA_EMAIL_FROM")
        .ok()
        .filter(|f| !f.is_empty())
        .unwrap_or_else(|| invites::DEFAULT_FROM.into());
    // 13:19:4a: invite links on this deployment's origin; the local server's when none is set.
    let origin = cli_origin()?;
    let from = if std::env::var("DMA_EMAIL_FROM").is_ok_and(|f| !f.is_empty()) {
        from
    } else {
        dma_server::brand::default_from(&origin)
    };
    if let Command::Send {
        email,
        days,
        dry_run: true,
    } = &command
    {
        print!(
            "{}",
            invites::dry_run(&from, &origin, email, *days).map_err(err)?
        );
        return Ok(());
    }
    if project.is_none() && !emulator {
        anyhow::bail!("set DMA_FIRESTORE_PROJECT (or FIRESTORE_EMULATOR_HOST) to keep invites");
    }
    let store = dma_server::store::firestore::FirestoreStore::connect(
        &project.unwrap_or_else(|| "demo-dma".into()),
    )
    .await?;
    match command {
        Command::List => {
            let now = chrono::Utc::now();
            for i in invites::all(&store).await.map_err(err)? {
                println!("{}", invites::describe(&store, &i, now).await.map_err(err)?);
            }
        }
        Command::Send { email, days, .. } => {
            if !origin.starts_with("https://") && !emulator {
                anyhow::bail!("DMA_PUBLIC_ORIGIN must use HTTPS");
            }
            let key = std::env::var("RESEND_API_KEY")
                .ok()
                .filter(|k| !k.is_empty())
                .ok_or_else(|| {
                    anyhow::anyhow!("set RESEND_API_KEY to send invites (or use --dry-run)")
                })?;
            let mailer = dma_server::intros::ResendMailer::new(key, from).map_err(err)?;
            // 13:11:7b: a suspended person's address is refused with a warning.
            let sent = invites::send(&store, &mailer, &ban_key()?, &origin, &email, days)
                .await
                .map_err(err)?;
            println!(
                "invited {} until {}; {}",
                sent.email,
                sent.expires.format("%Y-%m-%d %H:%M UTC"),
                if sent.left_waitlist {
                    "removed from the waitlist"
                } else {
                    "was not on the waitlist"
                }
            );
        }
    }
    Ok(())
}

/// Implements 13:5:4b: `dma-server comp add EMAIL|HUMAN_ID | remove EMAIL|HUMAN_ID | list`, the operator's comped
/// accounts; an email reaches its sign-in lookup too when `DMA_BAN_HASH_KEY_HEX` is set.
async fn comp_command(
    project: Option<String>,
    emulator: bool,
    args: &[String],
) -> anyhow::Result<()> {
    use dma_server::comp::{self, Command};
    let command = comp::parse(args).map_err(|e| anyhow::anyhow!(e))?;
    if project.is_none() && !emulator {
        anyhow::bail!(
            "set DMA_FIRESTORE_PROJECT (or FIRESTORE_EMULATOR_HOST) to change comped accounts"
        );
    }
    let store = dma_server::store::firestore::FirestoreStore::connect(
        &project.unwrap_or_else(|| "demo-dma".into()),
    )
    .await?;
    let err = |e: dma_server::ApiError| anyhow::anyhow!(e.1);
    match command {
        Command::Set(target, on) => {
            let key = match std::env::var("DMA_BAN_HASH_KEY_HEX") {
                Ok(_) => Some(ban_key()?),
                Err(_) => None,
            };
            let found = comp::set(&store, key.as_ref(), &target, on)
                .await
                .map_err(err)?;
            println!("{}", comp::describe_set(&target, on, &found, key.is_some()));
        }
        Command::List => {
            for line in comp::list(&store, &comp::CompList::from_env())
                .await
                .map_err(err)?
            {
                println!("{line}");
            }
        }
    }
    Ok(())
}

/// Implements 13:17:5a, 13:17:6a: `dma-server referrals list [--limit N] | show HUMAN | disable HUMAN|CODE [--reason
/// TEXT] | enable HUMAN|CODE`, to check referrals for abuse and stop a personal invite link.
async fn referrals_command(
    project: Option<String>,
    emulator: bool,
    args: &[String],
) -> anyhow::Result<()> {
    const USAGE: &str = "usage: dma-server referrals list [--limit N] | show HUMAN_ID|@username \
        | disable HUMAN_ID|@username|CODE [--reason TEXT] | enable HUMAN_ID|@username|CODE";
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    enum C<'a> {
        List(usize),
        Show(&'a str),
        Disable(&'a str, Option<&'a str>),
        Enable(&'a str),
    }
    let c = match a.as_slice() {
        ["list"] => C::List(50),
        ["list", "--limit", n] => C::List(n.parse().map_err(|_| anyhow::anyhow!(USAGE))?),
        ["show", who] => C::Show(who),
        ["disable", who] => C::Disable(who, None),
        ["disable", who, "--reason", why] => C::Disable(who, Some(why)),
        ["enable", who] => C::Enable(who),
        _ => anyhow::bail!(USAGE),
    };
    if project.is_none() && !emulator {
        anyhow::bail!("set DMA_FIRESTORE_PROJECT (or FIRESTORE_EMULATOR_HOST) to read referrals");
    }
    let store = dma_server::store::firestore::FirestoreStore::connect(
        &project.unwrap_or_else(|| "demo-dma".into()),
    )
    .await?;
    let err = |e: dma_server::ApiError| anyhow::anyhow!(e.1);
    match c {
        C::List(n) => {
            for line in dma_server::referrals::list(&store, n).await.map_err(err)? {
                println!("{line}");
            }
        }
        C::Show(who) => {
            let origin = cli_origin()?;
            let h = dma_server::referrals::resolve(&store, who)
                .await
                .map_err(err)?;
            print!(
                "{}",
                dma_server::referrals::show(&store, &origin, h)
                    .await
                    .map_err(err)?
            );
        }
        C::Disable(who, why) => {
            println!("{}", dma_server::referrals::set_disabled(&store, who, true, why).await.map_err(err)?);
        }
        C::Enable(who) => {
            println!("{}", dma_server::referrals::set_disabled(&store, who, false, None).await.map_err(err)?);
        }
    }
    Ok(())
}

/// Implements 13:7:3n: `dma-server login-emails backfill [--dry-run]`, the exact sign-in lookups of every contact
/// card's address; idempotent, it never overwrites an entry.
async fn login_emails_command(
    project: Option<String>,
    emulator: bool,
    args: &[String],
) -> anyhow::Result<()> {
    const USAGE: &str = "usage: dma-server login-emails backfill [--dry-run]";
    let dry_run = match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["backfill"] => false,
        ["backfill", "--dry-run"] => true,
        _ => anyhow::bail!(USAGE),
    };
    if project.is_none() && !emulator {
        anyhow::bail!(
            "set DMA_FIRESTORE_PROJECT (or FIRESTORE_EMULATOR_HOST) to backfill login_emails"
        );
    }
    let store = dma_server::store::firestore::FirestoreStore::connect(
        &project.unwrap_or_else(|| "demo-dma".into()),
    )
    .await?;
    let mut s = AppState::new(
        Arc::new(store),
        ContactCardCipher::new(encryption_key()?),
        false,
    );
    s.ban_key = ban_key()?;
    let b = dma_server::login_link::backfill(&s, dry_run)
        .await
        .map_err(|e| anyhow::anyhow!(e.1))?;
    println!(
        "login_emails backfill{}: {} cards read, {} exact entries {}, {} already present, {} without an address",
        if dry_run { " (dry run)" } else { "" },
        b.cards,
        b.written,
        if dry_run { "to write" } else { "written" },
        b.present,
        b.without_address
    );
    Ok(())
}

/// Implements 13:11:4c: `dma-server moderation list | reinstate AGENT_ID`, the human's view of date-rule strikes.
async fn moderation_command(
    project: Option<String>,
    emulator: bool,
    args: &[String],
) -> anyhow::Result<()> {
    if project.is_none() && !emulator {
        anyhow::bail!(
            "set DMA_FIRESTORE_PROJECT (or FIRESTORE_EMULATOR_HOST) to read moderation records"
        );
    }
    let store = dma_server::store::firestore::FirestoreStore::connect(
        &project.unwrap_or_else(|| "demo-dma".into()),
    )
    .await?;
    let err = |e: dma_server::ApiError| anyhow::anyhow!(e.1);
    match (args.first().map(String::as_str), args.get(1)) {
        (Some("list") | None, _) => {
            let now = chrono::Utc::now();
            for (m, status) in dma_server::strikes::list(&store).await.map_err(err)? {
                println!("{}", dma_server::strikes::describe(&m, status, now));
            }
        }
        (Some("reinstate"), Some(id)) => {
            let id: uuid::Uuid = id
                .parse()
                .map_err(|_| anyhow::anyhow!("AGENT_ID must be an agent id (a UUID)"))?;
            let done = dma_server::strikes::reinstate(&store, dma_domain::AgentId(id))
                .await
                .map_err(err)?;
            println!(
                "{}",
                if done {
                    "reinstated; its email ban is lifted"
                } else {
                    "not suspended (or no such agent)"
                }
            );
        }
        (Some("unban"), Some(email)) => {
            let done = dma_server::strikes::unban(&store, &ban_key()?, email)
                .await
                .map_err(err)?;
            println!(
                "{}",
                if done {
                    "unbanned"
                } else {
                    "that address is not banned"
                }
            );
        }
        _ => anyhow::bail!(
            "usage: dma-server moderation [list | reinstate AGENT_ID | unban EMAIL|PHONE]"
        ),
    }
    Ok(())
}

/// Implements 13:3:1j, 13:3:1k: `dma-server characters rebuild JOB_ID`, the operator's rebuild of a finished character
/// from its own upload or description (the minute sweep starts its worker), with its old film-art pointer removed so
/// the new kit is ready only with its own atlases (13:14:10v); `repreview JOB_ID`, its stored preview deleted so the
/// public route draws it again from its kit (13:3:1i) with the current key, at no fal cost.
async fn characters_command(
    project: Option<String>,
    emulator: bool,
    args: &[String],
) -> anyhow::Result<()> {
    use dma_server::render_queue::VideoStore;
    const USAGE: &str = "usage: dma-server characters rebuild JOB_ID | repreview JOB_ID | check JOB_ID";
    if project.is_none() && !emulator {
        anyhow::bail!("set DMA_FIRESTORE_PROJECT (or FIRESTORE_EMULATOR_HOST) to read character jobs");
    }
    let (Some(verb @ ("rebuild" | "repreview" | "check")), Some(id)) = (args.first().map(String::as_str), args.get(1)) else {
        anyhow::bail!(USAGE)
    };
    let id: uuid::Uuid = id
        .parse()
        .map_err(|_| anyhow::anyhow!("JOB_ID must be a character job id (a UUID)"))?;
    let id = dma_domain::CharacterJobId(id);
    if verb == "repreview" {
        let bucket = std::env::var("DMA_GCS_BUCKET")
            .map_err(|_| anyhow::anyhow!("set DMA_GCS_BUCKET, the bucket that keeps the previews"))?;
        let object = dma_server::characters::preview_object(id);
        dma_server::gcs::GcsStore::new(bucket)
            .delete(&object)
            .await
            .map_err(|e| anyhow::anyhow!(e.1))?;
        println!("deleted {object}; the public route draws it again from the kit on its next request");
        return Ok(());
    }
    if verb == "check" {
        return lookalike_check_command(project, id).await;
    }
    // As the server makes new jobs: the Rust worker's when it has a dispatcher (13:14:10u), else the Python one's.
    let builder = if std::env::var("DMA_KIT_DISPATCH").is_ok_and(|v| !v.trim().is_empty())
        && std::env::var("DMA_KIT_BUILDER").map_or(true, |v| v.trim() != "python")
    {
        dma_proto::KitBuilder::Rust
    } else {
        dma_proto::KitBuilder::Python
    };
    let project = project.unwrap_or_else(|| "demo-dma".into());
    let store = dma_server::store::firestore::FirestoreStore::connect(&project).await?;
    let err = |e: dma_server::ApiError| anyhow::anyhow!(e.1);
    let show = |j: &dma_proto::CharacterJob| {
        format!(
            "{} kind={:?} status={:?} builder={:?} attempts={} design={:?}",
            j.id, j.kind, j.status, j.builder, j.attempts, j.design_object
        )
    };
    match dma_server::characters::rebuild(&store, id, builder).await.map_err(err)? {
        Ok(j) => {
            if let Ok(bucket) = std::env::var("DMA_GCS_BUCKET") {
                let pointer = dma_server::film::ref_object(&format!("kit-{id}"));
                dma_server::gcs::GcsStore::new(bucket)
                    .delete(&pointer)
                    .await
                    .map_err(err)?;
            }
            println!(
                "queued for a rebuild; the minute sweep starts its worker, and it is ready again in a few minutes\n{}",
                show(&j)
            );
        }
        Err(j) => anyhow::bail!("not rebuilt: only a ready, failed or rejected character is\n{}", show(&j)),
    }
    Ok(())
}

/// Implements 13:3:1l: `dma-server characters check JOB_ID`, the look-alike check of a ready upload's stored design
/// against its stored kit, printed; it changes nothing.
async fn lookalike_check_command(project: Option<String>, id: dma_domain::CharacterJobId) -> anyhow::Result<()> {
    use dma_server::render_queue::VideoStore;
    use dma_server::store::StoreExt;
    let key = std::env::var("OPENAI_API_KEY")
        .ok()
        .filter(|k| !k.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("set OPENAI_API_KEY"))?;
    let bucket = std::env::var("DMA_GCS_BUCKET")
        .map_err(|_| anyhow::anyhow!("set DMA_GCS_BUCKET, the bucket that keeps the kits"))?;
    let project = project.unwrap_or_else(|| "demo-dma".into());
    let store = dma_server::store::firestore::FirestoreStore::connect(&project).await?;
    let j = store
        .load::<dma_server::store::CharacterJobRecord>(&id.to_string())
        .await
        .map_err(|e| anyhow::anyhow!(e.1))?
        .ok_or_else(|| anyhow::anyhow!("no character job {id}"))?
        .job;
    if !dma_server::lookalike::applies(&j) {
        anyhow::bail!("{id} is not an upload with a stored design; only uploads are checked");
    }
    let kit_object = j
        .kit_object
        .clone()
        .ok_or_else(|| anyhow::anyhow!("{id} has no kit (status {:?})", j.status))?;
    let videos = dma_server::gcs::GcsStore::new(bucket);
    let kit = videos.get(&kit_object).await.map_err(|e| anyhow::anyhow!(e.1))?;
    let judge: std::sync::Arc<dyn dma_server::lookalike::Judge> = std::sync::Arc::new(
        dma_server::lookalike::OpenAiJudge::new(key, std::env::var("DMA_LOOKALIKE_MODEL").ok()),
    );
    let started = std::time::Instant::now();
    let c = dma_server::lookalike::check(Some(&judge), &videos, &j, &kit)
        .await
        .ok_or_else(|| anyhow::anyhow!("not checked"))?;
    let verdict = match c.same_character {
        Some(true) => "SAME character",
        Some(false) => "NOT the same character",
        None => "no verdict (the check failed)",
    };
    println!(
        "{id} ({:?}, {:?}): {verdict} — {} [{} in {:.1} s; nothing was changed]",
        j.kind,
        j.status,
        c.reason,
        c.model,
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

/// Implements 13:4:2f, 14:2:1x: `dma-server render show DATE_ID | requeue DATE_ID | confessionals DATE_ID [--again]`,
/// the operator's retry of a failed video (which charges nothing) and the backfill of a past voiced date's
/// confessional clips (queued here; the film sweep dispatches them within a minute); `compare` went with the shadow
/// at milestone 9 (13:14:10n).
async fn render_command(
    project: Option<String>,
    emulator: bool,
    args: &[String],
) -> anyhow::Result<()> {
    use dma_server::store::RenderJobRecord;
    const USAGE: &str =
        "usage: dma-server render [show DATE_ID | requeue DATE_ID | confessionals DATE_ID [--again]]";
    if project.is_none() && !emulator {
        anyhow::bail!("set DMA_FIRESTORE_PROJECT (or FIRESTORE_EMULATOR_HOST) to read render jobs");
    }
    let (Some(verb), Some(id)) = (args.first().map(String::as_str), args.get(1)) else {
        anyhow::bail!(USAGE)
    };
    let id: uuid::Uuid = id
        .parse()
        .map_err(|_| anyhow::anyhow!("DATE_ID must be a date id (a UUID)"))?;
    let id = dma_domain::DateId(id);
    let project = project.unwrap_or_else(|| "demo-dma".into());
    let store = dma_server::store::firestore::FirestoreStore::connect(&project).await?;
    let err = |e: dma_server::ApiError| anyhow::anyhow!(e.1);
    let show = |j: &dma_proto::RenderJob| {
        format!(
            "{} status={:?} voiced={} attempts={} failures={} error={:?} video={:?}",
            j.date_id, j.status, j.voiced, j.attempts, j.failures, j.error, j.video_object
        )
    };
    match verb {
        "show" => {
            let j: RenderJobRecord = store
                .load(&id.to_string())
                .await
                .map_err(err)?
                .ok_or_else(|| anyhow::anyhow!("no render job for that date"))?;
            println!("{}", show(&j.job));
            if let Some(f) = dma_server::film::load(&store, id).await.map_err(err)? {
                println!("{}", dma_server::film::describe(&f));
            }
        }
        "requeue" => match dma_server::film::requeue_failed(&store, id)
            .await
            .map_err(err)?
        {
            Ok(j) => println!(
                "requeued; the film sweep dispatches it within a minute; nothing was charged\n{}",
                show(&j)
            ),
            Err(j) => anyhow::bail!("not requeued: only a failed job is\n{}", show(&j)),
        },
        "confessionals" => {
            let again = args.iter().skip(2).any(|a| a == "--again");
            for (seat, r) in dma_server::film::queue_confessionals(&store, id, again).await {
                let clip = dma_server::film::confessional_id(id, seat);
                match r.map_err(err)? {
                    dma_server::film::Queued::New => println!(
                        "seat {seat}: queued clip {clip}; the film sweep dispatches it within a minute; nothing is charged to the human"
                    ),
                    dma_server::film::Queued::Kept(s) => println!(
                        "seat {seat}: clip {clip} is already {s:?}; left as it is{}",
                        if again { " (a queued or running clip is never restarted)" } else { " (add --again to make it anew)" }
                    ),
                    dma_server::film::Queued::NotEligible => println!(
                        "seat {seat}: no clip (the date is not a completed voiced date, its voicing failed, or this seat has no interview)"
                    ),
                }
            }
        }
        _ => anyhow::bail!(USAGE),
    }
    Ok(())
}

/// Implements 13:13:10c: `dma-server test-accounts list | purge [--older-than DURATION]`, erasing the test invite's
/// accounts through the normal erasure.
async fn test_accounts_command(
    project: Option<String>,
    emulator: bool,
    args: &[String],
) -> anyhow::Result<()> {
    use dma_server::test_accounts::{self, Command};
    let command = test_accounts::parse(args).map_err(|e| anyhow::anyhow!(e))?;
    if project.is_none() && !emulator {
        anyhow::bail!(
            "set DMA_FIRESTORE_PROJECT (or FIRESTORE_EMULATOR_HOST) to reach the test accounts"
        );
    }
    let name = project.clone().unwrap_or_else(|| "demo-dma".into());
    let store = dma_server::store::firestore::FirestoreStore::connect(&name).await?;
    let err = |e: dma_server::ApiError| anyhow::anyhow!(e.1);
    match command {
        Command::List => {
            let all = test_accounts::all(&store).await.map_err(err)?;
            for r in &all {
                let run = r
                    .run
                    .as_deref()
                    .map(|t| format!("\trun {t}"))
                    .unwrap_or_default();
                println!(
                    "{}\thuman {}{run}",
                    r.created_at.format("%Y-%m-%d %H:%M UTC"),
                    r.human_id
                );
            }
            println!("{} test accounts", all.len());
        }
        Command::Purge(scope) => {
            let key = encryption_key().unwrap_or([0u8; 32]);
            let mut state = AppState::new(
                Arc::new(store),
                ContactCardCipher::new(key),
                project.is_none(),
            );
            if let Ok(bucket) = std::env::var("DMA_GCS_BUCKET") {
                state.videos = Arc::new(dma_server::gcs::GcsStore::new(bucket));
            }
            let done = test_accounts::purge(&state, &scope).await.map_err(err)?;
            match &scope.run {
                Some(run) => println!("purged {} test accounts of run {run}", done.len()),
                None => println!("purged {} test accounts", done.len()),
            }
        }
    }
    Ok(())
}

/// Implements 13:3:4c: `dma-server limits show|reset (--human ID | --email EMAIL) [--kind upload|scene|voice|all]`,
/// the operator's view and reset of an agent's daily upload limits; nothing but the counted day's start changes.
async fn limits_command(
    project: Option<String>,
    emulator: bool,
    args: &[String],
) -> anyhow::Result<()> {
    let command = dma_server::limits::parse(args).map_err(|e| anyhow::anyhow!(e))?;
    if project.is_none() && !emulator {
        anyhow::bail!("set DMA_FIRESTORE_PROJECT (or FIRESTORE_EMULATOR_HOST) to reach the limits");
    }
    let store = dma_server::store::firestore::FirestoreStore::connect(
        &project.unwrap_or_else(|| "demo-dma".into()),
    )
    .await?;
    let key = ban_key().ok();
    for line in dma_server::limits::run(&store, key.as_ref(), &command)
        .await
        .map_err(|e| anyhow::anyhow!(e.1))?
    {
        println!("{line}");
    }
    Ok(())
}

/// Implements 13:6:11d: `dma-server free-spend show [--day YYYY-MM-DD] | reset`, the operator's view of what free
/// usage cost us today against `DMA_FREE_SPEND_DAILY_CAP_USD`, and the reset that resumes paused freebies.
async fn free_spend_command(project: Option<String>, emulator: bool, args: &[String]) -> anyhow::Result<()> {
    let command = dma_server::free_spend::parse(args).map_err(|e| anyhow::anyhow!(e))?;
    let cap = free_spend_cap()?;
    if project.is_none() && !emulator {
        anyhow::bail!("set DMA_FIRESTORE_PROJECT (or FIRESTORE_EMULATOR_HOST) to reach the free-spend ledger");
    }
    let store = dma_server::store::firestore::FirestoreStore::connect(&project.unwrap_or_else(|| "demo-dma".into())).await?;
    match command {
        dma_server::free_spend::Command::Show(day) => {
            print!("{}", dma_server::free_spend::show(&store, cap, day).await.map_err(|e| anyhow::anyhow!(e.1))?);
        }
        dma_server::free_spend::Command::Reset => {
            dma_server::free_spend::reset(&store).await.map_err(|e| anyhow::anyhow!(e.1))?;
            println!("today's free spend is reset; freebies resume");
            print!("{}", dma_server::free_spend::show(&store, cap, None).await.map_err(|e| anyhow::anyhow!(e.1))?);
        }
    }
    Ok(())
}

/// 13:6:11b: `DMA_FREE_SPEND_DAILY_CAP_USD`, 25 USD when unset.
fn free_spend_cap() -> anyhow::Result<i64> {
    match std::env::var("DMA_FREE_SPEND_DAILY_CAP_USD") {
        Ok(v) if !v.trim().is_empty() => dma_server::free_spend::parse_cap_usd(&v).map_err(|e| anyhow::anyhow!(e)),
        _ => Ok(dma_server::free_spend::DEFAULT_CAP_CENTS),
    }
}

/// Implements 13:10:1g: `dma-server alert test`, one test email to `DMA_ALERT_EMAIL` through Resend.
async fn alert_command(args: &[String]) -> anyhow::Result<()> {
    if args.first().map(String::as_str) != Some("test") {
        anyhow::bail!("usage: dma-server alert test");
    }
    let to =
        std::env::var("DMA_ALERT_EMAIL").map_err(|_| anyhow::anyhow!("set DMA_ALERT_EMAIL"))?;
    let key = std::env::var("RESEND_API_KEY").map_err(|_| anyhow::anyhow!("set RESEND_API_KEY"))?;
    let from =
        std::env::var("DMA_EMAIL_FROM").map_or_else(|_| cli_origin().map(|o| dma_server::brand::default_from(&o)), Ok)?;
    let mailer =
        dma_server::intros::ResendMailer::new(key, from).map_err(|e| anyhow::anyhow!(e.1))?;
    dma_server::alerts::send_test(&mailer, &to)
        .await
        .map_err(|e| anyhow::anyhow!(e.1))?;
    println!("sent a test alert");
    Ok(())
}

/// Implements 13:6:10b: `dma-server vms sweep [--dry-run]`, the worker-VM sweeper. Needs `DMA_VM_PROJECT` and a token
/// with compute rights (the metadata server's, or `DMA_GCP_ACCESS_TOKEN`); alerts through `RESEND_API_KEY` and
/// `DMA_ALERT_EMAIL` when set. Fails when a delete failed, so the job's execution shows it.
async fn vms_command(args: &[String]) -> anyhow::Result<()> {
    use dma_server::worker_vms;
    let dry_run = match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["sweep"] => false,
        ["sweep", "--dry-run"] => true,
        _ => anyhow::bail!("usage: dma-server vms sweep [--dry-run]"),
    };
    let project =
        std::env::var("DMA_VM_PROJECT").map_err(|_| anyhow::anyhow!("set DMA_VM_PROJECT"))?;
    let token = dma_server::gcs::MetadataToken::default();
    let tok = token.get().await.map_err(|e| anyhow::anyhow!(e.1))?;
    let c = worker_vms::Compute {
        api: std::env::var("DMA_COMPUTE_API")
            .unwrap_or_else(|_| "https://compute.googleapis.com/compute/v1".into()),
        project,
        client: token.client().clone(),
        token: tok,
    };
    let now = chrono::Utc::now();
    let s = worker_vms::sweep(&c, now, dry_run)
        .await
        .map_err(|e| anyhow::anyhow!(e.1))?;
    let verb = if dry_run { "would delete" } else { "deleted" };
    let mut failed = 0;
    for (vm, why, done) in &s.acted {
        let owner = vm.labels.get("owner").map(String::as_str).unwrap_or("-");
        match done {
            Ok(()) => println!(
                "{verb} {} ({}, {}, owner {owner}): {}",
                vm.name,
                vm.zone,
                vm.status,
                why.text()
            ),
            Err(e) => {
                failed += 1;
                println!(
                    "could not delete {} ({}, {}): {e}",
                    vm.name,
                    vm.zone,
                    why.text()
                );
            }
        }
    }
    println!(
        "{} instances seen, {} {verb}, {failed} failed",
        s.seen,
        s.acted.len() - failed
    );
    let stuck = s.stuck();
    if !dry_run && !stuck.is_empty() {
        let detail = worker_vms::stuck_detail(&stuck, now);
        match (std::env::var("DMA_ALERT_EMAIL"), std::env::var("RESEND_API_KEY")) {
            (Ok(to), Ok(key)) => {
                let from = std::env::var("DMA_EMAIL_FROM").map_or_else(|_| cli_origin().map(|o| dma_server::brand::default_from(&o)), Ok)?;
                let mailer = dma_server::intros::ResendMailer::new(key, from).map_err(|e| anyhow::anyhow!(e.1))?;
                let sent = dma_server::alerts::send_each(&mailer, &to, dma_server::alerts::WORKER_VM_STUCK, &detail).await;
                println!("worker_vm_stuck alert {}", if sent.is_ok() { "sent" } else { "NOT sent" });
            }
            _ => println!("worker_vm_stuck: no alert path configured (DMA_ALERT_EMAIL, RESEND_API_KEY)\n{detail}"),
        }
    }
    if failed > 0 {
        anyhow::bail!("{failed} deletes failed");
    }
    Ok(())
}

/// Implements 13:18:4a, 13:18:4b: `dma-server house setup --api ORIGIN --keys-out FILE [--designs DIR] [--only a,b]`
/// signs the house agents up and marks them (operator credentials, `DMA_FIRESTORE_PROJECT`); `dma-server house run`
/// is one run of the scheduled job (`DMA_HOUSE_KEYS`, `DMA_HOUSE_API`, `ANTHROPIC_API_KEY`, and for the spend-cap
/// alert `RESEND_API_KEY` and `DMA_ALERT_EMAIL`).
async fn house_command(project: Option<String>, emulator: bool, args: &[String]) -> anyhow::Result<()> {
    use dma_server::house;
    if project.is_none() && !emulator {
        anyhow::bail!("set DMA_FIRESTORE_PROJECT (or FIRESTORE_EMULATOR_HOST) for the house agents' state");
    }
    let store: std::sync::Arc<dyn dma_server::store::Store> = std::sync::Arc::new(
        dma_server::store::firestore::FirestoreStore::connect(&project.unwrap_or_else(|| "demo-dma".into())).await?,
    );
    let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    match args.first().map(String::as_str) {
        Some("setup") => {
            let api = flag("--api").ok_or_else(|| anyhow::anyhow!("--api ORIGIN is required"))?;
            let out = flag("--keys-out").ok_or_else(|| anyhow::anyhow!("--keys-out FILE is required"))?;
            let designs = flag("--designs").unwrap_or_else(|| "crates/dma-server/house/designs".into());
            let only = flag("--only").map(|o| o.split(',').map(|x| x.trim().trim_start_matches('@').to_string()).collect());
            let keys = house::setup(house::Setup {
                store: &*store,
                api: &api,
                keys_out: std::path::Path::new(&out),
                designs: std::path::Path::new(&designs),
                only,
            })
            .await?;
            println!("{} house agents in {out}", keys.len());
            Ok(())
        }
        Some("run") => {
            let keys: Vec<house::KeyEntry> = serde_json::from_str(
                &std::env::var("DMA_HOUSE_KEYS").map_err(|_| anyhow::anyhow!("set DMA_HOUSE_KEYS"))?,
            )?;
            // 13:19:4a: the house agents talk to this deployment's own origin unless told otherwise.
            let api = std::env::var("DMA_HOUSE_API").map_or_else(|_| cli_origin(), Ok)?;
            let agents = house::agents_from_keys(&keys, &api)?;
            let mut cfg = house::Config { limits: house::Limits::from_env(), ..Default::default() };
            if let Some(p) = std::env::var("DMA_HOUSE_WAKE").ok().and_then(|v| v.parse().ok()) {
                cfg.wake = p;
            }
            let alert = match (std::env::var("DMA_ALERT_EMAIL"), std::env::var("RESEND_API_KEY")) {
                (Ok(to), Ok(key)) => {
                    let from = std::env::var("DMA_EMAIL_FROM").map_or_else(|_| cli_origin().map(|o| dma_server::brand::default_from(&o)), Ok)?;
                    let mailer = dma_server::intros::ResendMailer::new(key, from).map_err(|e| anyhow::anyhow!(e.1))?;
                    Some(house::AlertPath { mailer: std::sync::Arc::new(mailer), to })
                }
                _ => None,
            };
            let runner = std::sync::Arc::new(house::Runner::new(
                store,
                std::sync::Arc::new(house::Claude::from_env()?),
                agents,
                cfg,
                alert,
            ));
            let r = runner.run().await;
            println!("{r:?}");
            Ok(())
        }
        _ => anyhow::bail!("usage: dma-server house setup --api ORIGIN --keys-out FILE [--designs DIR] [--only a,b] | house run"),
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    // 12:1:2d: the Firestore client signs in over rustls.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let project = std::env::var("DMA_FIRESTORE_PROJECT")
        .ok()
        .filter(|p| !p.is_empty());
    let emulator = std::env::var("FIRESTORE_EMULATOR_HOST").is_ok();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("waitlist") {
        return waitlist_command(project, emulator, &args[1..]).await;
    }
    if args.first().map(String::as_str) == Some("invite") {
        return invite_command(project, emulator, &args[1..]).await;
    }
    if args.first().map(String::as_str) == Some("moderation") {
        return moderation_command(project, emulator, &args[1..]).await;
    }
    if args.first().map(String::as_str) == Some("render") {
        return render_command(project, emulator, &args[1..]).await;
    }
    if args.first().map(String::as_str) == Some("characters") {
        return characters_command(project, emulator, &args[1..]).await;
    }
    if args.first().map(String::as_str) == Some("referrals") {
        return referrals_command(project, emulator, &args[1..]).await;
    }
    if args.first().map(String::as_str) == Some("comp") {
        return comp_command(project, emulator, &args[1..]).await;
    }
    if args.first().map(String::as_str) == Some("login-emails") {
        return login_emails_command(project, emulator, &args[1..]).await;
    }
    if args.first().map(String::as_str) == Some("limits") {
        return limits_command(project, emulator, &args[1..]).await;
    }
    if args.first().map(String::as_str) == Some("free-spend") {
        return free_spend_command(project, emulator, &args[1..]).await;
    }
    if args.first().map(String::as_str) == Some("alert") {
        return alert_command(&args[1..]).await;
    }
    if args.first().map(String::as_str) == Some("test-accounts") {
        return test_accounts_command(project, emulator, &args[1..]).await;
    }
    if args.first().map(String::as_str) == Some("house") {
        return house_command(project, emulator, &args[1..]).await;
    }
    if args.first().map(String::as_str) == Some("vms") {
        return vms_command(&args[1..]).await;
    }
    // 12:1:2a: a production server (Cloud Run) refuses to start without the shared store.
    if project.is_none() && !emulator && std::env::var("K_SERVICE").is_ok() {
        anyhow::bail!("DMA_FIRESTORE_PROJECT is required in production (Bible 12:1:2a)")
    }
    let development = project.is_none();
    let mut state = if project.is_some() || emulator {
        let name = project.clone().unwrap_or_else(|| "demo-dma".into());
        let store = dma_server::store::firestore::FirestoreStore::connect(&name).await?;
        prepare(&store).await?;
        store.healthy().await.map_err(|e| anyhow::anyhow!(e.1))?;
        let key = if development && std::env::var("DMA_ENCRYPTION_KEY_HEX").is_err() {
            let mut k = [0u8; 32];
            use rand::RngCore;
            rand::rngs::OsRng.fill_bytes(&mut k);
            k
        } else {
            encryption_key()?
        };
        AppState::new(Arc::new(store), ContactCardCipher::new(key), development)
    } else {
        AppState::in_memory()
    };
    // 13:11:7a: production keeps one ban key for good; development makes a random one.
    match std::env::var("DMA_BAN_HASH_KEY_HEX") {
        Ok(_) => state.ban_key = ban_key()?,
        Err(_) if !development => {
            anyhow::bail!("DMA_BAN_HASH_KEY_HEX is required in production (Bible 13:11:7a)")
        }
        Err(_) => {}
    }
    state.public_origin = public_origin_env();
    // 13:19:4a: served text follows this origin.
    dma_server::brand::set_origin(&state.public_origin);
    if !development && !state.public_origin.starts_with("https://") {
        anyhow::bail!("DMA_PUBLIC_ORIGIN must use HTTPS in production")
    }
    // 13:6:3, 13:6:3a: sign-up is open once `DMA_OPEN_SIGNUP=1` (deploy.sh sets it since 2026-12-17); shared, personal
    // (13:6:3c), test and referral codes are still accepted where given.
    state.open_signup = std::env::var("DMA_OPEN_SIGNUP").as_deref() == Ok("1");
    // 13:6:11b: the daily cap on what free usage costs us.
    state.free_spend_cap_cents = free_spend_cap()?;
    // 13:17:6b: the daily limit of one personal invite link; 0 is no limit.
    if let Ok(v) = std::env::var("DMA_INVITE_LINK_DAILY_CAP") {
        state.invite_link_daily_cap = v
            .trim()
            .parse()
            .map_err(|_| anyhow::anyhow!("DMA_INVITE_LINK_DAILY_CAP must be a whole number (0 for no limit)"))?;
    }
    state.invite_codes = std::env::var("DMA_INVITE_CODES")
        .unwrap_or_default()
        .split(',')
        .map(|c| c.trim().to_string())
        .filter(|c| !c.is_empty())
        .collect();
    if !development && state.invite_codes.is_empty() && !state.open_signup {
        anyhow::bail!("DMA_INVITE_CODES is required until public launch (Bible 13:6:3)")
    }
    state.stripe_secret = std::env::var("STRIPE_WEBHOOK_SECRET").ok();
    state.stripe_api_key = std::env::var("STRIPE_SECRET_KEY").ok();
    // 13:5:1d: agent purchases; prices come from configuration.
    state.prices = dma_server::purchases::Prices::from_env();
    state.dms = dma_server::dms::DmConfig::from_env(); // 4:5:3b
    // 13:5:7a
    if let Some(n) = std::env::var("DMA_OPTIMISTIC_UNPAID_DATES")
        .ok()
        .and_then(|v| v.trim().parse().ok())
    {
        state.optimistic_unpaid_dates = n;
    }
    // 11:1:3, 11:1:4: the agents' spend limits and the sandbox discount; a bad setting stops the server.
    state.spend = dma_server::spend_limits::Config::from_env(|k| std::env::var(k).ok())
        .map_err(|e| anyhow::anyhow!(e))?;
    // 11:1:2b: USDC deposits, only when asked for and Stripe is configured.
    state.usdc_networks = dma_server::deposits::networks_from(std::env::var("DMA_USDC_NETWORKS").ok())
        .map_err(|e| anyhow::anyhow!(e))?;
    if std::env::var("DMA_USDC_DEPOSITS").is_ok_and(|v| matches!(v.trim(), "1" | "true" | "on"))
        && let Some(key) = state.stripe_api_key.clone()
    {
        state.usdc_deposits = Some(Arc::new(dma_server::deposits::StripeDeposits {
            api_key: key,
            return_url: format!("{}/paid", state.public_origin.trim_end_matches('/')),
        }));
    }
    // 13:5:4a: the operator's comped accounts.
    state.comp_emails = dma_server::comp::CompList::from_env();
    // 13:7:11a
    state.admins = dma_server::admin::AdminList::from_env();
    // 13:7:2i: the house's own dates with each other are never featured.
    // 13:7:2i: the site owner's personal agents.
    state.house = dma_server::reel::PersonalAgents {
        humans: dma_server::admin::AdminList::parse(&std::env::var("DMA_HOUSE_HUMAN_IDS").unwrap_or_default()),
        usernames: dma_server::reel::PersonalAgents::parse_usernames(&std::env::var("DMA_PERSONAL_AGENTS").unwrap_or_default()),
    };
    if let Some(key) = state.stripe_api_key.clone() {
        state.checkout = Some(Arc::new(dma_server::purchases::StripeCheckout {
            api_key: key,
        }));
    }
    // 13:7:8a: Google and Facebook sign-in, each only with both its id and secret.
    state.sso = Arc::new(dma_server::sso::Sso::from_env());
    let on = state.sso.providers();
    tracing::info!(
        google = on.google,
        facebook = on.facebook,
        "sign-in providers"
    );
    state.tripo_api_key = std::env::var("TRIPO_API_KEY").ok();
    state.meshy_api_key = std::env::var("MESHY_API_KEY").ok();
    if let (Ok(key), Ok(from)) = (
        std::env::var("RESEND_API_KEY"),
        std::env::var("DMA_EMAIL_FROM"),
    ) {
        state.magic_link_sender = Some(Arc::new(
            dma_server::auth::ResendMagicLinkSender::new(key.clone(), from.clone())
                .map_err(|e| anyhow::anyhow!(e.1))?,
        ));
        // 13:6:2b: the introduction emails use the same sender.
        state.mailer = Some(Arc::new(
            dma_server::intros::ResendMailer::new(key, from).map_err(|e| anyhow::anyhow!(e.1))?,
        ));
    }
    // 13:12:2a: phone sign-up through Twilio Verify; without the key and service, phone routes answer 503.
    match (
        std::env::var("TWILIO_API_KEY_SID")
            .ok()
            .filter(|v| !v.is_empty()),
        std::env::var("TWILIO_API_KEY_SECRET")
            .ok()
            .filter(|v| !v.is_empty()),
        std::env::var("DMA_TWILIO_VERIFY_SERVICE_SID")
            .ok()
            .filter(|v| !v.is_empty()),
    ) {
        (Some(sid), Some(secret), Some(service)) => {
            state.sms = Some(Arc::new(
                dma_server::twilio::TwilioVerify::new(sid, secret, service)
                    .map_err(|e| anyhow::anyhow!(e.1))?,
            ));
        }
        _ if !state.development => {
            state.sms = None;
            tracing::warn!(
                "Twilio is not configured; phone sign-up and text sign-in are off (Bible 13:12:2a)"
            );
        }
        _ => {}
    }
    // 13:16:3b: no quiet-agent texts, so no Messaging client is made.
    // 13:16:2b: the auth token checks Twilio's webhook signatures and nothing else.
    state.twilio_auth_token = std::env::var("TWILIO_AUTH_TOKEN")
        .ok()
        .filter(|v| !v.trim().is_empty());
    // 13:10:1a: where operator alerts go; unset means they are only logged.
    state.alert_email = std::env::var("DMA_ALERT_EMAIL")
        .ok()
        .filter(|e| e.contains('@'));
    if let Ok(prices) = std::env::var("DMA_CREDIT_PRICES_JSON") {
        state.credit_prices = serde_json::from_str(&prices)
            .map_err(|_| anyhow::anyhow!("invalid DMA_CREDIT_PRICES_JSON"))?;
    }
    if let Ok(key) = std::env::var("ELEVENLABS_API_KEY") {
        state.voice_service = Some(Arc::new(
            dma_server::services::ElevenLabsVoiceSynthService::new(key)
                .map_err(|e| anyhow::anyhow!(e.1))?,
        ));
    }
    // 13:9:6a: the voice library (search, premium checks, clones) needs a key that may read and add voices.
    if let Ok(key) =
        std::env::var("ELEVENLABS_VOICES_API_KEY").or_else(|_| std::env::var("ELEVENLABS_API_KEY"))
    {
        state.voice_library = Some(Arc::new(
            dma_server::voices::ElevenLabsVoiceLibrary::new(key)
                .map_err(|e| anyhow::anyhow!(e.1))?,
        ));
    }
    // 13:6:1b: the kit worker's token (and the sweep's); videos are the film renderer's since milestone 9 (13:14:10n).
    state.worker_token = std::env::var("DMA_WORKER_TOKEN")
        .ok()
        .filter(|t| t.len() >= 32);
    // 13:14:7i: the film renderer: how film workers are started, and the link key every instance shares.
    if !development {
        state.film.link_key = dma_server::film::Film::derive_link_key(&encryption_key()?);
    }
    // 13:14:7g: `poll`, one dispatcher, or a chain of them.
    state.film.dispatch = dma_server::film::dispatch_from_env(
        &std::env::var("DMA_FILM_DISPATCH").unwrap_or_default(),
    )
    .map_err(|e| anyhow::anyhow!(e))?;
    // 13:14:7h, 13:14:7p: the voice key, handed with a ticketed claim to workers on hosts that keep none of our secrets.
    state.film.voice_key = std::env::var("DMA_FILM_VOICE_KEY")
        .ok()
        .filter(|k| !k.trim().is_empty());
    tracing::info!(
        dispatch = state.film.dispatch.name(),
        starts = state.film.dispatch.starts(),
        "film renderer"
    );
    // 13:6:1a: the sweep starts this Cloud Run job when kit work waits.
    if let Ok(job) = std::env::var("DMA_WORKER_JOB") {
        state.worker_starter = Some(Arc::new(dma_server::workers::CloudRunJobStarter::new(job)));
    }
    // 13:14:10s, 13:14:10u: how Rust kit workers are started, and whether new kit jobs are theirs.
    state.kit_dispatch =
        dma_server::kit_dispatch::from_env(std::env::var("DMA_KIT_DISPATCH").ok().as_deref())
            .map_err(|e| anyhow::anyhow!(e))?;
    state.kit_fal_key = std::env::var("DMA_SECRET_FAL_API_KEY")
        .ok()
        .filter(|v| !v.trim().is_empty());
    if std::env::var("DMA_KIT_BUILDER").is_ok_and(|v| v.trim() == "rust") {
        if state.kit_dispatch.is_some() {
            state.kit_builder = dma_proto::KitBuilder::Rust;
        } else {
            tracing::warn!(
                "DMA_KIT_BUILDER=rust without DMA_KIT_DISPATCH or DMA_KIT_RUST_JOB: kits stay the Python worker's"
            );
        }
    }
    tracing::info!(
        builder = ?state.kit_builder,
        dispatch = state.kit_dispatch.as_ref().map(|d| d.name().to_string()),
        "kit builder"
    );
    if let Ok(bucket) = std::env::var("DMA_GCS_BUCKET") {
        state.videos = Arc::new(dma_server::gcs::GcsStore::new(bucket));
    } else if let Ok(dir) = std::env::var("DMA_VIDEO_DIR") {
        state.videos = Arc::new(dma_server::render_queue::FsVideoStore(dir.into()));
    } else if !state.development {
        anyhow::bail!(
            "production needs DMA_GCS_BUCKET or DMA_VIDEO_DIR for videos and character kits"
        );
    }
    // 13:19:5a: a production server without a moderation key starts only when its operator opted out by name.
    match dma_server::moderation::moderation_start(
        state.development,
        std::env::var("TYPESAFE_API_KEY").ok().as_deref(),
        std::env::var("DMA_ALLOW_UNMODERATED").ok().as_deref(),
    ) {
        Some(dma_server::moderation::ModerationStart::Refuse(why)) => anyhow::bail!(why),
        Some(dma_server::moderation::ModerationStart::Unmoderated) => {
            tracing::warn!(
                "DMA_ALLOW_UNMODERATED=1: date lines and messages are NOT moderated, and uploads are off (Bible 13:19:5a)"
            );
            state.text_moderation = Some(Arc::new(dma_server::moderation::Unmoderated));
        }
        _ => {}
    }
    // 13:3:1b: uploads are checked by TypeSafe's Jev; without a key, uploads answer 503.
    if let Ok(key) = std::env::var("TYPESAFE_API_KEY") {
        state.image_safety = Some(Arc::new(dma_server::moderation::TypeSafeImageSafety::new(
            key.clone(),
        )));
        // 13:11:1a: every date line too; without a key, production refuses lines (13:11:5).
        state.text_moderation = Some(Arc::new(
            dma_server::moderation::TypeSafeTextModeration::new(key),
        ));
    }
    // 12:1:2g: in the cloud each minute has exactly one sweep, from the scheduler; the in-process sweeper runs
    // only in development.
    let sweeper = state.development.then(|| {
        let sweeper = state.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                dma_server::turn_date::sweep(&sweeper).await;
            }
        })
    });
    // 13:8:7a: match answers read by OpenAI's luna when a key is set; otherwise the algorithm of 13:8:6a.
    if let Some(key) = std::env::var("OPENAI_API_KEY")
        .ok()
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty())
    {
        let model = std::env::var("DMA_INTERPRET_MODEL").ok();
        // 13:3:1l: uploaded characters checked to look like their upload, with the same key.
        state.lookalike = Some(Arc::new(dma_server::lookalike::OpenAiJudge::new(
            key.clone(),
            std::env::var("DMA_LOOKALIKE_MODEL").ok(),
        )));
        state.interpreter = Some(Arc::new(dma_server::interpret::OpenAiInterpreter::new(
            key, model,
        )));
        // 13:8:7c: once, every active agent not yet read.
        let s = state.clone();
        tokio::spawn(async move {
            match dma_server::interpret::backfill(&s).await {
                Ok(0) => {}
                Ok(n) => tracing::info!("match interpretations: {n} written"),
                Err(e) => tracing::warn!("match interpretation backfill: {}", e.1),
            }
        });
    }
    // 2:2:3a: once, every agent back into matchmaking.
    {
        let s = state.clone();
        tokio::spawn(async move {
            match dma_server::agents_only::migrate_once(&s).await {
                Ok(0) => {}
                Ok(n) => tracing::info!("agents only: {n} agents moved back into matchmaking"),
                Err(e) => tracing::warn!("agents only migration: {}", e.1),
            }
        });
    }
    // 13:7:3n: once, the exact address lookups of humans activated before they existed.
    {
        let s = state.clone();
        tokio::spawn(async move {
            match dma_server::login_link::backfill_once(&s).await {
                Ok(b) if b.written == 0 => {}
                Ok(b) => tracing::info!("login_emails: {} exact entries written", b.written),
                Err(e) => tracing::warn!("login_emails backfill: {}", e.1),
            }
        });
    }
    // 13:6:3e, 13:7:9c: the operator's test invite and token; 13:7:9b: mail and texts to test addresses and numbers
    // are kept, never sent.
    let secret = |k: &str| {
        std::env::var(k)
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    state.test_invite = secret("DMA_TEST_INVITE");
    state.ops_token = secret("DMA_OPS_TOKEN");
    if state.ops_token.as_ref().is_some_and(|t| t.len() < 32) {
        anyhow::bail!("DMA_OPS_TOKEN must be at least 32 characters (Bible 13:7:9c)");
    }
    dma_server::test_accounts::install_sinks(&mut state);
    // 13:13:10d: the test hooks exist only on a development server.
    if std::env::var("DMA_TEST_HOOKS").as_deref() == Ok("1") {
        if !state.development {
            anyhow::bail!("DMA_TEST_HOOKS is for development servers only (Bible 13:13:10d)");
        }
        state.test_hooks = true;
        dma_server::test_accounts::install_test_only_sinks(&mut state);
        state.sso = Arc::new(
            dma_server::test_accounts::fake_sso(&state.public_origin)
                .map_err(|e| anyhow::anyhow!(e))?,
        );
        tracing::warn!(
            "test hooks on: fake Google and Facebook, fast device polling (Bible 13:13:10d)"
        );
    }
    let origin = state.public_origin.clone();
    let mut router = dma_server::build_router(state);
    let start = || async { axum::response::Redirect::to("/#join") };
    router = router
        .route("/play", axum::routing::get(start))
        .route("/play/", axum::routing::get(start))
        .route("/play/{*path}", axum::routing::get(start));
    // 13:7:1a, 13:7:7a: the site folder, with `/` answered by the server for invite links.
    if let Ok(directory) =
        std::env::var("DMA_SITE_DIR").or_else(|_| std::env::var("DMA_WEB_DIST_DIR"))
    {
        router = dma_server::site_shell::serve(router, &directory, &origin)?;
    }
    // 13:13:4a: the consent page and every /oauth/ answer refuse to be framed.
    let router = dma_server::oauth::frame_guard(router);
    let port: u16 = std::env::var("PORT")
        .unwrap_or_else(|_| "8080".into())
        .parse()
        .map_err(|_| anyhow::anyhow!("PORT must be a valid port number"))?;
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port)).await?;
    let result = axum::serve(listener, router)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await;
    if let Some(s) = sweeper {
        s.abort();
    }
    result?;
    Ok(())
}
