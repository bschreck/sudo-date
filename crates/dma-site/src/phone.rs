// Implements 13:12:6, 13:12:6a, 13:12:1e — every phone field on the site: a country picker (United States first,
// then the common countries, then the rest by name) beside a field for the number as the human writes it; the
// parent gets the number in E.164, or the typed text when it can't be read, so the server's answer is the one shown.
use leptos::prelude::*;

/// ISO 3166 code, name and dial code. The first rows are the common countries, in this order; the rest by name.
/// Countries sharing the North American plan dial `1`, since their numbers are written with 10 digits.
pub const COUNTRIES: &[(&str, &str, &str)] = &[
    ("US", "United States", "1"),
    ("CA", "Canada", "1"),
    ("GB", "United Kingdom", "44"),
    ("AU", "Australia", "61"),
    ("IN", "India", "91"),
    ("DE", "Germany", "49"),
    ("FR", "France", "33"),
    ("ES", "Spain", "34"),
    ("IT", "Italy", "39"),
    ("MX", "Mexico", "52"),
    ("BR", "Brazil", "55"),
    ("IE", "Ireland", "353"),
    ("NL", "Netherlands", "31"),
    ("NZ", "New Zealand", "64"),
    ("AF", "Afghanistan", "93"),
    ("AL", "Albania", "355"),
    ("DZ", "Algeria", "213"),
    ("AD", "Andorra", "376"),
    ("AO", "Angola", "244"),
    ("AR", "Argentina", "54"),
    ("AM", "Armenia", "374"),
    ("AT", "Austria", "43"),
    ("AZ", "Azerbaijan", "994"),
    ("BS", "Bahamas", "1"),
    ("BH", "Bahrain", "973"),
    ("BD", "Bangladesh", "880"),
    ("BB", "Barbados", "1"),
    ("BY", "Belarus", "375"),
    ("BE", "Belgium", "32"),
    ("BZ", "Belize", "501"),
    ("BJ", "Benin", "229"),
    ("BT", "Bhutan", "975"),
    ("BO", "Bolivia", "591"),
    ("BA", "Bosnia and Herzegovina", "387"),
    ("BW", "Botswana", "267"),
    ("BN", "Brunei", "673"),
    ("BG", "Bulgaria", "359"),
    ("BF", "Burkina Faso", "226"),
    ("BI", "Burundi", "257"),
    ("KH", "Cambodia", "855"),
    ("CM", "Cameroon", "237"),
    ("CV", "Cape Verde", "238"),
    ("CF", "Central African Republic", "236"),
    ("TD", "Chad", "235"),
    ("CL", "Chile", "56"),
    ("CN", "China", "86"),
    ("CO", "Colombia", "57"),
    ("KM", "Comoros", "269"),
    ("CG", "Congo", "242"),
    ("CD", "Congo (DRC)", "243"),
    ("CR", "Costa Rica", "506"),
    ("CI", "Côte d'Ivoire", "225"),
    ("HR", "Croatia", "385"),
    ("CU", "Cuba", "53"),
    ("CY", "Cyprus", "357"),
    ("CZ", "Czechia", "420"),
    ("DK", "Denmark", "45"),
    ("DJ", "Djibouti", "253"),
    ("DO", "Dominican Republic", "1"),
    ("EC", "Ecuador", "593"),
    ("EG", "Egypt", "20"),
    ("SV", "El Salvador", "503"),
    ("GQ", "Equatorial Guinea", "240"),
    ("ER", "Eritrea", "291"),
    ("EE", "Estonia", "372"),
    ("SZ", "Eswatini", "268"),
    ("ET", "Ethiopia", "251"),
    ("FJ", "Fiji", "679"),
    ("FI", "Finland", "358"),
    ("GA", "Gabon", "241"),
    ("GM", "Gambia", "220"),
    ("GE", "Georgia", "995"),
    ("GH", "Ghana", "233"),
    ("GR", "Greece", "30"),
    ("GT", "Guatemala", "502"),
    ("GN", "Guinea", "224"),
    ("GW", "Guinea-Bissau", "245"),
    ("GY", "Guyana", "592"),
    ("HT", "Haiti", "509"),
    ("HN", "Honduras", "504"),
    ("HK", "Hong Kong", "852"),
    ("HU", "Hungary", "36"),
    ("IS", "Iceland", "354"),
    ("ID", "Indonesia", "62"),
    ("IR", "Iran", "98"),
    ("IQ", "Iraq", "964"),
    ("IL", "Israel", "972"),
    ("JM", "Jamaica", "1"),
    ("JP", "Japan", "81"),
    ("JO", "Jordan", "962"),
    ("KZ", "Kazakhstan", "7"),
    ("KE", "Kenya", "254"),
    ("XK", "Kosovo", "383"),
    ("KW", "Kuwait", "965"),
    ("KG", "Kyrgyzstan", "996"),
    ("LA", "Laos", "856"),
    ("LV", "Latvia", "371"),
    ("LB", "Lebanon", "961"),
    ("LS", "Lesotho", "266"),
    ("LR", "Liberia", "231"),
    ("LY", "Libya", "218"),
    ("LI", "Liechtenstein", "423"),
    ("LT", "Lithuania", "370"),
    ("LU", "Luxembourg", "352"),
    ("MO", "Macao", "853"),
    ("MG", "Madagascar", "261"),
    ("MW", "Malawi", "265"),
    ("MY", "Malaysia", "60"),
    ("MV", "Maldives", "960"),
    ("ML", "Mali", "223"),
    ("MT", "Malta", "356"),
    ("MR", "Mauritania", "222"),
    ("MU", "Mauritius", "230"),
    ("MD", "Moldova", "373"),
    ("MC", "Monaco", "377"),
    ("MN", "Mongolia", "976"),
    ("ME", "Montenegro", "382"),
    ("MA", "Morocco", "212"),
    ("MZ", "Mozambique", "258"),
    ("MM", "Myanmar", "95"),
    ("NA", "Namibia", "264"),
    ("NP", "Nepal", "977"),
    ("NI", "Nicaragua", "505"),
    ("NE", "Niger", "227"),
    ("NG", "Nigeria", "234"),
    ("MK", "North Macedonia", "389"),
    ("NO", "Norway", "47"),
    ("OM", "Oman", "968"),
    ("PK", "Pakistan", "92"),
    ("PS", "Palestine", "970"),
    ("PA", "Panama", "507"),
    ("PG", "Papua New Guinea", "675"),
    ("PY", "Paraguay", "595"),
    ("PE", "Peru", "51"),
    ("PH", "Philippines", "63"),
    ("PL", "Poland", "48"),
    ("PT", "Portugal", "351"),
    ("PR", "Puerto Rico", "1"),
    ("QA", "Qatar", "974"),
    ("RO", "Romania", "40"),
    ("RU", "Russia", "7"),
    ("RW", "Rwanda", "250"),
    ("SM", "San Marino", "378"),
    ("SA", "Saudi Arabia", "966"),
    ("SN", "Senegal", "221"),
    ("RS", "Serbia", "381"),
    ("SC", "Seychelles", "248"),
    ("SL", "Sierra Leone", "232"),
    ("SG", "Singapore", "65"),
    ("SK", "Slovakia", "421"),
    ("SI", "Slovenia", "386"),
    ("SO", "Somalia", "252"),
    ("ZA", "South Africa", "27"),
    ("KR", "South Korea", "82"),
    ("SS", "South Sudan", "211"),
    ("LK", "Sri Lanka", "94"),
    ("SD", "Sudan", "249"),
    ("SR", "Suriname", "597"),
    ("SE", "Sweden", "46"),
    ("CH", "Switzerland", "41"),
    ("SY", "Syria", "963"),
    ("TW", "Taiwan", "886"),
    ("TJ", "Tajikistan", "992"),
    ("TZ", "Tanzania", "255"),
    ("TH", "Thailand", "66"),
    ("TL", "Timor-Leste", "670"),
    ("TG", "Togo", "228"),
    ("TT", "Trinidad and Tobago", "1"),
    ("TN", "Tunisia", "216"),
    ("TR", "Türkiye", "90"),
    ("TM", "Turkmenistan", "993"),
    ("UG", "Uganda", "256"),
    ("UA", "Ukraine", "380"),
    ("AE", "United Arab Emirates", "971"),
    ("UY", "Uruguay", "598"),
    ("UZ", "Uzbekistan", "998"),
    ("VE", "Venezuela", "58"),
    ("VN", "Vietnam", "84"),
    ("YE", "Yemen", "967"),
    ("ZM", "Zambia", "260"),
    ("ZW", "Zimbabwe", "263"),
];

/// The picker's default (13:12:6).
pub const DEFAULT_COUNTRY: &str = "US";

/// The flag of an ISO code, from its regional indicator letters.
fn flag(iso: &str) -> String {
    iso.chars().filter_map(|c| char::from_u32(0x1F1E6 + (c as u32).checked_sub('A' as u32)?)).collect()
}

fn dial_of(iso: &str) -> &'static str {
    COUNTRIES.iter().find(|(c, _, _)| *c == iso).map_or("1", |(_, _, d)| d)
}

/// What to send for a typed number (13:12:6): E.164 from the picked country, or from the number itself when it starts
/// with `+`; the trimmed text as typed when it can't be read, so the server says what is wrong with it.
pub fn e164(iso: &str, typed: &str) -> String {
    dma_proto::phone::to_e164(dial_of(iso), typed).unwrap_or_else(|| typed.trim().to_string())
}

/// A country picker and a phone field. `value` is the number the parent holds (E.164 once readable); every change of
/// either part hands the parent the number to send through `on_change`.
#[component]
pub fn PhoneField(
    id: &'static str,
    #[prop(into)] value: Signal<String>,
    on_change: Callback<String>,
    #[prop(optional)] required: bool,
    #[prop(optional, into)] class: Option<String>,
) -> impl IntoView {
    let country = RwSignal::new(DEFAULT_COUNTRY.to_string());
    let typed = RwSignal::new(value.get_untracked());
    // The parent's value changes from outside (an account loaded, a form reset): show it, unless it is just what this
    // field already sends.
    Effect::new(move |_| {
        let v = value.get();
        if v != country.with_untracked(|c| typed.with_untracked(|t| e164(c, t))) {
            typed.set(v);
        }
    });
    let send = move || on_change.run(country.with_untracked(|c| typed.with_untracked(|t| e164(c, t))));
    let international = move || typed.with(|t| t.trim_start().starts_with('+'));
    let country_id = format!("{id}-country");
    view! {
        <span class=format!("phone-field {}", class.unwrap_or_default())>
            <label class="sr-only" for=country_id.clone()>"Country"</label>
            <select id=country_id autocomplete="tel-country-code"
                title=move || if international() { "The number starts with +, so its own country code is used" } else { "Country" }
                class:overridden=international
                on:change=move |ev| { country.set(event_target_value(&ev)); send(); }>
                {COUNTRIES.iter().map(|(iso, name, dial)| view! {
                    <option value=*iso selected=*iso == DEFAULT_COUNTRY>{format!("{} {name} (+{dial})", flag(iso))}</option>
                }).collect_view()}
            </select>
            <input id=id type="tel" required=required autocomplete="tel-national" inputmode="tel" maxlength="24"
                placeholder="818 555 3749"
                prop:value=move || typed.get()
                on:input=move |ev| { typed.set(event_target_value(&ev)); send(); }/>
        </span>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picker_makes_e164() {
        assert_eq!(flag("US"), "🇺🇸");
        assert_eq!(e164("US", "(818) 555-3749"), "+18185553749");
        assert_eq!(e164("GB", "07911 123456"), "+447911123456");
        assert_eq!(e164("GB", "+1 818 555 3749"), "+18185553749", "a leading + overrides the picker");
        assert_eq!(e164("US", " 555 "), "555", "unreadable text goes to the server as typed");
        let mut seen = std::collections::HashSet::new();
        for (iso, name, dial) in COUNTRIES {
            assert!(seen.insert(*iso), "{iso} twice");
            assert!(iso.len() == 2 && !name.is_empty() && dial.bytes().all(|b| b.is_ascii_digit()), "{iso}");
        }
        assert_eq!(COUNTRIES[0].0, DEFAULT_COUNTRY);
    }
}
