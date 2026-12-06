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

pub fn load_pdf(path: &Path, rules: &[Rule]) -> Result<Loaded, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let text = match pdf_extract::extract_text_from_mem(&bytes) {
        Ok(text) => text,
        Err(e) => {
            let message = e.to_string().to_lowercase();
            if message.contains("encrypt") || message.contains("password") {
                return Err(LOCKED.to_string());
            }
            return Err(format!("couldn't read this PDF ({e})"));
        }
    };
    if text.trim().is_empty() {
        return Err(
            "this PDF has no text in it (it may be a scanned image). Download the e-statement from internet banking instead."
                .to_string(),
        );
    }
    let loaded = load_pdf_text(&text, rules);
    if loaded.transactions.is_empty() {
        return Err("no transactions found in this PDF. If it's a statement, please tell Claude which bank it's from.".to_string());
    }
    Ok(loaded)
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
                && let Some(last) = transactions.last_mut() {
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
                && let Some(old) = balance {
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
                    && best.as_ref().is_none_or(|b| &ymd > b) {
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
        && first[..2].chars().all(|c| c.is_ascii_digit())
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
        && (1990..=2100).contains(&y) {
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
    let upper = w.to_uppercase();
    if upper.ends_with("CR") || upper.ends_with("DR") {
        sign = Some(if upper.ends_with("CR") { 1 } else { -1 });
        from_crdr = true;
        w = &w[..w.len() - 2];
    }
    if w.starts_with('(') && w.ends_with(')') {
        sign = Some(-1);
        w = &w[1..w.len() - 1];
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
}

#[cfg(test)]
mod locked_tests {
    use super::*;

    #[test]
    fn locked_pdf_says_how_to_unlock() {
        let result = load_pdf(Path::new("tests/fixtures/locked.pdf"), &ledger::default_rules());
        let message = result.err().expect("should fail");
        assert!(message.contains("password"), "{message}");
    }
}
