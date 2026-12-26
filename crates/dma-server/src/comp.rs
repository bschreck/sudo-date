// Implements 13:17:3b, 13:5:4, 13:5:4a, 13:5:4b, 13:3:4c, 13:5:4f, 13:13:10b —the operator's own accounts get every paid extra free: an allowlist
// from `DMA_COMP_EMAILS` (never matched against a placeholder email) and a `comped` flag on the human that only the
// operator CLI sets, by account email, sign-in email or human id.
use crate::moderation::BanKey;
use crate::store::{HumanRecord, LoginEmailRecord, Query, Store, StoreExt, Tx, TxExt};
use crate::{AppState, Result};
use dma_domain::HumanId;

/// The domain of an agent-onboarded human's account email until a sign-in proves one (13:5:4a, 13:7:6e).
pub const PLACEHOLDER_DOMAIN: &str = "agent-only.invalid";

/// The account email an agent-onboarded human is given at onboarding.
#[must_use]
pub fn placeholder(human: HumanId) -> String {
    format!("{}@{PLACEHOLDER_DOMAIN}", human.0)
}
/// Whether an account email is a placeholder (or no address at all), which nothing ever matches (13:5:4a).
#[must_use]
pub fn is_placeholder(email: &str) -> bool {
    let e = email.trim().to_lowercase();
    split(&e).is_none_or(|(_, domain)| domain == PLACEHOLDER_DOMAIN)
}

/// One allowlist entry: an exact address, or `base+*@domain` (the base itself and its plus-addresses).
#[derive(Clone, Debug, PartialEq, Eq)]
enum Pattern {
    Exact(String),
    Plus { base: String, domain: String },
}

/// `DMA_COMP_EMAILS`, parsed (13:5:4a).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompList {
    patterns: Vec<Pattern>,
}

/// A plus-address tag: non-empty letters, digits, `.`, `_` and `-`.
fn valid_tag(tag: &str) -> bool {
    !tag.is_empty() && tag.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// The local part and domain of a lower-cased address with exactly one `@`, both non-empty.
fn split(email: &str) -> Option<(&str, &str)> {
    let (local, domain) = email.split_once('@')?;
    (!local.is_empty() && !domain.is_empty() && !domain.contains('@')).then_some((local, domain))
}

impl CompList {
    pub fn from_env() -> Self {
        Self::parse(&std::env::var("DMA_COMP_EMAILS").unwrap_or_default())
    }
    /// Entries separated by `;`, `,` or spaces; anything that is not an address or a `base+*@domain` pattern is
    /// ignored.
    pub fn parse(raw: &str) -> Self {
        let patterns = raw
            .split(|c: char| c == ';' || c == ',' || c.is_whitespace())
            .filter_map(|e| {
                let e = e.trim().to_lowercase();
                let (local, domain) = split(&e)?;
                if domain.contains('*') || domain == PLACEHOLDER_DOMAIN {
                    return None;
                }
                match local.strip_suffix("+*") {
                    Some(base) if !base.is_empty() && !base.contains(['+', '*']) => {
                        Some(Pattern::Plus { base: base.into(), domain: domain.into() })
                    }
                    Some(_) => None,
                    None if !local.contains('*') => Some(Pattern::Exact(e.clone())),
                    None => None,
                }
            })
            .collect();
        Self { patterns }
    }
    /// Whether `email` is on the list: equal ignoring case and spaces, or the base of a plus pattern with a valid
    /// tag, on exactly the same domain.
    #[must_use]
    pub fn covers(&self, email: &str) -> bool {
        if is_placeholder(email) {
            return false;
        }
        let e = email.trim().to_lowercase();
        let Some((local, domain)) = split(&e) else { return false };
        self.patterns.iter().any(|p| match p {
            Pattern::Exact(x) => *x == e,
            Pattern::Plus { base, domain: d } => {
                d == domain
                    && (local == base
                        || local.strip_prefix(base.as_str()).and_then(|r| r.strip_prefix('+')).is_some_and(valid_tag))
            }
        })
    }
    /// The entries, as written in `DMA_COMP_EMAILS` (lower-cased).
    #[must_use]
    pub fn entries(&self) -> Vec<String> {
        self.patterns
            .iter()
            .map(|p| match p {
                Pattern::Exact(e) => e.clone(),
                Pattern::Plus { base, domain } => format!("{base}+*@{domain}"),
            })
            .collect()
    }
}

/// Whether a human record is comped, by its flag or by the list (13:5:4a).
fn covered(list: &CompList, h: &HumanRecord) -> bool {
    h.comped || list.covers(&h.email)
}

/// 13:5:4a: whether this human gets every paid extra free.
pub async fn is_comped(s: &AppState, human: HumanId) -> Result<bool> {
    let Some(h) = s.store.load::<HumanRecord>(&human.to_string()).await? else { return Ok(false) };
    // 13:13:10b: a test account is comped too.
    // 13:17:3b: and while a referral tier's comped days last.
    Ok(covered(&s.comp_emails, &h)
        || crate::test_accounts::is_test_human(&*s.store, human).await?
        || crate::referrals::comped_now(&*s.store, human).await?)
}
/// 13:5:4f: `is_comped`, read inside the caller's transaction.
pub async fn tx_is_comped(tx: &mut dyn Tx, list: &CompList, human: HumanId) -> Result<bool> {
    if tx.load::<HumanRecord>(&human.to_string()).await?.is_some_and(|h| covered(list, &h)) {
        return Ok(true);
    }
    Ok(crate::test_accounts::tx_is_test_human(tx, human).await? || crate::referrals::tx_comped_now(tx, human).await?)
}

/// Whom `comp add|remove` changes (13:5:4b).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// A lower-cased address: the humans with that account email and the one its sign-in lookup names.
    Email(String),
    Human(HumanId),
}
impl std::fmt::Display for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Target::Email(e) => f.write_str(e),
            Target::Human(h) => write!(f, "human {h}"),
        }
    }
}

/// An operator command (13:5:4b).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// `add EMAIL|HUMAN_ID` (true) or `remove EMAIL|HUMAN_ID` (false).
    Set(Target, bool),
    List,
}
pub const USAGE: &str = "usage: dma-server comp [add EMAIL|HUMAN_ID | remove EMAIL|HUMAN_ID | list]";

pub fn parse(args: &[String]) -> std::result::Result<Command, String> {
    match (args.first().map(String::as_str), args.get(1), args.len()) {
        (Some("list") | None, None, _) => Ok(Command::List),
        (Some(verb @ ("add" | "remove")), Some(who), 2) => {
            let on = verb == "add";
            let who = who.trim().to_lowercase();
            if let Ok(h) = who.parse::<HumanId>() {
                return Ok(Command::Set(Target::Human(h), on));
            }
            if split(&who).is_none() || who.contains('*') || is_placeholder(&who) {
                return Err(format!("{who:?} is not an email address or a human id; {USAGE}"));
            }
            Ok(Command::Set(Target::Email(who), on))
        }
        _ => Err(USAGE.into()),
    }
}

/// 13:5:4b: sets or clears the flag on every human the target names: by email, each human with exactly that account
/// email and, given the sign-in hash key, the human its `login_emails` lookup names (13:7:3h); by id, that human.
/// Returns the humans found (changed, or already so).
pub async fn set(store: &dyn Store, key: Option<&BanKey>, target: &Target, on: bool) -> Result<Vec<HumanId>> {
    let found = humans_for(store, key, target).await?;
    for mut h in found.iter().cloned() {
        if h.comped != on {
            h.comped = on;
            store.save(&h).await?;
        }
    }
    Ok(found.into_iter().map(|h| h.id).collect())
}

/// The humans a target names (13:5:4b, also 13:3:4c): by email, each human with exactly that account email and,
/// given the sign-in hash key, the human its `login_emails` lookup names (13:7:3h); by id, that human.
pub async fn humans_for(store: &dyn Store, key: Option<&BanKey>, target: &Target) -> Result<Vec<HumanRecord>> {
    let mut found: Vec<HumanRecord> = vec![];
    match target {
        Target::Email(email) => {
            let email = email.trim().to_lowercase();
            if is_placeholder(&email) {
                return Ok(vec![]);
            }
            found = store.find(Query::of::<HumanRecord>().eq("email", email.as_str())).await?;
            if let Some(hash) = key.and_then(|k| crate::login_link::hash_with(k, &email))
                && let Some(l) = store.load::<LoginEmailRecord>(&hash).await?
                && !found.iter().any(|h| h.id == l.human_id)
                && let Some(h) = store.load::<HumanRecord>(&l.human_id.to_string()).await?
            {
                found.push(h);
            }
        }
        Target::Human(id) => found.extend(store.load::<HumanRecord>(&id.to_string()).await?),
    }
    Ok(found)
}

/// What `comp add|remove` prints; `looked_up` says whether the sign-in lookup was searched too.
#[must_use]
pub fn describe_set(target: &Target, on: bool, found: &[HumanId], looked_up: bool) -> String {
    let ids = found.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ");
    let unlooked = if looked_up || !matches!(target, Target::Email(_)) {
        ""
    } else {
        " (without DMA_BAN_HASH_KEY_HEX only account emails were searched, not sign-in emails)"
    };
    match (found.is_empty(), on) {
        (true, _) => format!("no account has {target}; it must sign in once first{unlooked}"),
        (false, true) => format!("comped {target} ({ids}): every paid extra is free{unlooked}"),
        (false, false) => {
            format!("{target} ({ids}) is no longer comped by flag (DMA_COMP_EMAILS may still list it){unlooked}")
        }
    }
}

/// 13:5:4b: the flagged emails (`human <id>` for a placeholder), then the `DMA_COMP_EMAILS` entries.
pub async fn list(store: &dyn Store, env: &CompList) -> Result<Vec<String>> {
    let flagged: Vec<HumanRecord> = store.find(Query::of::<HumanRecord>().eq("comped", true)).await?;
    let mut emails: Vec<String> = flagged
        .into_iter()
        .map(|h| if is_placeholder(&h.email) { format!("human {}", h.id) } else { h.email })
        .collect();
    emails.sort();
    emails.dedup();
    Ok(emails
        .into_iter()
        .map(|e| format!("flag\t{e}"))
        .chain(env.entries().into_iter().map(|e| format!("DMA_COMP_EMAILS\t{e}")))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plus_addresses_match_deliberately() {
        let l = CompList::parse("owner@example.com; owner+*@example.com");
        for ok in [
            "owner@example.com",
            "Owner@Example.com ",
            "owner+twin1@example.com",
            "owner+twin10@example.com",
            "owner+a.b_c-d@example.com",
        ] {
            assert!(l.covers(ok), "{ok}");
        }
        for no in [
            "ownerx@example.com",
            "xowner@example.com",
            "owne@example.com",
            "owner+@example.com",
            "owner+a+b@example.com",
            "owner+a b@example.com",
            "owner+a@example.com.evil.test",
            "owner+a@evilexample.test",
            "owner@example.net",
            "own.er@example.com",
            "owner+a@b@example.com",
            "owner",
            "@example.com",
            "",
            "123e4567-e89b-12d3-a456-426614174000@agent-only.invalid",
        ] {
            assert!(!l.covers(no), "{no}");
        }
        // 13:5:4a: a placeholder is never matched, even by a list that names it or its domain.
        let h = HumanId::new();
        let p = placeholder(h);
        assert!(is_placeholder(&p) && is_placeholder(&p.to_uppercase()) && is_placeholder("") && is_placeholder("x"));
        assert!(!is_placeholder("a@example.com"));
        let odd = CompList::parse(&format!("{p}; agent-only+*@{PLACEHOLDER_DOMAIN}"));
        assert_eq!(odd, CompList::default());
        assert!(!odd.covers(&p) && !l.covers(&p));
        // An exact entry alone covers no plus-addresses.
        let exact = CompList::parse("a@example.com");
        assert!(exact.covers("a@example.com") && !exact.covers("a+x@example.com"));
        // Malformed entries are ignored; an empty list covers no one.
        let bad = CompList::parse("*@example.com, +*@example.com, a+*@*.com, a*@x.com, nope, a+b+*@x.com");
        assert_eq!(bad, CompList::default());
        assert!(!CompList::default().covers("owner@example.com"));
        assert_eq!(l.entries(), ["owner@example.com", "owner+*@example.com"]);
    }

    #[test]
    fn the_cli_parses_its_commands() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(parse(&a(&[])), Ok(Command::List));
        assert_eq!(parse(&a(&["list"])), Ok(Command::List));
        let email = |e: &str| Target::Email(e.into());
        assert_eq!(parse(&a(&["add", "A@Example.com"])), Ok(Command::Set(email("a@example.com"), true)));
        assert_eq!(parse(&a(&["remove", "a@example.com"])), Ok(Command::Set(email("a@example.com"), false)));
        let h = HumanId::new();
        assert_eq!(parse(&a(&["add", &h.to_string()])), Ok(Command::Set(Target::Human(h), true)));
        assert!(parse(&a(&["add", &placeholder(h)])).is_err());
        assert!(parse(&a(&["add"])).is_err());
        assert!(parse(&a(&["add", "not-an-email"])).is_err());
        assert!(parse(&a(&["add", "a+*@example.com"])).is_err());
        assert!(parse(&a(&["add", "a@example.org", "b@example.org"])).is_err());
        assert!(parse(&a(&["grant", "a@example.org"])).is_err());
    }
}
