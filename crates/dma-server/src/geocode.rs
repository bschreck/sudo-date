// Implements 13:2:5, 13:2:5a, 13:2:5b — a city given in plain words is found on the map: OpenStreetMap Nominatim in
// production (keyless, one request a second, cached), a fixed table in development and tests.
use crate::{ApiError, Result};
use axum::http::StatusCode;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::Mutex;

/// One place a geocoder offers for a query.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub name: String,
    /// State, province or region, when known.
    pub region: Option<String>,
    pub country: Option<String>,
    pub lat: f64,
    pub lng: f64,
    /// How prominent the place is, 0 to 1 (Nominatim's `importance`).
    pub importance: f64,
}
impl Candidate {
    /// `Name, Region, Country`, skipping parts it lacks.
    pub fn display(&self) -> String {
        let mut parts = vec![self.name.clone()];
        for p in [&self.region, &self.country].into_iter().flatten() {
            if !p.is_empty() && !parts.contains(p) {
                parts.push(p.clone());
            }
        }
        parts.join(", ")
    }
}

/// What the agent is told about the place it gave (13:2:5a).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ResolvedLocation {
    pub query: String,
    pub location_city: String,
    pub location_lat: f64,
    pub location_lng: f64,
    /// Other, less prominent places with the same name, if any.
    pub also_known_places: Vec<String>,
    pub note: String,
}

#[async_trait::async_trait]
pub trait Geocoder: Send + Sync {
    /// Settlements matching the query, most prominent first.
    async fn search(&self, query: &str) -> Result<Vec<Candidate>>;
}

/// Candidates nearer than this to the first are the same place (13:2:5b).
const SAME_PLACE_KM: f64 = 50.0;
/// A different place this prominent, relative to the first, makes the query ambiguous (13:2:5b).
const AMBIGUOUS_RATIO: f64 = 0.9;

fn km(a: &Candidate, b: &Candidate) -> f64 {
    let (p1, p2) = (a.lat.to_radians(), b.lat.to_radians());
    let dp = p2 - p1;
    let dl = (b.lng - a.lng).to_radians();
    let h = (dp / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
    6371.0 * 2.0 * h.sqrt().asin()
}

/// The lower-cased, space-folded form of a query, the cache key.
pub fn normalise_query(q: &str) -> String {
    q.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Picks the place a query means, or refuses with suggestions (13:2:5a).
pub fn choose(query: &str, found: &[Candidate]) -> Result<ResolvedLocation> {
    let Some(top) = found.first() else {
        return Err(ApiError::bad(format!(
            "couldn't find a city called \"{query}\"; give the city with its state or country, like \"Portland, OR\" or \"Paris, France\" (or give location_lat and location_lng)"
        )));
    };
    // Distinct other places: far from the first and from each other, named differently.
    let mut others: Vec<&Candidate> = Vec::new();
    for c in &found[1..] {
        if km(top, c) < SAME_PLACE_KM || others.iter().any(|o| km(o, c) < SAME_PLACE_KM) {
            continue;
        }
        others.push(c);
    }
    let rivals: Vec<&&Candidate> = others.iter().filter(|c| c.importance >= top.importance * AMBIGUOUS_RATIO).collect();
    if !rivals.is_empty() {
        let mut names = vec![top.display()];
        names.extend(others.iter().map(|c| c.display()));
        return Err(ApiError::bad(format!(
            "\"{query}\" could be several places: {}. Give the city with its state or country, like \"{}\"",
            names.join("; "),
            top.display()
        )));
    }
    let display = top.display();
    Ok(ResolvedLocation {
        query: query.to_string(),
        location_city: display.clone(),
        location_lat: top.lat,
        location_lng: top.lng,
        also_known_places: others.iter().map(|c| c.display()).collect(),
        note: format!("Saved as {display}. Check with your human that this is the right place; if not, give the city with its state or country."),
    })
}

/// Geocodes a city given as text: the cache or the geocoder, then `choose`.
pub async fn resolve(g: &dyn Geocoder, query: &str) -> Result<ResolvedLocation> {
    let q = query.trim();
    if q.is_empty() {
        return Err(ApiError::bad("match_profile.location_city is empty; give your human's city, like \"Brooklyn\""));
    }
    if q.chars().count() > 200 {
        return Err(ApiError::bad("match_profile.location_city is too long; give just the city and its state or country"));
    }
    let found = g.search(q).await?;
    choose(q, &found)
}

fn outage() -> ApiError {
    ApiError(
        StatusCode::SERVICE_UNAVAILABLE,
        "couldn't look up the city right now; try again in a moment, or give location_lat and location_lng".into(),
    )
}

/// OpenStreetMap Nominatim under its usage policy (13:2:5b).
pub struct Nominatim {
    client: reqwest::Client,
    base: String,
    cache: Mutex<HashMap<String, Vec<Candidate>>>,
    last: tokio::sync::Mutex<Option<std::time::Instant>>,
}
const CACHE_MAX: usize = 10_000;
pub const USER_AGENT: &str = "sudo.date/1.0 (https://sudo.date)";

/// 13:19:4a: the user agent naming this deployment's origin; `USER_AGENT` on the reference deployment.
pub fn user_agent() -> String {
    format!("{}/1.0 ({})", crate::brand::NAME, crate::brand::origin())
}
impl Nominatim {
    pub fn new() -> Result<Self> {
        Self::with_base("https://nominatim.openstreetmap.org")
    }
    pub fn with_base(base: &str) -> Result<Self> {
        let client = reqwest::Client::builder()
            .user_agent(user_agent())
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .map_err(|_| ApiError::internal())?;
        Ok(Self { client, base: base.trim_end_matches('/').into(), cache: Mutex::default(), last: Default::default() })
    }
}
#[derive(serde::Deserialize)]
struct NomPlace {
    name: Option<String>,
    lat: String,
    lon: String,
    #[serde(default)]
    importance: f64,
    #[serde(default)]
    address: HashMap<String, String>,
}
#[async_trait::async_trait]
impl Geocoder for Nominatim {
    async fn search(&self, query: &str) -> Result<Vec<Candidate>> {
        let key = normalise_query(query);
        if let Some(hit) = self.cache.lock().map_err(|_| ApiError::internal())?.get(&key) {
            return Ok(hit.clone());
        }
        // At most one request a second per server: calls queue behind this lock.
        let mut last = self.last.lock().await;
        if let Some(t) = *last {
            let wait = std::time::Duration::from_secs(1).saturating_sub(t.elapsed());
            tokio::time::sleep(wait).await;
        }
        let sent = self
            .client
            .get(format!("{}/search", self.base))
            .query(&[
                ("q", query),
                ("format", "jsonv2"),
                ("limit", "5"),
                ("addressdetails", "1"),
                ("featureType", "settlement"),
                ("accept-language", "en"),
            ])
            .send()
            .await;
        *last = Some(std::time::Instant::now());
        drop(last);
        let resp = sent.map_err(|_| outage())?;
        if !resp.status().is_success() {
            tracing::warn!("geocoder answered HTTP {}", resp.status().as_u16());
            return Err(outage());
        }
        let places: Vec<NomPlace> = resp.json().await.map_err(|_| outage())?;
        let found: Vec<Candidate> = places
            .into_iter()
            .filter_map(|p| {
                let name = p.name.filter(|n| !n.is_empty())?;
                Some(Candidate {
                    name,
                    region: p.address.get("state").or_else(|| p.address.get("region")).cloned(),
                    country: p.address.get("country").cloned(),
                    lat: p.lat.parse().ok()?,
                    lng: p.lon.parse().ok()?,
                    importance: p.importance,
                })
            })
            .collect();
        let mut cache = self.cache.lock().map_err(|_| ApiError::internal())?;
        if cache.len() >= CACHE_MAX {
            cache.clear();
        }
        cache.insert(key, found.clone());
        Ok(found)
    }
}

/// A fixed table for development and tests (13:2:5b).
#[derive(Default)]
pub struct MockGeocoder {
    pub calls: Mutex<Vec<String>>,
}
#[async_trait::async_trait]
impl Geocoder for MockGeocoder {
    async fn search(&self, query: &str) -> Result<Vec<Candidate>> {
        let q = normalise_query(query);
        if let Ok(mut c) = self.calls.lock() {
            c.push(q.clone());
        }
        let c = |name: &str, region: &str, country: &str, lat: f64, lng: f64, importance: f64| Candidate {
            name: name.into(),
            region: Some(region.into()),
            country: Some(country.into()),
            lat,
            lng,
            importance,
        };
        let city = q.split(',').next().unwrap_or("").trim().to_string();
        let qualifier = q.split_once(',').map(|(_, r)| r.trim().to_string());
        let all = match city.as_str() {
            "los angeles" => vec![c("Los Angeles", "California", "United States", 34.0537, -118.2428, 0.84)],
            "brooklyn" => vec![
                c("Brooklyn", "New York", "United States", 40.6526, -73.9497, 0.74),
                c("Brooklyn", "Illinois", "United States", 38.6572, -90.1671, 0.46),
            ],
            "springfield" => vec![
                c("Springfield", "Illinois", "United States", 39.7990, -89.6440, 0.61),
                c("Springfield", "Massachusetts", "United States", 42.1019, -72.5887, 0.61),
                c("Springfield", "Missouri", "United States", 37.2082, -93.2923, 0.60),
            ],
            "oakland" => vec![c("Oakland", "California", "United States", 37.8044, -122.2712, 0.7)],
            "san francisco" => vec![c("San Francisco", "California", "United States", 37.7793, -122.4193, 0.85)],
            "geocoder outage" => return Err(outage()),
            _ => vec![],
        };
        // A qualifier like "IL" or "Illinois" keeps the places it names.
        Ok(match qualifier {
            Some(q) if !q.is_empty() => {
                let abbrev = |r: &str| match r {
                    "California" => "ca",
                    "New York" => "ny",
                    "Illinois" => "il",
                    "Massachusetts" => "ma",
                    "Missouri" => "mo",
                    _ => "",
                };
                all.into_iter()
                    .filter(|p| {
                        let r = p.region.clone().unwrap_or_default();
                        r.to_lowercase() == q || abbrev(&r) == q || q == "usa" || q == "us"
                    })
                    .collect()
            }
            _ => all,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cities_resolve_or_refuse_with_suggestions() {
        let g = MockGeocoder::default();
        let la = resolve(&g, "Los Angeles, CA").await.unwrap();
        assert_eq!(la.location_city, "Los Angeles, California, United States");
        assert!((la.location_lat - 34.05).abs() < 0.01);
        let b = resolve(&g, "  Brooklyn ").await.unwrap();
        assert_eq!(b.location_city, "Brooklyn, New York, United States", "the prominent Brooklyn wins");
        assert_eq!(b.also_known_places, ["Brooklyn, Illinois, United States"]);
        let e = resolve(&g, "Springfield").await.unwrap_err();
        assert_eq!(e.0, StatusCode::BAD_REQUEST);
        assert!(e.1.contains("could be several places") && e.1.contains("Springfield, Massachusetts"), "{}", e.1);
        assert!(resolve(&g, "Springfield, IL").await.is_ok());
        let e = resolve(&g, "Xqzzyplace").await.unwrap_err();
        assert!(e.1.starts_with("couldn't find a city called \"Xqzzyplace\""), "{}", e.1);
        assert_eq!(resolve(&g, "geocoder outage").await.unwrap_err().0, StatusCode::SERVICE_UNAVAILABLE);
    }

    #[test]
    fn the_same_place_twice_is_not_ambiguous() {
        let p = |name: &str, lat: f64, lng: f64, imp: f64| Candidate {
            name: name.into(),
            region: Some("Île-de-France".into()),
            country: Some("France".into()),
            lat,
            lng,
            importance: imp,
        };
        let r = choose("Paris", &[p("Paris", 48.853, 2.348, 0.897), p("Paris", 48.859, 2.32, 0.897)]).unwrap();
        assert_eq!(r.location_city, "Paris, Île-de-France, France");
        assert!(r.also_known_places.is_empty());
    }

    #[test]
    fn queries_cache_by_their_folded_form() {
        assert_eq!(normalise_query("  Los   Angeles, CA "), "los angeles, ca");
    }
}
