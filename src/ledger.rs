// ledger.rs: everything that isn't drawing the window.
// Reading statements, money maths, dates and categorising.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::error::Error;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// One transaction from the statement, after cleaning up.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Transaction {
    pub date: String,  // as written in the file
    pub ymd: String,   // "2026-11-03", sortable
    pub month: String, // "2026-11"
    pub description: String,
    pub cents: i64, // negative = money out
    pub category: String,
}

impl Transaction {
    /// Identifies a transaction for spotting duplicates and remembering
    /// manual category changes.
    pub fn key(&self) -> String {
        format!("{}|{}|{}", self.ymd, self.description, self.cents)
    }
}

/// A keyword rule: descriptions containing `keyword` get `category`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Rule {
    pub keyword: String,
    pub category: String,
}

pub const UNCATEGORISED: &str = "Uncategorised";

/// Rules used until the user loads or adds their own.
/// Bump this when adding default rules, so people who already use the app
/// get the new ones too.
pub const RULES_VERSION: u32 = 2;

pub fn default_rules() -> Vec<Rule> {
    let pairs = [
        ("grab", "Transport"),
        ("gojek", "Transport"),
        ("bus/mrt", "Transport"),
        ("simplygo", "Transport"),
        ("comfort", "Transport"),
        ("ntuc", "Groceries"),
        ("fairprice", "Groceries"),
        ("cold storage", "Groceries"),
        ("sheng siong", "Groceries"),
        ("giant", "Groceries"),
        ("mcdonald", "Food"),
        ("kopitiam", "Food"),
        ("koufu", "Food"),
        ("foodpanda", "Food"),
        ("deliveroo", "Food"),
        ("starbucks", "Food"),
        ("shopee", "Shopping"),
        ("lazada", "Shopping"),
        ("amazon", "Shopping"),
        ("uniqlo", "Shopping"),
        ("netflix", "Subscriptions"),
        ("spotify", "Subscriptions"),
        ("apple.com", "Subscriptions"),
        ("singtel", "Bills"),
        ("starhub", "Bills"),
        ("sp services", "Bills"),
        ("luckin", "Food"),
        ("old chang kee", "Food"),
        ("polar puffs", "Food"),
        ("mr bean", "Food"),
        ("ya kun", "Food"),
        ("toast box", "Food"),
        ("subway", "Food"),
        ("kfc", "Food"),
        ("burger king", "Food"),
        ("jollibee", "Food"),
        ("bengawan", "Food"),
        ("4fingers", "Food"),
        ("food republic", "Food"),
        ("foodfare", "Food"),
        ("f&b", "Food"),
        ("coffee", "Food"),
        ("cafe", "Food"),
        ("bakery", "Food"),
        ("cheers", "Groceries"),
        ("7-eleven", "Groceries"),
        ("don don donki", "Groceries"),
        ("watsons", "Shopping"),
        ("guardian", "Shopping"),
        ("popular", "Shopping"),
        ("daiso", "Shopping"),
        ("perfum", "Shopping"),
        ("ez-link", "Transport"),
        ("tada", "Transport"),
        ("salary", "Income"),
        ("giro", "Bills"),
    ];

    let mut rules = Vec::new();
    for (keyword, category) in pairs {
        rules.push(Rule {
            keyword: keyword.to_string(),
            category: category.to_string(),
        });
    }
    rules
}

/// Turns money text like "-12.50", "1,500" or "$3.2" into whole cents.
/// Cents in an i64 avoid the rounding errors of adding up f64 money.
pub fn parse_cents(text: &str) -> Result<i64, String> {
    let mut cleaned = text.trim().replace([',', '$'], "").replace("SGD", "");
    cleaned = cleaned.trim().to_string();
    if cleaned.is_empty() {
        return Err("empty amount".to_string());
    }

    // Some banks write money out as "(12.50)" or "12.50 DR".
    let mut negative = false;
    if cleaned.starts_with('(') && cleaned.ends_with(')') {
        negative = true;
        cleaned = cleaned[1..cleaned.len() - 1].to_string();
    }
    if cleaned.to_uppercase().ends_with("DR") {
        negative = true;
        cleaned = cleaned[..cleaned.len() - 2].trim().to_string();
    } else if cleaned.to_uppercase().ends_with("CR") {
        cleaned = cleaned[..cleaned.len() - 2].trim().to_string();
    }
    if cleaned.starts_with('-') {
        negative = !negative;
    }
    let digits = cleaned.trim_start_matches('-').trim_start_matches('+');

    let (dollars_text, cents_text) = match digits.split_once('.') {
        Some((d, c)) => (d, c),
        None => (digits, "0"),
    };

    let dollars: i64 = match dollars_text.parse() {
        Ok(n) => n,
        Err(_) => return Err(format!("not a number: {text}")),
    };

    let cents: i64 = match cents_text.len() {
        1 => match cents_text.parse::<i64>() {
            Ok(n) => n * 10,
            Err(_) => return Err(format!("not a number: {text}")),
        },
        2 => match cents_text.parse::<i64>() {
            Ok(n) => n,
            Err(_) => return Err(format!("not a number: {text}")),
        },
        _ => return Err(format!("too many decimal places: {text}")),
    };

    let total = dollars * 100 + cents;
    if negative { Ok(-total) } else { Ok(total) }
}

fn month_number(name: &str) -> Option<u32> {
    let months = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    let lower = name.to_lowercase();
    for (i, m) in months.iter().enumerate() {
        if lower.starts_with(m) {
            return Some(i as u32 + 1);
        }
    }
    None
}

/// Turns a date into "YYYY-MM-DD".
/// Accepts 2026-11-03, 03/11/2026 (day first, as SG banks write it),
/// and 03 Nov 2026.
pub fn parse_date(date: &str) -> Result<String, String> {
    let date = date.trim();
    let bad = || format!("unknown date format: {date}");

    let (y, m, d): (&str, String, &str);
    let dash: Vec<&str> = date.split('-').collect();
    let slash: Vec<&str> = date.split('/').collect();
    let space: Vec<&str> = date.split_whitespace().collect();

    if dash.len() == 3 && dash[0].len() == 4 {
        y = dash[0];
        m = dash[1].to_string();
        d = dash[2];
    } else if slash.len() == 3 && slash[2].len() == 4 {
        y = slash[2];
        m = slash[1].to_string();
        d = slash[0];
    } else if space.len() == 3 && space[2].len() == 4 {
        let Some(n) = month_number(space[1]) else {
            return Err(bad());
        };
        y = space[2];
        m = n.to_string();
        d = space[0];
    } else {
        return Err(bad());
    }

    let year: u32 = y.parse().map_err(|_| bad())?;
    let month: u32 = m.parse().map_err(|_| bad())?;
    let day: u32 = d.parse().map_err(|_| bad())?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return Err(bad());
    }
    Ok(format!("{year:04}-{month:02}-{day:02}"))
}

/// Turns a date into its month, "2026-11".
#[allow(dead_code)]
pub fn month_of(date: &str) -> Result<String, String> {
    let ymd = parse_date(date)?;
    Ok(ymd[..7].to_string())
}

const MONTH_NAMES: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// "2026-11-03" -> "03 Nov" (or "03 Nov 26" with the year).
pub fn short_date(ymd: &str, with_year: bool) -> String {
    let month: usize = ymd.get(5..7).and_then(|m| m.parse().ok()).unwrap_or(1);
    let name = MONTH_NAMES[(month.clamp(1, 12)) - 1];
    let day = ymd.get(8..10).unwrap_or("");
    if with_year {
        format!("{day} {name} {}", ymd.get(2..4).unwrap_or(""))
    } else {
        format!("{day} {name}")
    }
}

/// "2026-11" -> "Nov 2026".
pub fn month_label(month: &str) -> String {
    let m: usize = month.get(5..7).and_then(|m| m.parse().ok()).unwrap_or(1);
    format!(
        "{} {}",
        MONTH_NAMES[(m.clamp(1, 12)) - 1],
        month.get(..4).unwrap_or("")
    )
}

/// Finds the category for a description, using the first matching rule.
pub fn categorise(description: &str, rules: &[Rule]) -> String {
    let lower = description.to_lowercase();
    for rule in rules {
        let keyword = rule.keyword.trim().to_lowercase();
        if !keyword.is_empty() && lower.contains(&keyword) {
            return rule.category.clone();
        }
    }
    UNCATEGORISED.to_string()
}

/// Formats cents as dollars: -1250 -> "-12.50".
pub fn dollars(cents: i64) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    let abs = cents.abs();
    // Add thousands separators: 150000 cents -> "1,500.00".
    let whole = (abs / 100).to_string();
    let mut grouped = String::new();
    let len = whole.len();
    for (i, ch) in whole.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    format!("{sign}{grouped}.{:02}", abs % 100)
}

/// Formats cents as money with a dollar sign: -1250 -> "-$12.50".
pub fn money(cents: i64) -> String {
    if cents < 0 {
        format!("-${}", dollars(-cents))
    } else {
        format!("${}", dollars(cents))
    }
}

/// Which column holds what, found from the header row.
struct Columns {
    date: usize,
    description: Vec<usize>,
    amount: Option<usize>,
    debit: Option<usize>,
    credit: Option<usize>,
}

fn find_columns(header: &[String]) -> Option<Columns> {
    let mut date = None;
    let mut description = Vec::new();
    let mut amount = None;
    let mut debit = None;
    let mut credit = None;

    for (i, name) in header.iter().enumerate() {
        let n = name.trim().to_lowercase();
        if date.is_none() && n.contains("date") && !n.contains("value") {
            date = Some(i);
        } else if n.contains("description")
            || n.contains("reference")
            || n.contains("details")
            || n.contains("narrative")
            || n.contains("merchant")
            || n.starts_with("transaction ref")
        {
            description.push(i);
        } else if n.contains("debit") || n.contains("withdrawal") || n == "out" {
            debit = Some(i);
        } else if n.contains("credit") || n.contains("deposit") || n == "in" {
            credit = Some(i);
        } else if n.contains("amount") {
            amount = Some(i);
        }
    }

    let date = date?;
    if description.is_empty() {
        return None;
    }
    if amount.is_none() && debit.is_none() && credit.is_none() {
        return None;
    }
    Some(Columns {
        date,
        description,
        amount,
        debit,
        credit,
    })
}

/// What loading a statement gives back.
pub struct Loaded {
    pub transactions: Vec<Transaction>,
    pub warnings: Vec<String>,
}

/// Reads a statement from CSV text. Bank exports often have a few
/// lines of account info before the real header, so we look for the
/// first row that has date, description and amount columns.
/// Handles either one Amount column or separate Debit / Credit columns.
pub fn load_statement_text(text: &str, rules: &[Rule]) -> Result<Loaded, Box<dyn Error>> {
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(text.as_bytes());

    let mut columns: Option<Columns> = None;
    let mut transactions = Vec::new();
    let mut warnings = Vec::new();
    let mut line = 0;

    for result in reader.records() {
        line += 1;
        let record = match result {
            Ok(r) => r,
            Err(e) => {
                warnings.push(format!("line {line}: {e}"));
                continue;
            }
        };
        let fields: Vec<String> = record.iter().map(|f| f.to_string()).collect();

        // Still looking for the header row.
        let cols = match &columns {
            Some(c) => c,
            None => {
                columns = find_columns(&fields);
                continue;
            }
        };

        // Skip blank rows and footer rows.
        let date_text = fields.get(cols.date).map(|s| s.trim()).unwrap_or("");
        if date_text.is_empty() {
            continue;
        }

        let ymd = match parse_date(date_text) {
            Ok(m) => m,
            Err(e) => {
                warnings.push(format!("line {line}: {e}"));
                continue;
            }
        };

        let mut parts = Vec::new();
        for &i in &cols.description {
            if let Some(p) = fields.get(i) {
                let p = p.trim();
                if !p.is_empty() {
                    parts.push(p.to_string());
                }
            }
        }
        let description = parts.join(" ");

        let cents = if let Some(i) = cols.amount {
            match parse_cents(fields.get(i).map(|s| s.as_str()).unwrap_or("")) {
                Ok(c) => c,
                Err(e) => {
                    warnings.push(format!("line {line}: {e}"));
                    continue;
                }
            }
        } else {
            // Separate columns: debit is money out, credit is money in.
            let mut total = 0;
            let mut found = false;
            if let Some(i) = cols.debit {
                let t = fields.get(i).map(|s| s.trim()).unwrap_or("");
                if !t.is_empty() {
                    match parse_cents(t) {
                        Ok(c) => {
                            total -= c.abs();
                            found = true;
                        }
                        Err(e) => {
                            warnings.push(format!("line {line}: {e}"));
                            continue;
                        }
                    }
                }
            }
            if let Some(i) = cols.credit {
                let t = fields.get(i).map(|s| s.trim()).unwrap_or("");
                if !t.is_empty() {
                    match parse_cents(t) {
                        Ok(c) => {
                            total += c.abs();
                            found = true;
                        }
                        Err(e) => {
                            warnings.push(format!("line {line}: {e}"));
                            continue;
                        }
                    }
                }
            }
            if !found {
                warnings.push(format!("line {line}: no amount"));
                continue;
            }
            total
        };

        let category = categorise(&description, rules);
        transactions.push(Transaction {
            date: date_text.to_string(),
            month: ymd[..7].to_string(),
            ymd,
            description,
            cents,
            category,
        });
    }

    if columns.is_none() {
        return Err(
            "couldn't find a header row with Date, Description and Amount \
                    (or Debit/Credit) columns"
                .into(),
        );
    }

    Ok(Loaded {
        transactions,
        warnings,
    })
}

pub fn load_statement(path: &Path, rules: &[Rule]) -> Result<Loaded, Box<dyn Error>> {
    let bytes = std::fs::read(path)?;
    // Lossy: a stray non-UTF-8 byte in a description shouldn't stop the load.
    let text = String::from_utf8_lossy(&bytes);
    load_statement_text(&text, rules)
}

pub fn load_rules(path: &Path) -> Result<Vec<Rule>, Box<dyn Error>> {
    let mut reader = csv::ReaderBuilder::new().flexible(true).from_path(path)?;
    let mut rules = Vec::new();
    for result in reader.records() {
        let record = result?;
        let keyword = record.get(0).unwrap_or("").trim().to_string();
        let category = record.get(1).unwrap_or("").trim().to_string();
        if !keyword.is_empty() && !category.is_empty() {
            rules.push(Rule { keyword, category });
        }
    }
    Ok(rules)
}

pub fn save_rules(path: &Path, rules: &[Rule]) -> Result<(), Box<dyn Error>> {
    let mut writer = csv::Writer::from_path(path)?;
    writer.write_record(["Keyword", "Category"])?;
    for rule in rules {
        writer.write_record([&rule.keyword, &rule.category])?;
    }
    writer.flush()?;
    Ok(())
}

/// Adds `incoming` to `existing`, skipping transactions that are already
/// there. Counts are compared, so two genuine identical rides on the same
/// day are kept, but loading the same statement twice adds nothing.
/// Returns how many were added and how many skipped.
pub fn merge(existing: &mut Vec<Transaction>, incoming: Vec<Transaction>) -> (usize, usize) {
    let mut have: HashMap<String, usize> = HashMap::new();
    for t in existing.iter() {
        *have.entry(t.key()).or_insert(0) += 1;
    }

    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut added = 0;
    let mut skipped = 0;
    for t in incoming {
        let key = t.key();
        let count = seen.entry(key.clone()).or_insert(0);
        *count += 1;
        if *count > *have.get(&key).unwrap_or(&0) {
            existing.push(t);
            added += 1;
        } else {
            skipped += 1;
        }
    }
    (added, skipped)
}

/// Shortens a description to a merchant name: drops numbers and symbols,
/// so "SPOTIFY P2F3" and "SPOTIFY P9X1" both become "spotify".
pub fn merchant(description: &str) -> String {
    let mut words = Vec::new();
    for word in description.split_whitespace() {
        let cleaned: String = word
            .chars()
            .filter(|c| c.is_alphabetic() || *c == '.' || *c == '\'')
            .collect::<String>()
            .to_lowercase();
        // Keep words that are mostly letters (drops codes like "P2F3").
        let letters = word.chars().filter(|c| c.is_alphabetic()).count();
        if cleaned.len() >= 2 && letters * 2 > word.chars().count() {
            words.push(cleaned);
        }
    }
    if words.is_empty() {
        description.trim().to_lowercase()
    } else {
        words.join(" ")
    }
}

/// Short weekday name for a "YYYY-MM-DD" date, e.g. "Mon".
/// Uses Sakamoto's method, so no date library is needed.
pub fn weekday(ymd: &str) -> &'static str {
    let parts: Vec<i64> = ymd.split('-').filter_map(|p| p.parse().ok()).collect();
    if parts.len() != 3 {
        return "";
    }
    let (mut y, m, d) = (parts[0], parts[1], parts[2]);
    const T: [i64; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    if m < 3 {
        y -= 1;
    }
    if !(1..=12).contains(&m) {
        return "";
    }
    let day = (y + y / 4 - y / 100 + y / 400 + T[(m - 1) as usize] + d).rem_euclid(7);
    ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][day as usize]
}

/// Makes a bank description easier to read: "SHENG SIONG YISHUN" becomes
/// "Sheng Siong Yishun". Short codes like "SG" and words with digits stay
/// as they are.
pub fn tidy_name(description: &str) -> String {
    let mut words = Vec::new();
    for word in description.split_whitespace() {
        let has_digit = word.chars().any(|c| c.is_ascii_digit());
        let letters = word.chars().filter(|c| c.is_alphabetic()).count();
        if has_digit || letters <= 2 || word.contains('/') {
            words.push(word.to_string());
        } else {
            let lower = word.to_lowercase();
            let mut chars = lower.chars();
            let first = chars
                .next()
                .map(|c| c.to_uppercase().to_string())
                .unwrap_or_default();
            words.push(format!("{first}{}", chars.as_str()));
        }
    }
    words.join(" ")
}

/// A charge that repeats every month.
#[derive(Debug, Clone)]
pub struct Subscription {
    pub merchant: String,
    pub example: String,
    pub typical_cents: i64, // negative
    pub months: usize,
    pub category: String,
}

/// Finds merchants charged once a month, in at least `min_months`
/// different months, for nearly the same amount (within 5%).
pub fn find_subscriptions(transactions: &[Transaction], min_months: usize) -> Vec<Subscription> {
    let mut groups: BTreeMap<String, Vec<&Transaction>> = BTreeMap::new();
    for t in transactions {
        if t.cents < 0 {
            groups.entry(merchant(&t.description)).or_default().push(t);
        }
    }

    let mut found = Vec::new();
    for (name, list) in groups {
        let months: BTreeSet<&str> = list.iter().map(|t| t.month.as_str()).collect();
        if months.len() < min_months || list.len() != months.len() {
            continue;
        }
        let mut amounts: Vec<i64> = list.iter().map(|t| t.cents).collect();
        amounts.sort();
        let median = amounts[amounts.len() / 2];
        let tolerance = (median.abs() / 20).max(10);
        let all_close = amounts.iter().all(|a| (a - median).abs() <= tolerance);
        if !all_close {
            continue;
        }
        found.push(Subscription {
            merchant: name,
            example: list[0].description.clone(),
            typical_cents: median,
            months: months.len(),
            category: list[0].category.clone(),
        });
    }
    found.sort_by_key(|s| s.typical_cents);
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_amounts_into_cents() {
        assert_eq!(parse_cents("-12.50"), Ok(-1250));
        assert_eq!(parse_cents("1,500.00"), Ok(150000));
        assert_eq!(parse_cents("$3.2"), Ok(320));
        assert_eq!(parse_cents("7"), Ok(700));
        assert_eq!(parse_cents("-0.05"), Ok(-5));
        assert_eq!(parse_cents("(12.50)"), Ok(-1250));
        assert_eq!(parse_cents("12.50 DR"), Ok(-1250));
        assert_eq!(parse_cents("SGD 20.00"), Ok(2000));
    }

    #[test]
    fn rejects_bad_amounts() {
        assert!(parse_cents("abc").is_err());
        assert!(parse_cents("").is_err());
        assert!(parse_cents("1.234").is_err());
    }

    #[test]
    fn reads_date_formats() {
        assert_eq!(month_of("2026-11-03"), Ok("2026-11".to_string()));
        assert_eq!(month_of("03/11/2026"), Ok("2026-11".to_string()));
        assert_eq!(month_of("3/1/2026"), Ok("2026-01".to_string()));
        assert_eq!(month_of("03 Nov 2026"), Ok("2026-11".to_string()));
        assert_eq!(parse_date("3/1/2026"), Ok("2026-01-03".to_string()));
        assert!(month_of("Nov 3").is_err());
        assert!(parse_date("2026-13-01").is_err());
        assert_eq!(short_date("2026-11-03", false), "03 Nov");
        assert_eq!(month_label("2026-11"), "Nov 2026");
    }

    #[test]
    fn categorises_ignoring_case() {
        let rules = default_rules();
        assert_eq!(categorise("GRAB *RIDE 1234", &rules), "Transport");
        assert_eq!(categorise("NTUC FairPrice Jurong", &rules), "Groceries");
        assert_eq!(categorise("Mystery Shop", &rules), UNCATEGORISED);
    }

    #[test]
    fn formats_dollars() {
        assert_eq!(dollars(-1250), "-12.50");
        assert_eq!(dollars(5), "0.05");
        assert_eq!(dollars(150000), "1,500.00");
        assert_eq!(dollars(123456789), "1,234,567.89");
        assert_eq!(money(-47436), "-$474.36");
        assert_eq!(money(5), "$0.05");
    }

    #[test]
    fn loads_single_amount_column() {
        let csv = "Date,Description,Amount\n\
                   2026-11-03,GRAB RIDE,-12.50\n\
                   2026-11-04,SALARY ACME,3000.00\n";
        let loaded = load_statement_text(csv, &default_rules()).unwrap();
        assert_eq!(loaded.transactions.len(), 2);
        assert_eq!(loaded.transactions[0].cents, -1250);
        assert_eq!(loaded.transactions[0].category, "Transport");
        assert_eq!(loaded.transactions[1].category, "Income");
    }

    #[test]
    fn loads_debit_credit_with_preamble() {
        let csv = "Account Details For:,My Account 123\n\
                   Statement as at:,30 Nov 2026\n\
                   \n\
                   Transaction Date,Reference,Debit Amount,Credit Amount,Transaction Ref1\n\
                   03 Nov 2026,POS,8.40,,NTUC FAIRPRICE\n\
                   05 Nov 2026,GIRO,,2500.00,SALARY\n\
                   bad date,POS,1.00,,X\n";
        let loaded = load_statement_text(csv, &default_rules()).unwrap();
        assert_eq!(loaded.transactions.len(), 2);
        assert_eq!(loaded.transactions[0].cents, -840);
        assert_eq!(loaded.transactions[0].category, "Groceries");
        assert_eq!(loaded.transactions[1].cents, 250000);
        assert_eq!(loaded.warnings.len(), 1);
    }

    #[test]
    fn errors_without_header() {
        let csv = "just,some,numbers\n1,2,3\n";
        assert!(load_statement_text(csv, &default_rules()).is_err());
    }

    fn t(ymd: &str, desc: &str, cents: i64) -> Transaction {
        Transaction {
            date: ymd.to_string(),
            ymd: ymd.to_string(),
            month: ymd[..7].to_string(),
            description: desc.to_string(),
            cents,
            category: UNCATEGORISED.to_string(),
        }
    }

    #[test]
    fn merge_skips_duplicates_but_keeps_real_repeats() {
        let mut have = vec![
            t("2026-11-04", "BUS/MRT", -390),
            t("2026-11-04", "BUS/MRT", -390),
        ];
        let incoming = vec![
            t("2026-11-04", "BUS/MRT", -390),
            t("2026-11-04", "BUS/MRT", -390),
            t("2026-11-04", "BUS/MRT", -390),
            t("2026-11-05", "GRAB", -1200),
        ];
        let (added, skipped) = merge(&mut have, incoming);
        assert_eq!((added, skipped), (2, 2));
        assert_eq!(have.len(), 4);
    }

    #[test]
    fn merchant_drops_codes() {
        assert_eq!(merchant("SPOTIFY P2F3"), "spotify");
        assert_eq!(merchant("GRAB *RIDE 8812"), "grab ride");
        assert_eq!(merchant("NETFLIX.COM"), "netflix.com");
    }

    #[test]
    fn finds_monthly_subscriptions() {
        let list = vec![
            t("2026-10-09", "SPOTIFY P2F3", -1198),
            t("2026-11-09", "SPOTIFY P9X1", -1198),
            t("2026-10-02", "NTUC FAIRPRICE", -4630),
            t("2026-11-02", "NTUC FAIRPRICE", -5210),
            t("2026-11-12", "NTUC FAIRPRICE", -900),
            t("2026-10-05", "KOPITIAM", -680),
            t("2026-11-16", "KOPITIAM", -720),
        ];
        let subs = find_subscriptions(&list, 2);
        assert_eq!(subs.len(), 1);
        assert_eq!(subs[0].merchant, "spotify");
        assert_eq!(subs[0].typical_cents, -1198);
    }

    #[test]
    fn weekdays() {
        assert_eq!(weekday("2026-11-30"), "Mon");
        assert_eq!(weekday("2026-12-06"), "Sun");
        assert_eq!(weekday("2024-02-29"), "Thu");
    }

    #[test]
    fn tidies_names() {
        assert_eq!(tidy_name("SHENG SIONG YISHUN"), "Sheng Siong Yishun");
        assert_eq!(tidy_name("AMAZON SG"), "Amazon SG");
        assert_eq!(tidy_name("GRAB *RIDE 8812"), "Grab *ride 8812");
        assert_eq!(tidy_name("NETFLIX.COM"), "Netflix.com");
        assert_eq!(tidy_name("BUS/MRT 2041"), "BUS/MRT 2041");
    }
}
