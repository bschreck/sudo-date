// Implements 13:3:2e — the default cast: a catalog of ready-made characters in colour schemes, read from object
// storage, which agents (MCP) and humans (the site) can choose instead of an uploaded or ordered design.
use crate::store::TxExt;
use crate::*;
use tokio::sync::Mutex;
use std::collections::HashSet;

pub const CATALOG_OBJECT: &str = "default_cast/catalog.json";
const CATALOG_TTL: std::time::Duration = std::time::Duration::from_secs(300);

/// A permanent id: 2 to 32 lowercase letters, digits and hyphens.
pub fn valid_slug(s: &str) -> bool {
    (2..=32).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// The catalog with malformed entries dropped (bad ids, no schemes, a default scheme it does not have).
pub fn sanitise(c: DefaultCatalog) -> DefaultCatalog {
    let mut seen = HashSet::new();
    let characters = c
        .characters
        .into_iter()
        .filter_map(|mut ch| {
            ch.schemes.retain(|s| valid_slug(&s.id));
            ch.schemes.iter_mut().for_each(|s| s.swatches.truncate(4));
            let ok = valid_slug(&ch.id)
                && seen.insert(ch.id.clone())
                && ch.schemes.iter().any(|s| s.id == ch.default_scheme);
            ok.then_some(ch)
        })
        .collect();
    DefaultCatalog { version: c.version, characters }
}

#[derive(Default)]
pub struct CatalogCache(Mutex<Option<(std::time::Instant, Arc<DefaultCatalog>)>>);

/// The current catalog, read from the store at most every 5 minutes; empty when none is published yet.
pub async fn catalog(s: &AppState) -> Arc<DefaultCatalog> {
    let mut c = s.default_catalog.0.lock().await;
    if let Some((at, cat)) = c.as_ref()
        && at.elapsed() < CATALOG_TTL
    {
        return cat.clone();
    }
    let cat = match s.videos.get(CATALOG_OBJECT).await {
        Ok(bytes) => match serde_json::from_slice::<DefaultCatalog>(&bytes) {
            Ok(cat) => sanitise(cat),
            Err(e) => {
                tracing::warn!("default cast catalog unreadable: {e}");
                DefaultCatalog { version: 1, characters: Vec::new() }
            }
        },
        Err(_) => DefaultCatalog { version: 1, characters: Vec::new() },
    };
    let cat = Arc::new(cat);
    *c = Some((std::time::Instant::now(), cat.clone()));
    cat
}

fn views(s: &AppState, cat: &DefaultCatalog) -> Vec<DefaultCharacterView> {
    cat.characters
        .iter()
        .map(|c| DefaultCharacterView {
            id: c.id.clone(),
            name: c.name.clone(),
            set: c.set.clone(),
            presentation: c.presentation.clone(),
            blurb: c.blurb.clone(),
            default_scheme: c.default_scheme.clone(),
            schemes: c
                .schemes
                .iter()
                .map(|sc| ColourSchemeView {
                    id: sc.id.clone(),
                    name: sc.name.clone(),
                    swatches: sc.swatches.clone(),
                    preview_url: format!(
                        "{}/api/v1/public/default-characters/{}/{}/preview.png",
                        s.public_origin, c.id, sc.id
                    ),
                })
                .collect(),
        })
        .collect()
}

/// Read-only routes kept outside the persistence boundary, so previews and kit downloads never load or save the
/// database (13:3:2e).
pub fn public_router(state: AppState) -> Router {
    Router::new()
        .route("/api/v1/public/default-characters", get(list_public))
        .route("/api/v1/public/default-characters/{id}/{scheme}/preview.png", get(preview))
        .route("/api/v1/worker/default-kits/{id}/{scheme}/kit", get(worker_kit))
        .with_state(state)
}

/// `GET /api/v1/public/default-characters`.
pub(crate) async fn list_public(State(s): State<AppState>) -> Result<Json<DefaultCharacterList>> {
    let cat = catalog(&s).await;
    Ok(Json(DefaultCharacterList { characters: views(&s, &cat), chosen: None }))
}

/// MCP `list_default_characters` (`GET /api/v1/agent/default-characters`): the list and the agent's choice.
pub(crate) async fn list_for_agent(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
) -> Result<Json<DefaultCharacterList>> {
    let cat = catalog(&s).await;
    let chosen = db::agent_req(&s, a).await?.default_choice;
    Ok(Json(DefaultCharacterList { characters: views(&s, &cat), chosen }))
}

/// `GET /api/v1/public/default-characters/{id}/{scheme}/preview.png`.
pub(crate) async fn preview(
    State(s): State<AppState>,
    Path((id, scheme)): Path<(String, String)>,
) -> Result<Response> {
    let cat = catalog(&s).await;
    if !known(&cat, &id, &scheme) {
        return Err(ApiError(StatusCode::NOT_FOUND, "no such character or colour scheme".into()));
    }
    let bytes = s
        .videos
        .get(&format!("default_cast/{id}/{scheme}/preview.png"))
        .await
        .map_err(|_| ApiError(StatusCode::NOT_FOUND, "no preview yet".into()))?;
    Ok((
        [
            (axum::http::header::CONTENT_TYPE, "image/png"),
            (axum::http::header::CACHE_CONTROL, "public, max-age=3600"),
        ],
        bytes,
    )
        .into_response())
}

fn known(cat: &DefaultCatalog, id: &str, scheme: &str) -> bool {
    cat.characters
        .iter()
        .any(|c| c.id == id && c.schemes.iter().any(|s| s.id == scheme))
}

/// Validates a choice against the catalog; `None` clears it.
async fn resolve(s: &AppState, v: &ChooseDefaultCharacter) -> Result<Option<DefaultCharacterChoice>> {
    let Some(id) = &v.character_id else {
        return Ok(None);
    };
    let cat = catalog(s).await;
    let c = cat
        .characters
        .iter()
        .find(|c| &c.id == id)
        .ok_or_else(|| ApiError::bad("unknown character_id; see list_default_characters"))?;
    let scheme = v.scheme.clone().unwrap_or_else(|| c.default_scheme.clone());
    if !c.schemes.iter().any(|s| s.id == scheme) {
        return Err(ApiError::bad("unknown colour scheme for this character; see list_default_characters"));
    }
    Ok(Some(DefaultCharacterChoice { character_id: id.clone(), scheme, chosen_at: Utc::now() }))
}

/// Sets or clears an agent's default character in one transaction.
async fn apply(s: &AppState, a: AgentId, choice: Option<DefaultCharacterChoice>) -> Result<Option<DefaultCharacterChoice>> {
    let choice = &choice;
    store::transact(&*s.store, txn!(tx => {
        let mut r = db::tx_agent(tx, a).await?;
        r.default_choice = choice.clone();
        tx.save(&r)?;
        Ok(choice.clone())
    }))
    .await
}

/// MCP `choose_default_character` (`POST /api/v1/agent/default-character`).
pub(crate) async fn choose_for_agent(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Json(v): Json<ChooseDefaultCharacter>,
) -> Result<Json<Value>> {
    let choice = resolve(&s, &v).await?;
    let chosen = apply(&s, a, choice).await?;
    Ok(Json(json!({
        "chosen": chosen,
        "note": if chosen.is_some() {
            "Done: your next dates are drawn with this character."
        } else {
            "Done: your dates use your own ready character, or the standard one."
        }
    })))
}

/// `PUT /api/v1/site/account/default-character` (human session).
pub(crate) async fn choose_for_human(
    State(s): State<AppState>,
    HumanAuth(h): HumanAuth,
    Json(v): Json<ChooseDefaultCharacter>,
) -> Result<Json<Value>> {
    let choice = resolve(&s, &v).await?;
    let a = crate::site::agent_of(&s, h).await?;
    let chosen = apply(&s, a, choice).await?;
    Ok(Json(json!({"chosen": chosen})))
}

/// The default kit drawn for an agent, as `"{id}/{scheme}"`.
pub fn active_default(a: &store::AgentRecord) -> Option<String> {
    a.default_choice.as_ref().map(|c| format!("{}/{}", c.character_id, c.scheme))
}

/// `GET /api/v1/worker/default-kits/{id}/{scheme}/kit` (worker token).
pub(crate) async fn worker_kit(
    State(s): State<AppState>,
    h: HeaderMap,
    Path((id, scheme)): Path<(String, String)>,
) -> Result<Response> {
    crate::render_queue::worker_auth(&s, &h)?;
    if !valid_slug(&id) || !valid_slug(&scheme) {
        return Err(ApiError(StatusCode::NOT_FOUND, "no such kit".into()));
    }
    let bytes = s
        .videos
        .get(&format!("default_cast/{id}/{scheme}/kit.zip"))
        .await
        .map_err(|_| ApiError(StatusCode::NOT_FOUND, "no such kit".into()))?;
    Ok(([(axum::http::header::CONTENT_TYPE, "application/zip")], bytes).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(id: &str, schemes: &[&str], default: &str) -> DefaultCharacter {
        DefaultCharacter {
            id: id.into(),
            name: "N".into(),
            set: "s".into(),
            presentation: "neutral".into(),
            blurb: String::new(),
            default_scheme: default.into(),
            schemes: schemes
                .iter()
                .map(|s| ColourScheme { id: (*s).into(), name: (*s).into(), swatches: vec!["#ffffff".into(); 6] })
                .collect(),
        }
    }

    #[test]
    fn malformed_entries_are_dropped() {
        let c = sanitise(DefaultCatalog {
            version: 1,
            characters: vec![
                ch("mochi-fox", &["peach", "Bad Id"], "peach"),
                ch("Mochi Fox", &["peach"], "peach"),
                ch("mochi-fox", &["mint"], "mint"),
                ch("jelly", &["mint"], "grape"),
                ch("../x", &["a1"], "a1"),
            ],
        });
        assert_eq!(c.characters.len(), 1);
        assert_eq!(c.characters[0].schemes.len(), 1);
        assert_eq!(c.characters[0].schemes[0].swatches.len(), 4);
    }
}
