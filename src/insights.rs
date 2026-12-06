// insights.rs: works out plain facts about spending.
//
// All the maths happens here, in Rust. The AI model is only given these
// finished sentences to explain, because small language models are bad at
// arithmetic and would happily invent totals.

use std::collections::{BTreeMap, HashMap};

use crate::ledger::{self, Transaction, UNCATEGORISED};

/// Spending (money out, excluding the Income category) per category in one
/// month, as positive cents.
pub fn spending_by_category(transactions: &[Transaction], month: &str) -> BTreeMap<String, i64> {
    let mut totals = BTreeMap::new();
    for t in transactions {
        if t.month == month && t.cents < 0 && t.category != "Income" {
            *totals.entry(t.category.clone()).or_insert(0) += -t.cents;
        }
    }
    totals
}

/// The month before `month` that has data, if any.
fn previous_month(transactions: &[Transaction], month: &str) -> Option<String> {
    transactions
        .iter()
        .map(|t| t.month.clone())
        .filter(|m| m.as_str() < month)
        .max()
}

fn percent_change(now: i64, before: i64) -> i64 {
    if before == 0 {
        return 0;
    }
    ((now - before) as f64 / before as f64 * 100.0).round() as i64
}

/// "2026-10" -> "October".
fn month_word(month: &str) -> String {
    const NAMES: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let m: usize = month.get(5..7).and_then(|m| m.parse().ok()).unwrap_or(1);
    NAMES[m.clamp(1, 12) - 1].to_string()
}

/// "a", "a and b", "a, b and c".
fn and_list(items: &[String]) -> String {
    match items.len() {
        0 => String::new(),
        1 => items[0].clone(),
        n => format!("{} and {}", items[..n - 1].join(", "), items[n - 1]),
    }
}

/// Short, numbered facts about `month`, ready to show on screen or to give
/// to the AI. Amounts are already formatted, so the AI never has to add up.
pub fn facts(
    transactions: &[Transaction],
    month: &str,
    budgets: &BTreeMap<String, i64>,
) -> Vec<String> {
    let mut out = Vec::new();
    let label = month_word(month);
    let this: Vec<&Transaction> = transactions.iter().filter(|t| t.month == month).collect();
    if this.is_empty() {
        out.push(format!("Nothing in {label} yet."));
        return out;
    }

    // Money in, out and left over.
    let money_in: i64 = this.iter().filter(|t| t.cents > 0).map(|t| t.cents).sum();
    let by_category = spending_by_category(transactions, month);
    let spent: i64 = by_category.values().sum();
    out.push(format!(
        "{} came in and {} went out, so you kept {}.",
        ledger::money(money_in),
        ledger::money(spent),
        ledger::money(money_in - spent)
    ));
    if money_in > 0 {
        let rate = (money_in - spent) as f64 / money_in as f64 * 100.0;
        out.push(format!("You kept {rate:.0}% of what came in."));
    }

    // Biggest categories.
    let mut ranked: Vec<(&String, &i64)> = by_category.iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(a.1));
    let top: Vec<String> = ranked
        .iter()
        .take(3)
        .map(|(c, cents)| {
            let share = **cents as f64 / spent.max(1) as f64 * 100.0;
            format!("{c} ({}, {share:.0}%)", ledger::money(**cents))
        })
        .collect();
    if !top.is_empty() {
        out.push(format!("Most of it went on {}.", and_list(&top)));
    }

    // Compared with the month before.
    if let Some(prev) = previous_month(transactions, month) {
        let prev_label = month_word(&prev);
        let before = spending_by_category(transactions, &prev);
        let prev_spent: i64 = before.values().sum();
        let change = percent_change(spent, prev_spent);
        let direction = if spent >= prev_spent { "more" } else { "less" };
        out.push(format!(
            "You spent {}% {direction} than in {prev_label} ({} then).",
            change.abs(),
            ledger::money(prev_spent)
        ));

        let mut categories: Vec<&String> = by_category.keys().chain(before.keys()).collect();
        categories.sort();
        categories.dedup();
        for c in categories {
            if c == UNCATEGORISED {
                continue;
            }
            let now = by_category.get(c).copied().unwrap_or(0);
            let then = before.get(c).copied().unwrap_or(0);
            // Only mention changes that are big in both dollars and percent.
            if (now - then).abs() < 2000 {
                continue;
            }
            if then == 0 {
                out.push(format!(
                    "{c} is new this month: {}, against nothing in {prev_label}.",
                    ledger::money(now)
                ));
            } else if now == 0 {
                out.push(format!(
                    "Nothing on {c} this month, against {} in {prev_label}.",
                    ledger::money(then)
                ));
            } else if percent_change(now, then).abs() >= 25 {
                let word = if now > then { "jumped" } else { "fell" };
                out.push(format!(
                    "{c} {word} {}%: {} this month, against {} in {prev_label}.",
                    percent_change(now, then).abs(),
                    ledger::money(now),
                    ledger::money(then)
                ));
            }
        }
    }

    // Budgets.
    for (category, budget) in budgets {
        let used = by_category.get(category).copied().unwrap_or(0);
        if *budget <= 0 {
            continue;
        }
        let pct = used as f64 / *budget as f64 * 100.0;
        if used > *budget {
            out.push(format!(
                "You went {} over on {category} ({} of {}).",
                ledger::money(used - budget),
                ledger::money(used),
                ledger::money(*budget)
            ));
        } else if pct >= 85.0 {
            out.push(format!(
                "{category} is at {pct:.0}% of its budget, with {} left.",
                ledger::money(budget - used)
            ));
        }
    }

    // Biggest single purchases.
    let mut purchases: Vec<&&Transaction> = this
        .iter()
        .filter(|t| t.cents < 0 && t.category != "Income")
        .collect();
    purchases.sort_by_key(|t| t.cents);
    let biggest: Vec<String> = purchases
        .iter()
        .take(3)
        .map(|t| {
            format!(
                "{} {} ({})",
                ledger::tidy_name(&t.description),
                ledger::money(-t.cents),
                ledger::short_date(&t.ymd, false).trim_start_matches('0')
            )
        })
        .collect();
    if !biggest.is_empty() {
        out.push(format!("Biggest payments: {}.", and_list(&biggest)));
    }

    // Where the money goes most often.
    // Grouped by merchant, but named by how the bank wrote it.
    let mut by_merchant: HashMap<String, (usize, i64, String)> = HashMap::new();
    for t in this
        .iter()
        .filter(|t| t.cents < 0 && t.category != "Income")
    {
        let entry = by_merchant
            .entry(ledger::merchant(&t.description))
            .or_insert((0, 0, t.description.clone()));
        entry.0 += 1;
        entry.1 += -t.cents;
    }
    let mut frequent: Vec<(String, (usize, i64))> = by_merchant
        .into_values()
        .filter(|(count, cents, _)| *count >= 2 && *cents >= 2000)
        .map(|(count, cents, name)| (name, (count, cents)))
        .collect();
    frequent.sort_by(|a, b| b.1.1.cmp(&a.1.1).then(a.0.cmp(&b.0)));
    for (name, (count, cents)) in frequent.iter().take(3) {
        out.push(format!(
            "You paid {} {count} times, {} in all.",
            ledger::tidy_name(name),
            ledger::money(*cents)
        ));
    }

    // Repeating charges.
    let subs = ledger::find_subscriptions(transactions, 2);
    if !subs.is_empty() {
        let monthly: i64 = subs.iter().map(|s| -s.typical_cents).sum();
        let names: Vec<String> = subs.iter().map(|s| ledger::tidy_name(&s.example)).collect();
        let verb = if names.len() == 1 { "comes" } else { "come" };
        out.push(format!(
            "{} {verb} back every month: about {} a month, or {} a year.",
            and_list(&names),
            ledger::money(monthly),
            ledger::money(monthly * 12)
        ));
    }

    let unknown = this.iter().filter(|t| t.category == UNCATEGORISED).count();
    if unknown > 0 {
        out.push(format!(
            "{unknown} transaction{} still need{} a category.",
            if unknown == 1 { "" } else { "s" },
            if unknown == 1 { "s" } else { "" }
        ));
    }

    out
}

/// A small table of spending per category for the last few months, so the
/// AI can answer questions about months other than the chosen one.
pub fn history_table(transactions: &[Transaction], months: usize) -> String {
    let mut all: Vec<String> = transactions.iter().map(|t| t.month.clone()).collect();
    all.sort();
    all.dedup();
    let start = all.len().saturating_sub(months);
    let mut lines = Vec::new();
    for month in &all[start..] {
        let totals = spending_by_category(transactions, month);
        let parts: Vec<String> = totals
            .iter()
            .map(|(c, cents)| format!("{c} {}", ledger::money(*cents)))
            .collect();
        lines.push(format!(
            "{}: {}",
            ledger::month_label(month),
            parts.join(", ")
        ));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ledger;

    fn sample() -> Vec<Transaction> {
        let text = include_str!("../assets/sample_statement.csv");
        ledger::load_statement_text(text, &ledger::default_rules())
            .unwrap()
            .transactions
    }

    #[test]
    fn facts_cover_the_basics() {
        let mut budgets = BTreeMap::new();
        budgets.insert("Transport".to_string(), 3000);
        let facts = facts(&sample(), "2026-11", &budgets);
        let all = facts.join("\n");
        assert!(all.contains("$2,840.00 came in"), "{all}");
        assert!(all.contains("than in October"), "{all}");
        assert!(all.contains("over on Transport"), "{all}");
        assert!(all.contains("every month"), "{all}");
    }

    #[test]
    fn facts_for_empty_month() {
        let facts = facts(&sample(), "2025-01", &BTreeMap::new());
        assert_eq!(facts.len(), 1);
    }

    #[test]
    fn history_has_one_line_per_month() {
        let table = history_table(&sample(), 6);
        assert_eq!(table.lines().count(), 2);
    }
}
