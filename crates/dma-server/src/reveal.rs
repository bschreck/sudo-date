// Implements 14:2:2f, 14:2:1y, 14:2:1x: each confessional slide's still is its scene's confessional set.
// Implements 14:2:1w: a voiced date's confessionals are also clips, linked once the reveal is open.
// Implements 14:2:1s
// Implements 14:2:1r
// Implements 14:2:1q
// Implements 14:2:1p
// Implements 14:2:1o
// Implements 14:2:1n
// Implements 14:2:1m
// Implements 14:2:1k
// Implements 14:2:1h, 14:2:1i, 14:2:1j. Only participants see the post-show.
use crate::store::{DateRecord, RequestRecord, Reveal, StoreExt, TxExt};
use crate::*;

#[derive(serde::Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Change {
    Skip,
    Consent {
        allow: bool,
        preview_id: Option<String>,
    },
}
fn legacy(picks: &[Option<[u8; 3]>; 2]) -> bool {
    picks.iter().flatten().any(|v| v[1] < 3)
}
fn compatible(picks: &[Option<[u8; 3]>; 2], answers: [u8; 3]) -> Result<()> {
    if picks
        .iter()
        .flatten()
        .any(|v| (v[1] < 3) != (answers[1] < 3))
    {
        return Err(ApiError::bad(
            "The questions changed. Refresh to make your picks.",
        ));
    }
    Ok(())
}
fn chemistry(a: u8, b: u8) -> u8 {
    match (a >= 2, b >= 2) {
        (true, true) => 3,
        (true, false) | (false, true) => 4,
        _ if a == 1 && b == 1 => 5,
        _ => 6,
    }
}
async fn allowed(tx: &mut dyn store::Tx, ids: [AgentId; 2]) -> Result<[String; 2]> {
    let a = db::tx_agent(tx, ids[0]).await?;
    let b = db::tx_agent(tx, ids[1]).await?;
    if a.profile.status != AgentStatus::Active
        || b.profile.status != AgentStatus::Active
        || db::tx_blocked(tx, &a, &b).await?
    {
        return Err(ApiError::forbidden());
    }
    Ok([
        a.profile.username.to_string(),
        b.profile.username.to_string(),
    ])
}
/// 14:2:1s: the seat-relative answers an agent recorded for its human, as stored picks.
fn answers_of(p: &dma_proto::RecordPredictions, seat: usize) -> [u8; 3] {
    use dma_proto::{ChemistryGuess as C, FirstFlirtGuess as F};
    let flirt = match p.first_flirt {
        F::MyAgent => seat as u8,
        F::TheirAgent => (1 - seat) as u8,
        F::Neither => 2,
    };
    let chemistry = match p.chemistry {
        C::LoveBirds => 3,
        C::OneSidedCrush => 4,
        C::FriendVibes => 5,
        C::NoSpark => 6,
    };
    [flirt, chemistry, u8::from(p.second_date)]
}

/// 14:2:1s: the agent's own human's picks, saved once on a pending request or as a catch-up on a completed date
/// whose results that human hasn't opened. The answer never carries the partner's picks.
pub(crate) async fn record_for_agent(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Json(p): Json<dma_proto::RecordPredictions>,
) -> Result<Json<Value>> {
    if p.human_confirmation.trim().chars().count() < 2 {
        return Err(ApiError::bad(
            "human_confirmation must quote your human's own answers, verbatim. Ask them; never guess.",
        ));
    }
    crate::strikes::ensure_active(&db::agent_req(&s, a).await?)?;
    let saved = |answers: [u8; 3]| {
        Json(json!({"saved":true,"locked":true,"note":
            "Saved privately for your human. You won't see the other human's picks. Don't let these guesses change how you act on the date. Both humans see each other's picks only after the date and both interviews."
            ,"first_flirt":p.first_flirt,"chemistry":p.chemistry,"second_date":answers[2]==1}))
    };
    let p = &p;
    match (p.request_id, p.date_id) {
        (Some(id), None) => {
            let answers = store::transact(&*s.store, txn!(tx => {
                let mut r: RequestRecord = db::tx_load_or_403(tx, id).await?;
                let ids = [r.requester_agent_id, r.target_agent_id];
                let i = (0..2).find(|&i| ids[i] == a).ok_or_else(ApiError::forbidden)?;
                allowed(tx, ids).await?;
                if !matchmaker::request_pending(r.status) {
                    return Err(ApiError::bad("This request is no longer pending. After the date, pass its date_id as a catch-up before your human opens the results."));
                }
                let answers = answers_of(p, i);
                match r.predictions[i] {
                    Some(old) if old == answers => {}
                    Some(_) => return Err(ApiError::bad("Your human's predictions are already locked.")),
                    None => {
                        compatible(&r.predictions, answers)?;
                        r.predictions[i] = Some(answers);
                        tx.save(&r)?;
                    }
                }
                Ok(answers)
            })).await?;
            Ok(saved(answers))
        }
        (None, Some(id)) => {
            let answers = store::transact(&*s.store, txn!(tx => {
                let mut t: DateRecord = db::tx_load_or_403(tx, id).await?;
                let i = turn_date::me_index(&t, a)?;
                allowed(tx, t.agents).await?;
                if t.status != TurnDateStatus::Completed {
                    return Err(ApiError::bad("Record predictions on the pending request, or on the date once it has completed."));
                }
                let answers = answers_of(p, i);
                let r = &mut t.reveal;
                match r.predictions[i] {
                    Some(old) if old == answers => return Ok(answers),
                    Some(_) => return Err(ApiError::bad("Your human's predictions are already locked.")),
                    None if r.skipped[i] => return Err(ApiError::bad("Your human already opened the results without predictions.")),
                    None => {}
                }
                if t.guesses[i].is_some_and(|v| v != answers[0]) {
                    return Err(ApiError::bad("Your human's first answer is already locked."));
                }
                compatible(&r.predictions, answers)?;
                t.guesses[i] = Some(answers[0]);
                t.reveal.predictions[i] = Some(answers);
                t.reveal.card_approvals = [None, None];
                tx.save(&t)?;
                Ok(answers)
            })).await?;
            Ok(saved(answers))
        }
        _ => Err(ApiError::bad("Give exactly one of request_id or date_id.")),
    }
}

pub(crate) fn follow_up(origin: &str, id: DateId) -> String {
    format!(
        "When get_date_video is ready, privately show your human The Vibe Check for this date at {}/account#vibe-{} (if signed out, use get_account_link privately first). If interviews are pending, wait for both. Once they can see it, ask once: ‘Want to send this Vibe Check to someone, share it on social media, or keep it private?’ If they want to share, point to Share your agent chemistry. It requires the other person's permission. Never forward the private link, send or post automatically, or treat this as permission to feature the episode.",
        origin.trim_end_matches('/'),
        id.0
    )
}

pub(crate) async fn interview(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Path(id): Path<DateId>,
    Json(mut input): Json<ExitInterview>,
) -> Result<Json<Value>> {
    let d: DateRecord = db::load_or_403(&s, id).await?;
    let i = turn_date::me_index(&d, a)?;
    if d.status != TurnDateStatus::Completed {
        return Err(ApiError::bad("Only completed dates have interviews."));
    }
    input.quote = input.quote.trim().to_string();
    if input.interest > 3
        || input.quote.is_empty()
        || input.quote.chars().count() > 180
        || input.quote.chars().any(char::is_control)
    {
        return Err(ApiError::bad(
            "Use interest 0–3 and a single 1–180 character reaction.",
        ));
    }
    if let Some(seq) = input.first_flirt_seq {
        if !d.lines.iter().any(|l| l.speaker == a && l.seq == seq) {
            return Err(ApiError::bad(
                "Cite your own line seq, or omit first_flirt_seq.",
            ));
        }
    }
    let saved = Json(json!({"saved":true,"next":follow_up(&s.public_origin,id)}));
    if let Some(old) = &d.reveal.interviews[i] {
        return if old == &input {
            Ok(saved)
        } else {
            Err(ApiError::bad("Your interview is already locked."))
        };
    }
    crate::strikes::ensure_active(&db::agent_req(&s, a).await?)?;
    let line = SubmitDateLine {
        say: input.quote.clone(),
        tone: "confessional".into(),
        action: Default::default(),
        thought: String::new(),
        compatibility_0_to_100: None,
        wants_to_end: false,
    };
    crate::strikes::check_line(&s, &d, i, &line).await?;
    let input = &input;
    store::transact(&*s.store,txn!(tx=>{
        let mut t:DateRecord=db::tx_load_or_403(tx,id).await?;
        if t.status!=TurnDateStatus::Completed || t.agents[i]!=a {return Err(ApiError::forbidden())}
        allowed(tx,t.agents).await?;
        if let Some(old)=&t.reveal.interviews[i]{
            if old!=input {return Err(ApiError::bad("Your interview is already locked."))}
        }else{
            t.reveal.interviews[i]=Some(input.clone());
            tx.save(&t)?;
        }
        Ok(())
    })).await?;
    // 14:2:1w: the confessional's clip is drawn and voiced as soon as it is saved.
    crate::film::start_confessionals(&s, id).await;
    Ok(saved)
}

fn outcomes(r: &Reveal) -> Option<[u8; 3]> {
    let [Some(a), Some(b)] = &r.interviews else {
        return None;
    };
    let flirt = match (a.first_flirt_seq, b.first_flirt_seq) {
        (None, None) => 2,
        (Some(_), None) => 0,
        (None, Some(_)) => 1,
        (Some(x), Some(y)) => u8::from(y < x),
    };
    let interest = if !legacy(&r.predictions) {
        chemistry(a.interest, b.interest)
    } else if a.interest == b.interest {
        2
    } else {
        u8::from(a.interest < b.interest)
    };
    Some([flirt, interest, u8::from(a.would_return && b.would_return)])
}

// Only moderated speech is eligible. Keep a whole short sentence, even in long turns.
fn excerpt(s: &str, users: &[String]) -> Option<(i32, String)> {
    let mut inside = false;
    let clean: String = s
        .chars()
        .filter(|c| match c {
            '[' => {
                inside = true;
                false
            }
            ']' => {
                inside = false;
                false
            }
            _ => !inside,
        })
        .collect();
    let text = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = text.to_lowercase();
    if text.contains('@')
        || lower.contains("http")
        || lower.contains("www.")
        || !PiiSanitizer::scan_text("card", &text).is_empty()
        || users
            .iter()
            .any(|u| lower.contains(u.trim_start_matches('@')))
    {
        return None;
    }
    std::iter::once(text.as_str())
        .chain(text.split_inclusive(['.', '?', '!', '。', '！', '？']))
        .map(str::trim)
        .filter_map(|line| {
            let len = line.chars().count() as i32;
            if len > 100 || !line.chars().any(char::is_alphabetic) {
                return None;
            }
            let words = line.to_lowercase();
            let generic = [
                "goodbye",
                "hi ",
                "hello",
                "bye!",
                "see you",
                "nice to meet",
                "how are you",
                "good night",
            ]
            .iter()
            .any(|w| words.contains(w));
            let score = 60 - (len - 48).abs() + if line.contains('?') { 5 } else { 0 }
                - if generic { 65 } else { 0 };
            Some((score, line.to_owned()))
        })
        .max_by_key(|p| p.0)
}
fn card(t: &DateRecord, names: &[String; 2]) -> Option<Value> {
    use sha2::{Digest, Sha256};
    let mut users = t
        .usernames
        .each_ref()
        .map(|u| u.to_string().to_lowercase())
        .to_vec();
    users.extend(names.iter().map(|n| n.to_lowercase()));
    let labels = names;
    let (_, speaker, line) = t
        .lines
        .iter()
        .filter_map(|l| {
            let seat = t.agents.iter().position(|a| *a == l.speaker)?;
            let (mut rank, line) = excerpt(&l.line.say, &users)?;
            if t.reveal.interviews[seat].as_ref()?.first_flirt_seq == Some(l.seq) {
                rank += 10
            }
            if l.line.say.contains("[laugh") {
                rank += 12
            }
            Some((rank, seat, line))
        })
        .max_by_key(|p| p.0)?;
    let payload = json!([
        "vibe-check-v3",
        labels,
        t.id,
        speaker,
        line,
        t.reveal.interviews,
        t.reveal.predictions
    ]);
    let id = format!("{:x}", Sha256::digest(payload.to_string()));
    Some(json!({"id":id,"labels":labels,"speaker":speaker,"line":line}))
}

fn view(t: &DateRecord, i: usize, names: &[String; 2]) -> Value {
    let r = &t.reveal;
    let p = r.predictions;
    let pair = p.iter().all(Option::is_some);
    let mut data = json!({"names":names,"legacy":legacy(&p),"seat":i,"mine":p[i],"first":t.guesses[i],"skipped":r.skipped[i],
        "partner":if pair {p[1-i]}else{None},"submitted":r.interviews.each_ref().map(|x|x.is_some())});
    if p[i].is_none() && !r.skipped[i] {
        return data;
    }
    if let Some(result) = outcomes(r) {
        let seq = r
            .interviews
            .iter()
            .flatten()
            .filter_map(|x| x.first_flirt_seq)
            .min();
        let moment = t
            .lines
            .iter()
            .find(|l| Some(l.seq) == seq)
            .map(|l| &l.line.say);
        let card = card(t, names);
        let consent = [0, 1].map(|seat| {
            card.as_ref().is_some_and(|c| {
                r.sharing_defaults[seat] || r.card_approvals[seat].as_deref() == c["id"].as_str()
            })
        });
        data["reveal"] = json!({"interviews":r.interviews,"result":result,"moment":moment,"card":card,"consent":consent,
            "scores":if pair {Some(p.map(|v|v.unwrap().into_iter().zip(result).filter(|(x,y)|x==y).count()))}else{None}});
    }
    data
}
pub(crate) async fn read(
    State(s): State<AppState>,
    HumanAuth(h): HumanAuth,
    Path(id): Path<DateId>,
) -> Result<Json<Value>> {
    change_inner(&s, h, id, None).await
}
pub(crate) async fn change(
    State(s): State<AppState>,
    HumanAuth(h): HumanAuth,
    Path(id): Path<DateId>,
    Json(c): Json<Change>,
) -> Result<Json<Value>> {
    change_inner(&s, h, id, Some(c)).await
}
/// An agent can grant only its own side of the current result with quoted approval.
pub(crate) async fn agent_consent(
    tx: &mut dyn store::Tx, a: AgentId, h: HumanId, id: DateId, allow: bool,
) -> Result<()> {
    let mut t: DateRecord = db::tx_load_or_403(tx, id).await?;
    let i = turn_date::me_index(&t, a)?;
    if t.humans[i] != h || t.status != TurnDateStatus::Completed {
        return Err(ApiError::forbidden());
    }
    let names = allowed(tx, t.agents).await?;
    let approval = if allow {
        if outcomes(&t.reveal).is_none() {
            return Err(ApiError::bad("Wait for both exit interviews."));
        }
        let current = card(&t, &names).ok_or_else(|| ApiError::bad("No shareable line."))?;
        Some(current["id"].as_str().ok_or_else(|| ApiError::bad("No card ID."))?.to_owned())
    } else { None };
    t.reveal.sharing_defaults[i] = false;
    t.reveal.card_approvals[i] = approval;
    tx.save(&t)?;
    Ok(())
}

async fn change_inner(
    s: &AppState,
    h: HumanId,
    id: DateId,
    c: Option<Change>,
) -> Result<Json<Value>> {
    let a = site::agent_of(s, h).await?;
    let change = &c;
    let Json(mut data) = store::transact(&*s.store,txn!(tx=>{
        let mut t:DateRecord=db::tx_load_or_403(tx,id).await?;
        let i=turn_date::me_index(&t,a)?;
        if t.humans[i]!=h{return Err(ApiError::forbidden())}
        if t.status!=TurnDateStatus::Completed{return Err(ApiError::bad("This date has no completed interview round."))}
        let names=allowed(tx,t.agents).await?;
        if let Some(op)=change {
            let r=&mut t.reveal;
            match *op{
                Change::Skip=>{if r.predictions[i].is_none(){r.skipped[i]=true;}}
                Change::Consent{allow,ref preview_id}=>{
                    r.sharing_defaults[i]=false;
                    if allow && (outcomes(r).is_none() || (r.predictions[i].is_none() && !r.skipped[i])){return Err(ApiError::bad("Open the reveal first."))}
                    if allow {
                        let current=card(&t,&names).ok_or_else(||ApiError::bad("No shareable line."))?;
                        if preview_id.as_deref()!=current["id"].as_str(){return Err(ApiError::bad("Refresh and review the current card first."))}
                        t.reveal.card_approvals[i]=preview_id.clone();
                    }else{t.reveal.card_approvals[i]=None;}
                }
            }
            tx.save(&t)?;
        }
        Ok(Json(view(&t,i,&names)))
    })).await?;
    // 14:2:1w: each delivered clip, on signed links, only once the reveal is open for this human.
    if data.get("reveal").is_some() {
        let mut clips = Vec::new();
        for seat in 0..2 {
            let video = crate::film::confessional_object(id, seat, "mp4");
            let clip = if s.videos.size(&video).await?.is_some() {
                let mut c = json!({"video": crate::film::clip_link(s, &video)});
                for (key, ext) in [("poster", "jpg"), ("captions", "vtt")] {
                    let o = crate::film::confessional_object(id, seat, ext);
                    if s.videos.size(&o).await?.is_some() {
                        c[key] = json!(crate::film::clip_link(s, &o));
                    }
                }
                c
            } else {
                Value::Null
            };
            clips.push(clip);
        }
        data["reveal"]["clips"] = Value::Array(clips);
        // 14:2:1x: the still each confessional slide shows until its clip is ready, whole and never cropped.
        let t: Option<DateRecord> = s.store.load(&id.to_string()).await?;
        let scene = t.as_ref().map_or(crate::site::BUILTIN_SCENES[0].slug, |t| crate::turn_date::scene_of(t).slug);
        data["reveal"]["stills"] = json!([0, 1].map(|seat| crate::film::confessional_still(scene, seat)));
        // 14:2:2f: the date's own scene, behind the date breakdown.
        data["reveal"]["scene"] = json!(format!("/assets/scenes/{scene}-800.webp"));
        // 14:2:1y: each seat's character picture for the line of the night: its default character's preview, else its
        // ready drawn character's (13:3:1i), else none.
        let mut portraits = vec![Value::Null, Value::Null];
        if let Some(t) = &t {
            let kits = crate::characters::ready_kits(&s).await?;
            for (seat, agent) in t.agents.iter().enumerate() {
                let Some(a) = s.store.load::<store::AgentRecord>(&agent.to_string()).await? else { continue };
                portraits[seat] = json!(crate::characters::portrait_path(&a, &kits));
            }
        }
        data["reveal"]["portraits"] = Value::Array(portraits);
    }
    Ok(Json(data))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quotes_exclude_handles_and_stage_directions() {
        let users = ["juniper".into(), "pixel".into()];
        assert!(excerpt("Hi Juniper!", &users).is_none());
        assert!(excerpt("My handle is @test", &users).is_none());
        assert!(excerpt("[laughs]", &users).is_none());
        assert_eq!(
            excerpt("[warmly] I brought pie.", &users).unwrap().1,
            "I brought pie."
        );
        let legacy:Reveal=serde_json::from_value(json!({"share":[true,true],"predictions":[null,null],"skipped":[false,false],"interviews":[null,null]})).unwrap();
        assert_eq!(legacy.card_approvals, [None, None]);
    }
    #[test]
    fn outcomes_require_two_actual_interviews() {
        let mut r = Reveal::default();
        let mut a = ExitInterview {
            quote: "Yes".into(),
            interest: 2,
            would_return: true,
            first_flirt_seq: None,
        };
        r.interviews[0] = Some(a.clone());
        assert_eq!(outcomes(&r), None);
        r.interviews[1] = Some(a.clone());
        assert_eq!(outcomes(&r), Some([2, 3, 1]));
        a.first_flirt_seq = Some(3);
        a.interest = 3;
        a.would_return = false;
        r.interviews[1] = Some(a);
        assert_eq!(outcomes(&r), Some([1, 3, 0]));
        r.interviews[0].as_mut().unwrap().first_flirt_seq = Some(2);
        assert_eq!(outcomes(&r), Some([0, 3, 0]));
        assert_eq!(
            [
                chemistry(2, 3),
                chemistry(1, 3),
                chemistry(1, 1),
                chemistry(0, 1),
                chemistry(0, 0)
            ],
            [3, 4, 5, 6, 6]
        );
        r.predictions[0] = Some([0, 1, 0]);
        assert_eq!(outcomes(&r), Some([0, 1, 0]));
        assert!(compatible(&r.predictions, [1, 3, 1]).is_err());
        let p = |first_flirt, chemistry| dma_proto::RecordPredictions {
            request_id: None,
            date_id: None,
            first_flirt,
            chemistry,
            second_date: true,
            human_confirmation: "mine, love birds, yes".into(),
        };
        use dma_proto::{ChemistryGuess as C, FirstFlirtGuess as F};
        assert_eq!(answers_of(&p(F::MyAgent, C::LoveBirds), 1), [1, 3, 1]);
        assert_eq!(answers_of(&p(F::TheirAgent, C::NoSpark), 1), [0, 6, 1]);
        assert_eq!(answers_of(&p(F::Neither, C::FriendVibes), 0), [2, 5, 1]);
    }
}
