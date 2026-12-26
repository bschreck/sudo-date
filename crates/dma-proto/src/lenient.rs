// Implements 13:8:8a — match answers read the way people and agents actually write them: numbers as text, ranges,
// units, yes and no in words, and unknown choices left out instead of refusing (or excluding) everything.
use serde::de::{DeserializeOwned, Error};
use serde::{Deserialize, Deserializer};
use serde_json::Value;

/// Words meaning "no limit" for an upper bound (13:8:8a).
const NO_LIMIT: &[&str] = &["any", "anywhere", "no limit", "unlimited", "none", "no max", "no maximum", "doesnt matter"];
/// The oldest age bound kept; "no limit" on age is stored as this (13:8:8a).
pub const NO_AGE_LIMIT: u16 = 120;

/// Lowercased, apostrophes dropped, `_` and `-` read as spaces, spaces collapsed: "Non-Smoker" is "non smoker".
#[must_use]
pub fn key(raw: &str) -> String {
    raw.to_lowercase()
        .replace(['\'', '\u{2019}'], "")
        .replace(['_', '-'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Every number written in `s`, in order ("30-40" is 30 and 40; a dash between digits is a range, not a sign).
fn numbers(s: &str) -> Vec<f64> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for c in s.chars().chain(std::iter::once(' ')) {
        if c.is_ascii_digit() || (c == '.' && !cur.is_empty()) {
            cur.push(c);
        } else if !cur.is_empty() {
            if let Ok(n) = cur.trim_end_matches('.').parse() {
                out.push(n);
            }
            cur.clear();
        }
    }
    out
}

enum Pick {
    First,
    Last,
}
fn number<'de, D: Deserializer<'de>>(d: D, pick: Pick, no_limit: Option<f64>) -> Result<Option<f64>, D::Error> {
    let Some(v) = Option::<Value>::deserialize(d)? else { return Ok(None) };
    let n = match &v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) if no_limit.is_some() && NO_LIMIT.contains(&key(s).as_str()) => no_limit,
        Value::String(s) => {
            let ns = numbers(s);
            match pick {
                Pick::First => ns.first().copied(),
                Pick::Last => ns.last().copied(),
            }
        }
        _ => None,
    };
    match n {
        Some(n) if n.is_finite() && n >= 0. => Ok(Some(n.round())),
        _ => Err(D::Error::custom(format!("expected a whole number, got {v}"))),
    }
}
fn to_u16<E: Error>(n: Option<f64>) -> Result<Option<u16>, E> {
    n.map(|n| if n <= f64::from(u16::MAX) { Ok(n as u16) } else { Err(E::custom("number too large")) }).transpose()
}

/// An age: a number, or text such as "33" or "33 years" (13:8:8a).
pub fn age<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u16>, D::Error> {
    to_u16(number(d, Pick::First, None)?)
}
/// The youngest age: as `age`; a range such as "30-40" gives its first number.
pub fn min_age<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u16>, D::Error> {
    to_u16(number(d, Pick::First, None)?)
}
/// The oldest age: as `age`; a range gives its last number, and "no limit" (or 0) is `NO_AGE_LIMIT`.
pub fn max_age<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u16>, D::Error> {
    Ok(to_u16(number(d, Pick::Last, Some(0.))?)?.map(|n| if n == 0 { NO_AGE_LIMIT } else { n }))
}
/// A distance in km: a number, "50 km", or miles ("30 miles", "30 mi") converted; "no limit" (or 0) is 0, which
/// the matcher reads as no limit (13:8:8b).
pub fn distance_km<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    let miles = |v: &Value| v.as_str().is_some_and(|s| key(s).split(' ').any(|w| w == "mi" || w.starts_with("mile")));
    let v = Option::<Value>::deserialize(d)?;
    let is_miles = v.as_ref().is_some_and(miles);
    let n = number(v.unwrap_or(Value::Null), Pick::Last, Some(0.)).map_err(D::Error::custom)?;
    Ok(n.map(|n| (if is_miles { n * 1.609_344 } else { n }).round().min(20_000.) as u32))
}
/// A yes or no: a boolean, or "yes", "no", "true", "false", "y", "n" in any case.
pub fn bool<'de, D: Deserializer<'de>>(d: D) -> Result<Option<bool>, D::Error> {
    Ok(match Option::<Value>::deserialize(d)? {
        None => None,
        Some(Value::Bool(b)) => Some(b),
        Some(Value::String(s)) => match key(&s).as_str() {
            "yes" | "y" | "true" => Some(true),
            "no" | "n" | "false" => Some(false),
            _ => return Err(D::Error::custom(format!("expected true or false, got \"{s}\""))),
        },
        Some(v) => return Err(D::Error::custom(format!("expected true or false, got {v}"))),
    })
}
/// A yes or no fact; anything else is left unset rather than refused (13:8:8c).
pub fn opt_bool<'de, D: Deserializer<'de>>(d: D) -> Result<Option<bool>, D::Error> {
    Ok(bool(d).unwrap_or(None))
}
/// An optional choice; a value it does not know is left unset rather than refused (13:8:8c).
pub fn opt<'de, D: Deserializer<'de>, T: DeserializeOwned>(d: D) -> Result<Option<T>, D::Error> {
    Ok(Option::<Value>::deserialize(d)?.and_then(|v| serde_json::from_value(v).ok()))
}
/// A list of choices: unknown ones dropped, repeats too; one string, even "a, b", is read as a list (13:8:8c).
pub fn list<'de, D: Deserializer<'de>, T: DeserializeOwned + PartialEq>(d: D) -> Result<Vec<T>, D::Error> {
    let items: Vec<Value> = match Option::<Value>::deserialize(d)? {
        Some(Value::Array(a)) => a,
        Some(Value::String(s)) => s.split([',', ';']).map(|x| Value::String(x.trim().to_string())).collect(),
        _ => Vec::new(),
    };
    let mut out: Vec<T> = Vec::new();
    for t in items.into_iter().filter_map(|v| serde_json::from_value::<T>(v).ok()) {
        if !out.contains(&t) {
            out.push(t);
        }
    }
    Ok(out)
}
/// `list` for an optional field: absent or `null` stays `None`.
pub fn opt_list<'de, D: Deserializer<'de>, T: DeserializeOwned + PartialEq>(d: D) -> Result<Option<Vec<T>>, D::Error> {
    let v = Option::<Value>::deserialize(d)?;
    match v {
        None => Ok(None),
        Some(v) => list(v).map(Some).map_err(D::Error::custom),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Deserialize, Debug)]
    struct T {
        #[serde(default, deserialize_with = "age")]
        age: Option<u16>,
        #[serde(default, deserialize_with = "min_age")]
        lo: Option<u16>,
        #[serde(default, deserialize_with = "max_age")]
        hi: Option<u16>,
        #[serde(default, deserialize_with = "distance_km")]
        km: Option<u32>,
        #[serde(default, deserialize_with = "bool")]
        yes: Option<bool>,
    }
    fn t(v: Value) -> T {
        serde_json::from_value(v).unwrap()
    }
    #[test]
    fn numbers_and_words_as_people_write_them() {
        let x = t(serde_json::json!({"age":"33","lo":"30-40","hi":"30-40","km":"30 miles","yes":"Yes"}));
        assert_eq!((x.age, x.lo, x.hi, x.km, x.yes), (Some(33), Some(30), Some(40), Some(48), Some(true)));
        let x = t(serde_json::json!({"age":33.0,"lo":18,"hi":0,"km":"50 km"}));
        assert_eq!((x.age, x.lo, x.hi, x.km), (Some(33), Some(18), Some(NO_AGE_LIMIT), Some(50)));
        let x = t(serde_json::json!({"age":"33 years old","hi":"no limit","km":"Anywhere"}));
        assert_eq!((x.age, x.hi, x.km), (Some(33), Some(NO_AGE_LIMIT), Some(0)));
        assert_eq!(t(serde_json::json!({})).age, None);
        assert!(serde_json::from_value::<T>(serde_json::json!({"age":"thirty"})).is_err());
        assert!(serde_json::from_value::<T>(serde_json::json!({"age":-3})).is_err());
        assert!(serde_json::from_value::<T>(serde_json::json!({"yes":"perhaps"})).is_err());
    }
}
