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

/// Short, numbered facts about `month`, ready to show on screen or to give
/// to the AI. Amounts are already formatted, so the AI never has to add up.
pub fn facts(
    transactions: &[Transaction],
    month: &str,
    budgets: &BTreeMap<String, i64>,
) -> Vec<String> {
    let mut out = Vec::new();
    let label = ledger::month_label(month);
    let this: Vec<&Transaction> = transactions.iter().filter(|t| t.month == month).collect();
    if this.is_empty() {
        out.push(format!("There are no transactions in {label}."));
        return out;
    }

    // Money in, out and left over.
    let money_in: i64 = this.iter().filter(|t| t.cents > 0).map(|t| t.cents).sum();
    let by_category = spending_by_category(transactions, month);
    let spent: i64 = by_category.values().sum();
    out.push(format!(
        "In {label}, money in was {} and spending was {}, leaving {}.",
        ledger::money(money_in),
        ledger::money(spent),
        ledger::money(money_in - spent)
    ));
    if money_in > 0 {
        let rate = (money_in - spent) as f64 / money_in as f64 * 100.0;
        out.push(format!("That is a savings rate of {rate:.0}% of money in."));
    }

    // Biggest categories.
    let mut ranked: Vec<(&String, &i64)> = by_category.iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(a.1));
    let top: Vec<String> = ranked
        .iter()
        .take(3)
        .map(|(c, cents)| {
            let share = **cents as f64 / spent.max(1) as f64 * 100.0;
            format!("{c} {} ({share:.0}%)", ledger::money(**cents))
        })
        .collect();
    if !top.is_empty() {
        out.push(format!("Biggest spending categories: {}.", top.join(", ")));
    }

    // Compared with the month before.
    if let Some(prev) = previous_month(transactions, month) {
        let prev_label = ledger::month_label(&prev);
        let before = spending_by_category(transactions, &prev);
        let prev_spent: i64 = before.values().sum();
        let change = percent_change(spent, prev_spent);
        let direction = if spent >= prev_spent { "up" } else { "down" };
        out.push(format!(
            "Total spending is {direction} {}% on {prev_label} ({} then).",
            change.abs(),
            ledger::money(prev_spent)
        ));

        let mut categories: Vec<&String> = by_category.keys().chain(before.keys()).collect();
        categories.sort();
        categories.dedup();
        for c in categories {
            let now = by_category.get(c).copied().unwrap_or(0);
            let then = before.get(c).copied().unwrap_or(0);
            // Only mention changes that are big in both dollars and percent.
            if (now - then).abs() < 2000 {
                continue;
            }
            if then == 0 {
                out.push(format!(
                    "{c}: {} this month, nothing in {prev_label}.",
                    ledger::money(now)
                ));
            } else if now == 0 {
                out.push(format!(
                    "{c}: nothing this month, {} in {prev_label}.",
                    ledger::money(then)
                ));
            } else if percent_change(now, then).abs() >= 25 {
                let word = if now > then { "up" } else { "down" };
                out.push(format!(
                    "{c} is {word} {}%: {} this month, {} in {prev_label}.",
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
                "Over budget on {category}: spent {} of {} ({} over).",
                ledger::money(used),
                ledger::money(*budget),
                ledger::money(used - budget)
            ));
        } else if pct >= 85.0 {
            out.push(format!(
                "Close to the {category} budget: {} of {} used ({pct:.0}%).",
                ledger::money(used),
                ledger::money(*budget)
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
                "{} {} on {}",
                t.description,
                ledger::money(-t.cents),
                ledger::short_date(&t.ymd, false)
            )
        })
        .collect();
    if !biggest.is_empty() {
        out.push(format!("Biggest single payments: {}.", biggest.join("; ")));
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
            "Paid {name} {count} times this month, {} in total.",
            ledger::money(*cents)
        ));
    }

    // Repeating charges.
    let subs = ledger::find_subscriptions(transactions, 2);
    if !subs.is_empty() {
        let monthly: i64 = subs.iter().map(|s| -s.typical_cents).sum();
        let names: Vec<&str> = subs.iter().map(|s| s.example.as_str()).collect();
        out.push(format!(
            "Repeating monthly charges add up to about {} a month ({} a year): {}.",
            ledger::money(monthly),
            ledger::money(monthly * 12),
            names.join(", ")
        ));
    }

    let unknown = this.iter().filter(|t| t.category == UNCATEGORISED).count();
    if unknown > 0 {
        out.push(format!(
            "{unknown} transaction(s) this month have no category yet."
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
        assert!(all.contains("money in was $2,840.00"), "{all}");
        assert!(
            all.contains("compared") || all.contains("on Oct 2026"),
            "{all}"
        );
        assert!(all.contains("Over budget on Transport"), "{all}");
        assert!(
            all.contains("SINGTEL MOBILE") || all.contains("Repeating"),
            "{all}"
        );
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
