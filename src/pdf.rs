// pdf.rs: reading PDF bank statements.
//
// Singapore banks (DBS/POSB, OCBC, UOB, Citi, HSBC, Standard Chartered,
// Maybank, Trust and others) each lay their PDFs out differently, so this
// doesn't try to know every bank. Instead it looks for what every statement
// has: lines that start with a date and end with one or more amounts.
//
// Money in or out is worked out, in order of trust, from:
// 1. "CR" / "DR" after the amount, or a minus sign or brackets;
// 2. the running balance: if the balance went up, it was money in;
// 3. on a credit card statement (no balance), charges are money out;
// 4. otherwise, words like SALARY or "PAYNOW FROM" mean money in.

use std::path::Path;

use crate::ledger::{self, Loaded, Rule, Transaction};

/// Lines that are totals or balances rather than transactions.
const NOT_TRANSACTIONS: [&str; 14] = [
    "BALANCE B/F",
    "BALANCE C/F",
    "BALANCE BROUGHT FORWARD",
    "BALANCE CARRIED FORWARD",
    "OPENING BALANCE",
    "CLOSING BALANCE",
    "PREVIOUS BALANCE",
    "NEW BALANCE",
    "PREVIOUS STATEMENT BALANCE",
    "TOTAL",
    "SUB-TOTAL",
    "SUBTOTAL",
    "MINIMUM PAYMENT",
    "PAYMENT DUE",
];

/// Words that usually mean money coming in, used only when nothing else
/// says which way the money went.
const MONEY_IN_WORDS: [&str; 10] = [
    "SALARY",
    "PAYNOW FROM",
    "TRANSFER FROM",
    "FUNDS TRANSFER FROM",
    "INTEREST",
    "REFUND",
    "CASHBACK",
    "REBATE",
    "DIVIDEND",
    "GIRO CREDIT",
];

/// Reads a PDF statement. Real PDFs can be odd enough to make the PDF
/// library panic (or recurse very deeply), so the work runs on its own
/// thread with a big stack, and a panic there becomes an error message
/// instead of closing the app.
pub fn load_pdf(path: &Path, rules: &[Rule]) -> Result<Loaded, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let rules = rules.to_vec();
    guarded(move || load_pdf_bytes(&bytes, &rules))
}

/// The text the app pulls out of a PDF, followed by what it made of it.
/// Used by "Save what the app read from a PDF", so people can show how
/// their bank lays out a statement (after blanking out private details).
pub fn describe_pdf(path: &Path, rules: &[Rule]) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let rules = rules.to_vec();
    guarded(move || {
        let text = extract_text(&bytes)?;
        let loaded = load_pdf_text(&text, &rules);
        let mut out = String::from(
            "Text the Budget app read from this PDF.\n\
             Blank out names, account numbers and anything private before sharing.\n\n\
             ===== TEXT =====\n",
        );
        out.push_str(&text);
        out.push_str("\n\n===== TRANSACTIONS FOUND =====\n");
        for t in &loaded.transactions {
            out.push_str(&format!(
                "{} | {} | {}\n",
                t.ymd,
                t.description,
                ledger::money(t.cents)
            ));
        }
        out.push_str("\n===== LINES SKIPPED =====\n");
        for w in &loaded.warnings {
            out.push_str(w);
            out.push('\n');
        }
        Ok(out)
    })
}

/// Real PDFs can be odd enough to make the PDF library panic (or recurse
/// very deeply), so PDF work runs on its own thread with a big stack, and a
/// panic there becomes an error message instead of closing the app.
fn guarded<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let worker = std::thread::Builder::new()
        .name("pdf".into())
        .stack_size(256 * 1024 * 1024)
        .spawn(work)
        .map_err(|e| e.to_string())?;
    match worker.join() {
        Ok(result) => result,
        Err(panic) => Err(format!(
            "couldn't read this PDF ({}). Try opening it, choosing Print, then \"Save as PDF\", and load that copy",
            panic_message(&panic)
        )),
    }
}

fn load_pdf_bytes(bytes: &[u8], rules: &[Rule]) -> Result<Loaded, String> {
    let text = extract_text(bytes)?;
    if text.trim().is_empty() {
        return Err(
            "this PDF has no text in it (it may be a scanned image). Download the e-statement from internet banking instead."
                .to_string(),
        );
    }
    let loaded = load_pdf_text(&text, rules);
    if loaded.transactions.is_empty() {
        return Err("no transactions found in this PDF. To help fix it, use More, then \"Save what the app read from a PDF\", blank out private details, and share a few lines".to_string());
    }
    Ok(loaded)
}

/// Pulls the text out of a PDF. pdf-extract keeps lines in a better order,
/// so it goes first; if it fails or panics, lopdf's simpler reader has a go.
fn extract_text(bytes: &[u8]) -> Result<String, String> {
    let first = std::panic::catch_unwind(|| pdf_extract::extract_text_from_mem(bytes));
    let first_problem = match first {
        Ok(Ok(text)) if !text.trim().is_empty() => return Ok(text),
        Ok(Ok(_)) => "no text".to_string(),
        Ok(Err(e)) => e.to_string(),
        Err(panic) => panic_message(&panic),
    };
    let lower = first_problem.to_lowercase();
    if lower.contains("encrypt") || lower.contains("password") {
        return Err(LOCKED.to_string());
    }
    // Err(true) means the PDF is locked.
    let second = std::panic::catch_unwind(|| -> Result<String, bool> {
        let doc = lopdf::Document::load_mem(bytes).map_err(|_| false)?;
        if doc.is_encrypted() {
            return Err(true);
        }
        let pages: Vec<u32> = doc.get_pages().keys().copied().collect();
        let text: Vec<String> = doc
            .extract_text_chunks(&pages)
            .into_iter()
            .filter_map(Result::ok)
            .collect();
        Ok(text.join("\n"))
    });
    match second {
        Ok(Ok(text)) if !text.trim().is_empty() => Ok(text),
        Ok(Ok(_)) if first_problem == "no text" => Ok(String::new()),
        Ok(Err(true)) => Err(LOCKED.to_string()),
        _ => Err(format!(
            "couldn't read this PDF ({first_problem}). Try opening it, choosing Print, then \"Save as PDF\", and load that copy"
        )),
    }
}

fn panic_message(panic: &Box<dyn std::any::Any + Send>) -> String {
    panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_else(|| "unknown problem".to_string())
}

const LOCKED: &str = "this PDF is password-protected. Open it in your PDF reader, choose Print, then \"Save as PDF\" to make an unlocked copy, and load that copy";

/// One line, split into its parts.
struct Line {
    ymd: Option<String>, // None if the line has no year and we must guess
    day: u32,
    month: u32,
    description: String,
    amounts: Vec<Amount>,
}

#[derive(Clone, Copy)]
struct Amount {
    cents: i64,        // always positive
    sign: Option<i64>, // Some(-1) or Some(1) when the PDF says so
    from_crdr: bool,   // the sign came from "CR" or "DR"
}

pub fn load_pdf_text(text: &str, rules: &[Rule]) -> Loaded {
    // Three ways of reading the text; keep whichever finds the most.
    let tries = [
        parse_lines(text, rules),
        parse_balance_chain(text, rules),
        // Some PDFs come out with one transaction spread over several
        // lines (date, then description, then amounts).
        parse_lines(&regroup(text), rules),
    ];
    tries
        .into_iter()
        .max_by_key(|l| l.transactions.len())
        .expect("three tries")
}

/// For statements whose text comes out with everything run together, like
/// DBS/POSB: "02/11/2026Debit Card TransactionLUCKIN COFFEE SGP
/// 29OCT1111-2222-3333-44443.58 96.50  02/11/2026...". The amount is
/// glued to a card number, but the running balance at the end of each
/// transaction is clean, so the amount is worked out from how much the
/// balance moved.
fn parse_balance_chain(text: &str, rules: &[Rule]) -> Loaded {
    let mut transactions = Vec::new();
    let mut warnings = Vec::new();
    let mut balance: Option<i64> = None;

    for record in split_at_dates(text).lines() {
        let record = record.trim();
        let upper = record.to_uppercase();
        let words: Vec<&str> = record.split_whitespace().collect();
        let last_amount = words
            .iter()
            .rev()
            .find_map(|w| parse_amount(w).map(|a| a.cents * a.sign.unwrap_or(1)));

        let Some(ymd) = full_date_prefix(record) else {
            // "Balance Brought Forward SGD 365.86" and the like.
            if upper.contains("BROUGHT FORWARD")
                || upper.contains("BALANCE B/F")
                || upper.contains("OPENING BALANCE")
                || upper.contains("PREVIOUS BALANCE")
            {
                balance = last_amount.or(balance);
            }
            continue;
        };
        let rest = record[10..].trim();
        let rest_words: Vec<&str> = rest.split_whitespace().collect();
        let Some((&last, body)) = rest_words.split_last() else {
            continue;
        };
        let Some(new_balance) = parse_amount(last).map(|a| a.cents * a.sign.unwrap_or(1)) else {
            continue;
        };
        let Some(old) = balance else {
            warnings.push(format!("Skipped (no starting balance yet): {record}"));
            balance = Some(new_balance);
            continue;
        };
        balance = Some(new_balance);
        let cents = new_balance - old;
        if cents == 0 {
            continue;
        }

        // Take the amount off the end of the description.
        let mut body: Vec<String> = body.iter().map(|w| w.to_string()).collect();
        if let Some(tail) = body.pop() {
            let plain = format!("{}.{:02}", cents.abs() / 100, cents.abs() % 100);
            let commas = ledger::money(cents.abs())
                .trim_start_matches('$')
                .to_string();
            let cut = [commas.as_str(), plain.as_str()]
                .iter()
                .find_map(|a| tail.strip_suffix(a).map(str::to_string))
                .unwrap_or(tail);
            body.push(cut);
        }
        let description = tidy_description(&body.join(" "));
        if description.is_empty() {
            continue;
        }
        transactions.push(Transaction {
            date: ymd.clone(),
            month: ymd[..7].to_string(),
            category: ledger::categorise(&description, rules),
            description,
            cents,
            ymd,
        });
    }
    Loaded {
        transactions,
        warnings,
    }
}

/// Starts a new line before each "dd/mm/yyyy" date and before balance
/// lines, so every transaction ends up on a line of its own.
fn split_at_dates(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len() + 64);
    for i in 0..chars.len() {
        let date_here = i + 10 <= chars.len()
            && (i == 0 || !chars[i - 1].is_ascii_digit())
            && chars[i..i + 10].iter().enumerate().all(|(k, c)| match k {
                2 | 5 => *c == '/',
                _ => c.is_ascii_digit(),
            });
        let rest: String = chars[i..chars.len().min(i + 24)].iter().collect();
        let rest = rest.to_uppercase();
        let marker = rest.starts_with("BALANCE BROUGHT")
            || rest.starts_with("BALANCE CARRIED")
            || rest.starts_with("TOTAL BALANCE");
        if date_here || marker {
            out.push('\n');
        }
        out.push(chars[i]);
    }
    out
}

/// "02/11/2026..." at the very start of a line, as "2026-11-02".
fn full_date_prefix(line: &str) -> Option<String> {
    let head = line.get(..10)?;
    let ok = head.chars().enumerate().all(|(k, c)| match k {
        2 | 5 => c == '/',
        _ => c.is_ascii_digit(),
    });
    if !ok {
        return None;
    }
    ledger::parse_date(head).ok()
}

/// Cleans up run-together bank text: "TransactionLUCKIN" gets its space
/// back, "&amp;" becomes "&", card numbers and the "29OCT" before them go,
/// and the transaction-type prefix is dropped so the merchant comes first.
fn tidy_description(text: &str) -> String {
    let text = text.replace("&amp;", "&");
    let mut spaced = String::with_capacity(text.len() + 8);
    let mut prev: Option<char> = None;
    for c in text.chars() {
        if let Some(p) = prev
            && p.is_lowercase()
            && (c.is_uppercase() || c.is_ascii_digit())
        {
            spaced.push(' ');
        }
        spaced.push(c);
        prev = Some(c);
    }
    let mut words: Vec<String> = Vec::new();
    for word in spaced.split_whitespace() {
        let w = strip_card_number(word);
        if w.is_empty() {
            continue;
        }
        words.push(w.to_string());
    }
    let mut out = words.join(" ");
    for prefix in [
        "Debit Card Transaction ",
        "Point-of-Sale Transaction ",
        "Advice FAST Payment / Receipt ",
        "FAST Payment / Receipt ",
    ] {
        if let Some(rest) = out.strip_prefix(prefix) {
            out = rest.to_string();
        }
    }
    tidy_paynow(out.trim())
}

/// DBS writes PayNow as "PAYNOW TRANSFER 1234567TO: CORNER SHOPOTHER" and
/// "INCOMING PAYNOW REF 7439401FROM: A FRIENDPAYNOW TRANSFEROTHER".
/// These become "PayNow to CORNER SHOP" and "PayNow from A FRIEND".
fn tidy_paynow(text: &str) -> String {
    let upper = text.to_uppercase();
    if upper.contains("I-BANKTRANSFER") || upper.contains("I-BANK TRANSFER") {
        return "Transfer between accounts (digibank)".to_string();
    }
    let (word, at) = if let Some(i) = upper.find("FROM:") {
        ("from", i + 5)
    } else if let Some(i) = upper.find("TO:") {
        ("to", i + 3)
    } else {
        return text.to_string();
    };
    if !upper.contains("PAYNOW") && !upper.contains("FAST") {
        return text.to_string();
    }
    let mut who = text[at..].trim().to_string();
    for suffix in ["OTHER", "PAYNOW TRANSFER", "OTHR"] {
        if who.to_uppercase().ends_with(suffix) && who.len() > suffix.len() {
            who.truncate(who.len() - suffix.len());
            who = who.trim().to_string();
        }
    }
    if who.is_empty() {
        return text.to_string();
    }
    format!("PayNow {word} {who}")
}

/// "29OCT1111-2222-3333-4444" -> "" and "SGP" -> "SGP".
fn strip_card_number(word: &str) -> &str {
    let bytes = word.as_bytes();
    let n = bytes.len();
    let is_card = |s: &[u8]| {
        s.len() == 19
            && s.iter().enumerate().all(|(k, b)| match k {
                4 | 9 | 14 => *b == b'-',
                _ => b.is_ascii_digit(),
            })
    };
    if n < 19 || !is_card(&bytes[n - 19..]) {
        return word;
    }
    let before = &word[..n - 19];
    // A "29OCT" date in front of the card number goes too.
    let is_short_date = before.len() == 5
        && before[..2].chars().all(|c| c.is_ascii_digit())
        && month_number(&before[2..]).is_some();
    if is_short_date { "" } else { before }
}

/// Rebuilds one line per transaction: a line starting with a date begins a
/// new transaction, and the next few lines without a date belong to it.
/// Amounts are moved to the end, where `parse_lines` expects them.
fn regroup(text: &str) -> String {
    const MAX_EXTRA_LINES: usize = 5;
    let mut out: Vec<String> = Vec::new();
    let mut words: Vec<String> = Vec::new();
    let mut extra = 0;
    let mut open = false;

    let finish = |words: &mut Vec<String>, out: &mut Vec<String>| {
        if words.is_empty() {
            return;
        }
        let (mut text, mut money): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
        let mut i = 0;
        // The date stays at the front.
        let refs: Vec<&str> = words.iter().map(String::as_str).collect();
        let used = date_at(&refs, 0).map(|d| d.3).unwrap_or(0);
        text.extend(words[..used].iter().cloned());
        i += used;
        while i < words.len() {
            let w = &words[i];
            let next_is_crdr = words
                .get(i + 1)
                .is_some_and(|n| n.eq_ignore_ascii_case("CR") || n.eq_ignore_ascii_case("DR"));
            if parse_amount(w).is_some() {
                if next_is_crdr {
                    money.push(format!("{w} {}", words[i + 1]));
                    i += 2;
                    continue;
                }
                money.push(w.clone());
            } else {
                text.push(w.clone());
            }
            i += 1;
        }
        text.extend(money);
        out.push(text.join(" "));
        words.clear();
    };

    for raw in text.lines() {
        let line: Vec<&str> = raw.split_whitespace().collect();
        if line.is_empty() {
            continue;
        }
        let joined = line.join(" ");
        // A card's posting date on its own line, right after the
        // transaction date, belongs to the same transaction.
        let only_dates_so_far = {
            let refs: Vec<&str> = words.iter().map(String::as_str).collect();
            open && date_at(&refs, 0).is_some_and(|d| d.3 == refs.len())
        };
        if date_at(&line, 0).is_some() && !only_dates_so_far {
            finish(&mut words, &mut out);
            words.extend(line.iter().map(|w| w.to_string()));
            extra = 0;
            open = true;
        } else if open
            && extra < MAX_EXTRA_LINES
            && !is_column_header(&joined)
            && !(NOT_TRANSACTIONS
                .iter()
                .any(|w| joined.to_uppercase().contains(w))
                && words.len() > 2)
        {
            words.extend(line.iter().map(|w| w.to_string()));
            extra += 1;
        } else {
            finish(&mut words, &mut out);
            open = false;
            out.push(joined);
        }
    }
    finish(&mut words, &mut out);
    out.join("\n")
}

fn parse_lines(text: &str, rules: &[Rule]) -> Loaded {
    let year = statement_year(text);
    let card = looks_like_card(text);
    let mut transactions: Vec<Transaction> = Vec::new();
    let mut warnings = Vec::new();
    let mut balance: Option<i64> = None;
    // The last transaction can take one extra line of description.
    let mut can_continue = false;

    for raw in text.lines() {
        let line = raw.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() {
            continue;
        }
        let Some(parsed) = parse_line(&line) else {
            // A line without a date may finish the previous description.
            if can_continue
                && line.len() < 60
                && amounts_at_end(&line).1.is_empty()
                && !is_header(&line)
                && let Some(last) = transactions.last_mut()
            {
                last.description = format!("{} {}", last.description, line);
                last.category = ledger::categorise(&last.description, rules);
            }
            can_continue = false;
            continue;
        };
        can_continue = false;

        let upper = parsed.description.to_uppercase();
        if NOT_TRANSACTIONS.iter().any(|w| upper.contains(w)) {
            // Remember the balance so the next line can be compared with it.
            if let Some(last) = parsed.amounts.last() {
                balance = Some(last.cents * last.sign.unwrap_or(1));
            }
            continue;
        }
        if parsed.amounts.is_empty() || parsed.description.is_empty() {
            continue;
        }

        let amount = parsed.amounts[0];
        // On a card statement a plain amount is a charge, and a minus or
        // brackets (as Citi uses) means money back. CR / DR always win.
        let mut sign = if card && !amount.from_crdr {
            Some(if amount.sign == Some(-1) { 1 } else { -1 })
        } else {
            amount.sign
        };
        // With two or more amounts the last one is the running balance.
        if parsed.amounts.len() >= 2 {
            let new_balance = {
                let b = parsed.amounts[parsed.amounts.len() - 1];
                b.cents * b.sign.unwrap_or(1)
            };
            if sign.is_none()
                && let Some(old) = balance
            {
                let change = new_balance - old;
                if change.abs() == amount.cents {
                    sign = Some(change.signum());
                }
            }
            balance = Some(new_balance);
        }
        let sign = sign.unwrap_or_else(|| {
            if MONEY_IN_WORDS.iter().any(|w| upper.contains(w)) && !card {
                1
            } else {
                -1
            }
        });

        let ymd = match parsed.ymd {
            Some(ymd) => ymd,
            None => {
                let (y, m) = year;
                // A December line on a January statement is last year's.
                let y = if parsed.month > m + 1 { y - 1 } else { y };
                format!("{y:04}-{:02}-{:02}", parsed.month, parsed.day)
            }
        };
        if ledger::parse_date(&ymd).is_err() {
            warnings.push(format!("Skipped a line with a strange date: {line}"));
            continue;
        }
        let description = parsed.description.clone();
        transactions.push(Transaction {
            date: ymd.clone(),
            month: ymd[..7].to_string(),
            category: ledger::categorise(&description, rules),
            description,
            cents: sign * amount.cents,
            ymd,
        });
        can_continue = true;
    }
    Loaded {
        transactions,
        warnings,
    }
}

/// Credit card statements have no running balance and list charges as
/// plain amounts, with "CR" on payments.
fn looks_like_card(text: &str) -> bool {
    let upper = text.to_uppercase();
    (upper.contains("CARD") && upper.contains("MINIMUM PAYMENT"))
        || upper.contains("CREDIT CARD")
        || upper.contains("CARD STATEMENT")
        || upper.contains("CREDIT LIMIT")
}

/// The statement's year and month, from the latest full date in it.
/// Used for lines like "03 NOV" that leave the year out.
fn statement_year(text: &str) -> (i32, u32) {
    let mut best: Option<String> = None;
    for line in text.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        for i in 0..words.len() {
            for n in [1, 3] {
                if i + n > words.len() {
                    continue;
                }
                let candidate = words[i..i + n].join(" ");
                if let Ok(ymd) = ledger::parse_date(&candidate)
                    && best.as_ref().is_none_or(|b| &ymd > b)
                {
                    best = Some(ymd);
                }
            }
        }
    }
    match best {
        Some(ymd) => (
            ymd[..4].parse().unwrap_or(2026),
            ymd[5..7].parse().unwrap_or(12),
        ),
        None => (2026, 12),
    }
}

/// Splits "03 Nov GRAB *RIDE 16.80 3,981.10" into its parts. Returns None
/// if the line doesn't start with a date.
fn parse_line(line: &str) -> Option<Line> {
    let words: Vec<&str> = line.split_whitespace().collect();
    let (ymd, day, month, used) = date_at(&words, 0)?;
    let mut start = used;
    // Card statements often have a second date (posting date). Skip it.
    if let Some((_, _, _, more)) = date_at(&words, start) {
        start += more;
    }
    // OCBC-style value dates and time stamps: skip a few more date-ish words.
    let rest = words[start..].join(" ");
    let (description, amounts) = amounts_at_end(&rest);
    Some(Line {
        ymd,
        day,
        month,
        description: description
            .trim_matches(|c: char| c == '-' || c.is_whitespace())
            .to_string(),
        amounts,
    })
}

/// Reads a date starting at `words[i]`. Returns (full date if it had a
/// year, day, month, number of words used).
fn date_at(words: &[&str], i: usize) -> Option<(Option<String>, u32, u32, usize)> {
    let first = *words.get(i)?;
    // 2026-11-03, 03/11/2026, 03-11-2026, 03.11.2026
    let normalised = first.replace(['.', '-'], "/");
    let parts: Vec<&str> = normalised.split('/').collect();
    if parts.len() == 3 {
        let iso = if parts[0].len() == 4 {
            format!("{}-{}-{}", parts[0], parts[1], parts[2])
        } else {
            let year = if parts[2].len() == 2 {
                format!("20{}", parts[2])
            } else {
                parts[2].to_string()
            };
            format!("{}/{}/{}", parts[0], parts[1], year)
        };
        let ymd = ledger::parse_date(&iso).ok()?;
        let (d, m) = (ymd[8..10].parse().ok()?, ymd[5..7].parse().ok()?);
        return Some((Some(ymd), d, m, 1));
    }
    // 03/11 (no year)
    if parts.len() == 2
        && parts
            .iter()
            .all(|p| p.len() <= 2 && p.parse::<u32>().is_ok())
    {
        let d: u32 = parts[0].parse().ok()?;
        let m: u32 = parts[1].parse().ok()?;
        if (1..=31).contains(&d) && (1..=12).contains(&m) {
            return Some((None, d, m, 1));
        }
        return None;
    }
    // 03 Nov 2026, 03 NOV, 03NOV
    let (day_text, month_text, used) = if first.len() > 3
        && first
            .get(..2)
            .is_some_and(|d| d.chars().all(|c| c.is_ascii_digit()))
        && month_number(&first[2..]).is_some()
    {
        (&first[..2], &first[2..], 1)
    } else {
        (first, *words.get(i + 1)?, 2)
    };
    let d: u32 = day_text.parse().ok()?;
    let m = month_number(month_text)?;
    if !(1..=31).contains(&d) {
        return None;
    }
    if let Some(y) = words.get(i + used).and_then(|w| w.parse::<i32>().ok())
        && (1990..=2100).contains(&y)
    {
        return Some((Some(format!("{y:04}-{m:02}-{d:02}")), d, m, used + 1));
    }
    Some((None, d, m, used))
}

fn month_number(text: &str) -> Option<u32> {
    const NAMES: [&str; 12] = [
        "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
    ];
    let upper = text.to_uppercase();
    let upper = upper.trim_end_matches(',');
    if upper.len() < 3 {
        return None;
    }
    let position = NAMES.iter().position(|n| upper.starts_with(n))?;
    // "NOVEMBER" is fine, "NOVA" is not.
    let full = [
        "JANUARY",
        "FEBRUARY",
        "MARCH",
        "APRIL",
        "MAY",
        "JUNE",
        "JULY",
        "AUGUST",
        "SEPTEMBER",
        "OCTOBER",
        "NOVEMBER",
        "DECEMBER",
    ];
    if upper.len() == 3 || full[position].starts_with(upper) || upper == "SEPT" {
        Some(position as u32 + 1)
    } else {
        None
    }
}

/// Takes amounts off the end of a line: "LAZADA SG 1,064.00 CR" gives
/// ("LAZADA SG", [1064.00 money in]).
fn amounts_at_end(text: &str) -> (String, Vec<Amount>) {
    let mut words: Vec<&str> = text.split_whitespace().collect();
    let mut amounts = Vec::new();
    let mut pending_sign: Option<i64> = None;
    while let Some(last) = words.last() {
        let upper = last.to_uppercase();
        if upper == "CR" || upper == "DR" {
            pending_sign = Some(if upper == "CR" { 1 } else { -1 });
            words.pop();
            continue;
        }
        let Some(mut amount) = parse_amount(last) else {
            break;
        };
        if amount.sign.is_none() && pending_sign.is_some() {
            amount.sign = pending_sign;
            amount.from_crdr = true;
        }
        pending_sign = None;
        amounts.push(amount);
        words.pop();
    }
    amounts.reverse();
    (words.join(" "), amounts)
}

/// "1,064.00", "-7.40", "(12.50)", "500.00CR", "S$12.00". Needs exactly
/// two decimal places, so reference numbers and dates aren't mistaken
/// for money.
fn parse_amount(word: &str) -> Option<Amount> {
    let mut w = word.trim();
    let mut sign = None;
    let mut from_crdr = false;
    // Only ASCII is cut off here, so slicing can't land inside a
    // multi-byte character such as "é" or "–".
    let tail = w.get(w.len().saturating_sub(2)..).unwrap_or("");
    if tail.eq_ignore_ascii_case("CR") || tail.eq_ignore_ascii_case("DR") {
        sign = Some(if tail.eq_ignore_ascii_case("CR") {
            1
        } else {
            -1
        });
        from_crdr = true;
        w = &w[..w.len() - 2];
    }
    if let Some(inner) = w.strip_prefix('(').and_then(|x| x.strip_suffix(')')) {
        sign = Some(-1);
        w = inner;
    }
    if let Some(rest) = w.strip_prefix('-').or_else(|| w.strip_prefix('−')) {
        sign = Some(-1);
        w = rest;
    } else if let Some(rest) = w.strip_prefix('+') {
        sign = Some(1);
        w = rest;
    }
    let w = w.trim_start_matches("S$").trim_start_matches('$');
    let (whole, cents) = w.split_once('.')?;
    if cents.len() != 2 || !cents.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if whole.is_empty() || !whole.chars().all(|c| c.is_ascii_digit() || c == ',') {
        return None;
    }
    // Commas must be thousands separators: 1,064 yes, 10,64 no.
    let groups: Vec<&str> = whole.split(',').collect();
    if groups.len() > 1 && groups[1..].iter().any(|g| g.len() != 3) {
        return None;
    }
    let value: i64 = format!("{}{}", whole.replace(',', ""), cents)
        .parse()
        .ok()?;
    Some(Amount {
        cents: value,
        sign,
        from_crdr,
    })
}

/// Column headings, which can sit between transactions on a new page.
/// A row of column titles, like "Date Description Withdrawal Deposit".
fn is_column_header(line: &str) -> bool {
    let upper = line.to_uppercase();
    let titles = [
        "DATE",
        "DESCRIPTION",
        "DETAILS",
        "WITHDRAWAL",
        "DEPOSIT",
        "BALANCE",
        "AMOUNT",
    ];
    upper.contains("PAGE ") || titles.iter().filter(|w| upper.contains(*w)).count() >= 2
}

fn is_header(line: &str) -> bool {
    let upper = line.to_uppercase();
    [
        "DESCRIPTION",
        "WITHDRAWAL",
        "DEPOSIT",
        "BALANCE",
        "PAGE ",
        "STATEMENT",
        "TRANSACTION DATE",
    ]
    .iter()
    .any(|w| upper.contains(w))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(path: &str) -> Vec<(String, String, i64)> {
        let loaded = load_pdf(Path::new(path), &ledger::default_rules()).unwrap();
        loaded
            .transactions
            .into_iter()
            .map(|t| (t.ymd, t.description, t.cents))
            .collect()
    }

    #[test]
    fn account_statement_uses_the_balance() {
        let t = load("tests/fixtures/account.pdf");
        assert_eq!(t.len(), 6, "{t:?}");
        assert_eq!(
            t[0],
            (
                "2026-11-01".into(),
                "SALARY ACME PTE LTD GIRO".into(),
                280000
            )
        );
        assert_eq!(t[1].2, -5210);
        assert_eq!(t[5].1, "PAYNOW FROM AISHA Ref 123456");
        assert_eq!(t[5].2, 4000);
    }

    #[test]
    fn card_statement_with_two_dates_and_cr() {
        let t = load("tests/fixtures/card.pdf");
        assert_eq!(t.len(), 4, "{t:?}");
        assert_eq!(
            t[0],
            ("2026-11-29".into(), "NETFLIX.COM SINGAPORE".into(), -1798)
        );
        assert_eq!(t[2].2, 50000); // the payment, marked CR
        assert_eq!(t[3].2, -106400);
    }

    #[test]
    fn signed_amounts_with_full_dates() {
        let t = load("tests/fixtures/signed.pdf");
        assert_eq!(t.len(), 3, "{t:?}");
        assert_eq!(
            t[0],
            ("2026-11-03".into(), "STARBUCKS RAFFLES".into(), -740)
        );
        assert_eq!(t[2].2, 42);
    }

    #[test]
    fn year_rolls_back_for_december_on_a_january_statement() {
        let text = "Statement Date 05 Jan 2027\n28 DEC 28 DEC SHOPEE SINGAPORE 39.90\n02 JAN 02 JAN GRAB *RIDE 12.00\n";
        let t = load_pdf_text(text, &ledger::default_rules()).transactions;
        assert_eq!(t[0].ymd, "2026-12-28");
        assert_eq!(t[1].ymd, "2027-01-02");
    }

    #[test]
    fn card_brackets_mean_money_back() {
        let text = "CREDIT CARD STATEMENT\nStatement Date 05 Dec 2026\n03 NOV COLD STORAGE 31.75\n10 NOV PAYMENT RECEIVED (500.00)\n";
        let t = load_pdf_text(text, &ledger::default_rules()).transactions;
        assert_eq!(t[0].cents, -3175);
        assert_eq!(t[1].cents, 50000);
    }

    #[test]
    fn amounts() {
        assert_eq!(parse_amount("1,064.00").unwrap().cents, 106400);
        assert_eq!(parse_amount("500.00CR").unwrap().sign, Some(1));
        assert_eq!(parse_amount("(12.50)").unwrap().sign, Some(-1));
        assert!(parse_amount("2026").is_none());
        assert!(parse_amount("10,64.00").is_none());
        assert!(parse_amount("123456").is_none());
    }

    #[test]
    fn transactions_split_over_several_lines() {
        // Account statement where each column comes out on its own line.
        let text = "Statement of Account\nDetails of Your Account for the period 01 Nov 2026 to 30 Nov 2026\n\
            Date Description Withdrawal (-) Deposit (+) Balance\n\
            01 Nov\nBalance Brought Forward\n2,000.00\n\
            03 Nov\nNETS QR PAYMENT\nKOPITIAM BISHAN\n6.50\n1,993.50\n\
            05 Nov\nFUNDS TRANSFER\nSALARY ACME PTE LTD\n2,500.00\n4,493.50\n\
            07 Nov\nCASH DEPOSIT\n100.00\n4,593.50\n\
            Balance Carried Forward 4,593.50\n";
        let loaded = load_pdf_text(text, &ledger::default_rules());
        let t = &loaded.transactions;
        assert_eq!(t.len(), 3, "{t:?}");
        assert_eq!(t[0].cents, -650);
        assert!(
            t[0].description.contains("KOPITIAM"),
            "{}",
            t[0].description
        );
        assert_eq!(t[1].cents, 250000);
        assert_eq!(t[2].cents, 10000);
        assert_eq!(t[2].ymd, "2026-11-07");
    }

    #[test]
    fn card_with_dates_on_their_own_lines() {
        let text = "Credit Card Statement\nStatement Date 15 Nov 2026\n\
            Date Description Amount\n\
            02 NOV\n03 NOV\nGRAB* RIDE SINGAPORE\n14.20\n\
            05 NOV\nPAYMENT - THANK YOU\n300.00 CR\n";
        let loaded = load_pdf_text(text, &ledger::default_rules());
        let t = &loaded.transactions;
        assert_eq!(t.len(), 2, "{t:?}");
        assert_eq!(t[0].cents, -1420);
        assert_eq!(t[0].ymd, "2026-11-02");
        assert_eq!(t[1].cents, 30000);
    }

    #[test]
    fn run_together_text_like_dbs() {
        // Made-up numbers in the shape DBS statements come out in.
        let text = "Transaction Details\nas at 30 Nov 2026\n\
            My Account (Savings)Account No. 000-000000-0DateDescriptionWithdrawal (-)Deposit (+)BalanceCURRENCY: SINGAPORE DOLLARBalance Brought ForwardSGD 100.00  \n\
            02/11/2026Debit Card TransactionKOPI SHOP SINGAPORE SGP   29OCT1111-2222-3333-44443.50 96.50  02/11/2026Debit Card TransactionBUS/MRT 123456789      SI SGP 27OCT1111-2222-3333-44441.94 94.56  03/11/2026Advice FAST Payment / ReceiptINCOMING PAYNOW REF 1234567FROM: A FRIENDPAYNOW TRANSFEROTHER20.00 114.56  \n\
            Balance Carried ForwardSGD 114.56  Transaction Details as of 30 Nov 2026\nPage 2 of 3\n\
            Balance Brought ForwardSGD 114.56  \n\
            11/11/2026GIRO SalaryACME PTE. LTD.OCTOBER 2026 SALARY10103209AP2212261261,145.00 1,259.56  12/11/2026Debit Card TransactionPOLAR PUFFS &amp; CAKES -  SI SGP 10NOV1111-2222-3333-444432.31 1,227.25  \n\
            Total Balance Carried Forward in SGD:37.75 1,165.00 1,227.25  \n";
        let loaded = load_pdf_text(text, &ledger::default_rules());
        let t = &loaded.transactions;
        assert_eq!(t.len(), 5, "{t:?}");
        assert_eq!(t[0].cents, -350);
        assert_eq!(t[0].description, "KOPI SHOP SINGAPORE SGP");
        assert_eq!(t[1].cents, -194);
        assert_eq!(t[1].description, "BUS/MRT 123456789 SI SGP");
        assert_eq!(t[2].cents, 2000);
        assert_eq!(t[3].cents, 114500);
        assert!(
            t[3].description.starts_with("GIRO Salary ACME"),
            "{}",
            t[3].description
        );
        assert!(
            !t[3].description.ends_with("1,145.00"),
            "{}",
            t[3].description
        );
        assert_eq!(t[4].cents, -3231);
        assert_eq!(t[4].description, "POLAR PUFFS & CAKES - SI SGP");
        assert_eq!(t[4].ymd, "2026-11-12");
    }

    #[test]
    fn paynow_names_are_tidied() {
        assert_eq!(
            tidy_description("PAYNOW TRANSFER 1234567TO: CORNER SHOP 123OTHER"),
            "PayNow to CORNER SHOP 123"
        );
        assert_eq!(
            tidy_description("INCOMING PAYNOW REF 7654321FROM: A FRIENDPAYNOW TRANSFEROTHER"),
            "PayNow from A FRIEND"
        );
        assert_eq!(
            tidy_description("Point-of-Sale Transaction00001111,MR BEANNETS CONTACTLESS"),
            "00001111,MR BEANNETS CONTACTLESS"
        );
        assert_eq!(
            tidy_description("TRUS:0000000000:I-BANKTRANSFER123456OTHER"),
            "Transfer between accounts (digibank)"
        );
    }
}

#[cfg(test)]
mod locked_tests {
    use super::*;

    #[test]
    fn locked_pdf_says_how_to_unlock() {
        let result = load_pdf(
            Path::new("tests/fixtures/locked.pdf"),
            &ledger::default_rules(),
        );
        let message = result.err().expect("should fail");
        assert!(message.contains("password"), "{message}");
    }
}

#[cfg(test)]
mod fuzz {
    use super::*;
    #[test]
    fn odd_text_never_panics() {
        let pieces = [
            "03 Nov",
            "03/11/2026",
            "03NOV",
            "–",
            "S$",
            "€",
            "é",
            " ",
            "  ",
            "1,234.56",
            "12.50",
            "CR",
            "DR",
            "(",
            ")",
            "-",
            "\n",
            "Balance B/F",
            "01 Dec 2026",
            "31",
            "/",
            "NOV",
            "é1.0",
            "0",
            ".",
            ",",
            "ﬁ",
            "\u{a0}",
            "\t",
            "2026-11-03",
            "(",
            ")",
            "ÉCR",
            "é)",
            "(é",
            "日本",
            "03日",
            "1é",
            "CR(",
            "\u{301}",
            "Ⅻ",
            "İ",
        ];
        let rules = crate::ledger::default_rules();
        let mut seed: u64 = 12345;
        for _ in 0..300_000 {
            let mut text = String::new();
            let n = (seed % 25) as usize;
            for _ in 0..n {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                text.push_str(pieces[(seed >> 33) as usize % pieces.len()]);
            }
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let r = std::panic::catch_unwind(|| load_pdf_text(&text, &rules));
            assert!(r.is_ok(), "panicked on {text:?}");
        }
    }
}
