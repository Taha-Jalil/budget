// Budget: a desktop budgeting app.
//
// Open (or drag in) bank statement CSVs. Each transaction is sorted into a
// category by keyword rules, then the app shows monthly totals, budgets,
// trends and repeating charges. Everything is remembered between runs.
//
// Run with: cargo run --release

// Hide the black console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ai;
mod insights;
mod ledger;

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};

use eframe::egui;
use egui::{Align, Color32, Layout, RichText};
use serde::{Deserialize, Serialize};

use ledger::{Rule, Transaction, UNCATEGORISED};

const SAMPLE: &str = include_str!("../assets/sample_statement.csv");
const ALL_MONTHS: &str = "All months";
const ALL_SPENDING: &str = "All spending";

const GREEN: Color32 = Color32::from_rgb(46, 160, 67);
const RED: Color32 = Color32::from_rgb(214, 69, 65);
const AMBER: Color32 = Color32::from_rgb(230, 162, 40);

const PALETTE: [Color32; 8] = [
    Color32::from_rgb(66, 133, 244),
    Color32::from_rgb(234, 134, 46),
    Color32::from_rgb(52, 168, 83),
    Color32::from_rgb(171, 71, 188),
    Color32::from_rgb(0, 172, 193),
    Color32::from_rgb(240, 98, 146),
    Color32::from_rgb(158, 157, 36),
    Color32::from_rgb(121, 85, 72),
];

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
enum Tab {
    Overview,
    Transactions,
    Trends,
    Subscriptions,
    Insights,
}

#[derive(Clone, Copy, PartialEq)]
enum SortBy {
    Date,
    Description,
    Category,
    Amount,
}

/// Everything that is saved between runs.
#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    rules: Vec<Rule>,
    budgets: BTreeMap<String, i64>, // category -> monthly budget in cents
    overrides: HashMap<String, String>, // transaction key -> category
    transactions: Vec<Transaction>,
    sources: Vec<String>,
    dark: bool,
    zoom: f32,
    tab: Tab,
    // Model files picked by hand. Empty means the downloaded ones.
    custom_model: String,
    custom_tokenizer: String,
}

impl Default for Saved {
    fn default() -> Self {
        Saved {
            rules: ledger::default_rules(),
            budgets: BTreeMap::new(),
            overrides: HashMap::new(),
            transactions: Vec::new(),
            sources: Vec::new(),
            dark: true,
            zoom: 1.0,
            tab: Tab::Overview,
            custom_model: String::new(),
            custom_tokenizer: String::new(),
        }
    }
}

struct BudgetApp {
    saved: Saved,
    // Not saved: per-session view state.
    status: String,
    warnings: Vec<String>,
    month: String,
    search: String,
    only_uncategorised: bool,
    sort_by: SortBy,
    sort_ascending: bool,
    new_keyword: String,
    new_category: String,
    trend_category: String,
    budget_category: String,
    budget_amount: f64,
    // The local AI.
    ai_engine: Arc<Mutex<Option<ai::Engine>>>,
    ai_events: Option<Receiver<ai::Event>>,
    ai_stop: Arc<AtomicBool>,
    ai_status: String,
    ai_answer: String,
    ai_question: String,
    download: Option<Arc<Mutex<ai::Download>>>,
    download_cancel: Arc<AtomicBool>,
}

impl BudgetApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let saved: Saved = match cc.storage {
            Some(storage) => eframe::get_value(storage, eframe::APP_KEY).unwrap_or_default(),
            None => Saved::default(),
        };
        let first_run = saved.transactions.is_empty() && saved.sources.is_empty();

        let mut app = BudgetApp {
            saved,
            status: String::new(),
            warnings: Vec::new(),
            month: ALL_MONTHS.to_string(),
            search: String::new(),
            only_uncategorised: false,
            sort_by: SortBy::Date,
            sort_ascending: true,
            new_keyword: String::new(),
            new_category: String::new(),
            trend_category: ALL_SPENDING.to_string(),
            budget_category: String::new(),
            budget_amount: 0.0,
            ai_engine: Arc::new(Mutex::new(None)),
            ai_events: None,
            ai_stop: Arc::new(AtomicBool::new(false)),
            ai_status: String::new(),
            ai_answer: String::new(),
            ai_question: String::new(),
            download: None,
            download_cancel: Arc::new(AtomicBool::new(false)),
        };
        app.apply_look(&cc.egui_ctx);
        if first_run {
            app.load_sample();
        } else {
            app.recategorise();
            app.show_latest_month();
            app.status = format!(
                "Welcome back: {} transactions",
                app.saved.transactions.len()
            );
        }
        app
    }

    fn apply_look(&self, ctx: &egui::Context) {
        if self.saved.dark {
            ctx.set_theme(egui::Theme::Dark);
        } else {
            ctx.set_theme(egui::Theme::Light);
        }
        ctx.set_zoom_factor(self.saved.zoom);
    }

    // ---------- loading ----------

    fn load_sample(&mut self) {
        self.saved.transactions.clear();
        self.saved.sources.clear();
        match ledger::load_statement_text(SAMPLE, &self.saved.rules) {
            Ok(loaded) => self.add_loaded(loaded, "Sample data (made up)".to_string()),
            Err(e) => self.status = format!("Couldn't load sample: {e}"),
        }
        if self.saved.budgets.is_empty() {
            let examples = [
                ("Food", 15000),
                ("Groceries", 12000),
                ("Transport", 6000),
                ("Shopping", 8000),
            ];
            for (category, cents) in examples {
                self.saved.budgets.insert(category.to_string(), cents);
            }
        }
    }

    fn add_loaded(&mut self, loaded: ledger::Loaded, name: String) {
        let skipped_lines = loaded.warnings.len();
        self.warnings.extend(loaded.warnings);
        let (added, duplicates) = ledger::merge(&mut self.saved.transactions, loaded.transactions);
        if !self.saved.sources.contains(&name) {
            self.saved.sources.push(name.clone());
        }
        self.recategorise();
        self.show_latest_month();

        let mut parts = vec![format!("Added {added} transactions")];
        if duplicates > 0 {
            parts.push(format!("{duplicates} already loaded"));
        }
        if skipped_lines > 0 {
            parts.push(format!("{skipped_lines} unreadable line(s)"));
        }
        self.status = parts.join(", ");
    }

    fn load_path(&mut self, path: &Path) {
        match ledger::load_statement(path, &self.saved.rules) {
            Ok(loaded) => self.add_loaded(loaded, file_name(path)),
            Err(e) => self.status = format!("Couldn't open {}: {e}", file_name(path)),
        }
    }

    fn open_statements(&mut self) {
        let picked = rfd::FileDialog::new()
            .set_title("Open bank statements (CSV)")
            .add_filter("CSV", &["csv"])
            .pick_files();
        if let Some(paths) = picked {
            for path in paths {
                self.load_path(&path);
            }
        }
    }

    fn clear_data(&mut self) {
        self.saved.transactions.clear();
        self.saved.sources.clear();
        self.warnings.clear();
        self.month = ALL_MONTHS.to_string();
        self.status = "Cleared all transactions (rules and budgets kept)".to_string();
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        for file in dropped {
            let path = file.path().to_path_buf();
            let is_csv = path
                .extension()
                .map(|e| e.to_string_lossy().eq_ignore_ascii_case("csv"))
                .unwrap_or(false);
            if is_csv {
                self.load_path(&path);
            } else {
                self.status = format!("{} isn't a CSV file", file_name(&path));
            }
        }
    }

    // ---------- rules ----------

    fn open_rules(&mut self) {
        let picked = rfd::FileDialog::new()
            .set_title("Load rules (CSV: Keyword,Category)")
            .add_filter("CSV", &["csv"])
            .pick_file();
        let Some(path) = picked else { return };
        match ledger::load_rules(&path) {
            Ok(rules) => {
                self.status = format!("Loaded {} rules from {}", rules.len(), file_name(&path));
                self.saved.rules = rules;
                self.recategorise();
            }
            Err(e) => self.status = format!("Couldn't load rules: {e}"),
        }
    }

    fn save_rules(&mut self) {
        let picked = rfd::FileDialog::new()
            .set_title("Export rules")
            .add_filter("CSV", &["csv"])
            .set_file_name("rules.csv")
            .save_file();
        let Some(path) = picked else { return };
        match ledger::save_rules(&path, &self.saved.rules) {
            Ok(()) => self.status = format!("Exported {} rules", self.saved.rules.len()),
            Err(e) => self.status = format!("Couldn't save rules: {e}"),
        }
    }

    fn recategorise(&mut self) {
        for t in &mut self.saved.transactions {
            t.category = match self.saved.overrides.get(&t.key()) {
                Some(c) => c.clone(),
                None => ledger::categorise(&t.description, &self.saved.rules),
            };
        }
    }

    fn add_rule(&mut self) {
        let keyword = self.new_keyword.trim().to_string();
        let category = self.new_category.trim().to_string();
        if keyword.is_empty() || category.is_empty() {
            self.status = "Type both a keyword and a category".to_string();
            return;
        }
        self.saved.rules.insert(0, Rule { keyword, category });
        self.new_keyword.clear();
        self.recategorise();
    }

    // ---------- queries ----------

    fn months(&self) -> Vec<String> {
        let mut months: Vec<String> = Vec::new();
        for t in &self.saved.transactions {
            if !months.contains(&t.month) {
                months.push(t.month.clone());
            }
        }
        months.sort();
        months
    }

    fn show_latest_month(&mut self) {
        self.month = match self.months().last() {
            Some(m) => m.clone(),
            None => ALL_MONTHS.to_string(),
        };
    }

    fn in_month(&self, t: &Transaction) -> bool {
        self.month == ALL_MONTHS || t.month == self.month
    }

    fn category_names(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for rule in &self.saved.rules {
            if !names.contains(&rule.category) {
                names.push(rule.category.clone());
            }
        }
        for t in &self.saved.transactions {
            if t.category != UNCATEGORISED && !names.contains(&t.category) {
                names.push(t.category.clone());
            }
        }
        names.sort();
        names
    }

    /// Money out per category in the chosen month, as positive cents.
    fn spending_by_category(&self) -> BTreeMap<String, i64> {
        let mut by_category: BTreeMap<String, i64> = BTreeMap::new();
        for t in &self.saved.transactions {
            if self.in_month(t) && t.cents < 0 && t.category != "Income" {
                *by_category.entry(t.category.clone()).or_insert(0) += -t.cents;
            }
        }
        by_category
    }

    fn export_report(&mut self) {
        let picked = rfd::FileDialog::new()
            .set_title("Export report")
            .add_filter("CSV", &["csv"])
            .set_file_name(format!(
                "budget-report-{}.csv",
                self.month.replace(' ', "-")
            ))
            .save_file();
        let Some(path) = picked else { return };

        let result = (|| -> Result<(), Box<dyn std::error::Error>> {
            let mut w = csv::Writer::from_path(&path)?;
            w.write_record([
                "Section",
                "Month",
                "Date",
                "Description",
                "Category",
                "Amount",
                "Budget",
                "Left",
            ])?;
            let spending = self.spending_by_category();
            for (category, spent) in &spending {
                let budget = self.saved.budgets.get(category).copied();
                w.write_record([
                    "Summary",
                    self.month.as_str(),
                    "",
                    "",
                    category,
                    &ledger::dollars(-spent),
                    &budget.map(ledger::dollars).unwrap_or_default(),
                    &budget
                        .map(|b| ledger::dollars(b - spent))
                        .unwrap_or_default(),
                ])?;
            }
            for t in &self.saved.transactions {
                if self.in_month(t) {
                    w.write_record([
                        "Transaction",
                        t.month.as_str(),
                        &t.ymd,
                        &t.description,
                        &t.category,
                        &ledger::dollars(t.cents),
                        "",
                        "",
                    ])?;
                }
            }
            w.flush()?;
            Ok(())
        })();

        self.status = match result {
            Ok(()) => format!("Exported report to {}", file_name(&path)),
            Err(e) => format!("Couldn't export: {e}"),
        };
    }

    // ---------- drawing: frame ----------

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.heading("Budget");
            ui.separator();
            if ui
                .button("Open statements…")
                .on_hover_text("Or drag CSV files onto the window")
                .clicked()
            {
                self.open_statements();
            }
            if ui.button("Export report…").clicked() {
                self.export_report();
            }
            ui.menu_button("More", |ui| {
                if ui.button("Load sample data").clicked() {
                    self.load_sample();
                    ui.close();
                }
                if ui.button("Clear all transactions").clicked() {
                    self.clear_data();
                    ui.close();
                }
            });

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if self.saved.dark {
                    "☀ Light"
                } else {
                    "🌙 Dark"
                };
                if ui.button(label).clicked() {
                    self.saved.dark = !self.saved.dark;
                    self.apply_look(ui.ctx());
                }
                if ui.button("A+").on_hover_text("Bigger text").clicked() {
                    self.saved.zoom = (self.saved.zoom + 0.1).min(2.0);
                    self.apply_look(ui.ctx());
                }
                if ui.button("A−").on_hover_text("Smaller text").clicked() {
                    self.saved.zoom = (self.saved.zoom - 0.1).max(0.7);
                    self.apply_look(ui.ctx());
                }
            });
        });

        ui.horizontal_wrapped(|ui| {
            if self.saved.sources.is_empty() {
                ui.label(
                    RichText::new("No statements loaded. Drag a CSV in, or Open statements.")
                        .weak(),
                );
            } else {
                ui.label(RichText::new(self.saved.sources.join(" · ")).strong());
            }
            if !self.status.is_empty() {
                ui.label(RichText::new(format!("— {}", self.status)).weak());
            }
        });
    }

    fn rules_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("Rules");
        ui.label(
            RichText::new("Descriptions containing the keyword get the category. Top rule wins.")
                .weak(),
        );
        ui.add_space(6.0);

        egui::Grid::new("add_rule").num_columns(2).show(ui, |ui| {
            ui.label("Keyword");
            ui.text_edit_singleline(&mut self.new_keyword);
            ui.end_row();
            ui.label("Category");
            ui.text_edit_singleline(&mut self.new_category);
            ui.end_row();
        });

        let existing = self.category_names();
        ui.horizontal_wrapped(|ui| {
            for name in existing {
                if ui.small_button(&name).clicked() {
                    self.new_category = name;
                }
            }
        });
        if ui.button("Add rule").clicked() {
            self.add_rule();
        }

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.button("Import…").clicked() {
                self.open_rules();
            }
            if ui.button("Export…").clicked() {
                self.save_rules();
            }
            if ui.button("Reset").clicked() {
                self.saved.rules = ledger::default_rules();
                self.recategorise();
                self.status = "Rules reset to defaults".to_string();
            }
        });
        if !self.saved.overrides.is_empty() {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("{} manual change(s)", self.saved.overrides.len()))
                        .weak(),
                );
                if ui.small_button("Undo all").clicked() {
                    self.saved.overrides.clear();
                    self.recategorise();
                }
            });
        }

        ui.separator();

        // Rules grouped by category, each group collapsible.
        let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (i, rule) in self.saved.rules.iter().enumerate() {
            groups.entry(rule.category.clone()).or_default().push(i);
        }

        let mut remove: Option<usize> = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (category, indexes) in &groups {
                    egui::CollapsingHeader::new(format!("{category} ({})", indexes.len()))
                        .id_salt(category)
                        .show(ui, |ui| {
                            for &i in indexes {
                                ui.horizontal(|ui| {
                                    if ui.small_button("✕").on_hover_text("Delete rule").clicked()
                                    {
                                        remove = Some(i);
                                    }
                                    ui.label(&self.saved.rules[i].keyword);
                                });
                            }
                        });
                }
            });
        if let Some(i) = remove {
            self.saved.rules.remove(i);
            self.recategorise();
        }
    }

    fn month_picker(&mut self, ui: &mut egui::Ui) {
        let mut months = vec![ALL_MONTHS.to_string()];
        months.extend(self.months());
        let label = |m: &str| {
            if m == ALL_MONTHS {
                m.to_string()
            } else {
                ledger::month_label(m)
            }
        };

        ui.horizontal(|ui| {
            ui.label("Month:");
            egui::ComboBox::from_id_salt("month")
                .selected_text(label(&self.month))
                .show_ui(ui, |ui| {
                    for m in months.iter().rev() {
                        ui.selectable_value(&mut self.month, m.clone(), label(m));
                    }
                });
        });
    }

    // ---------- drawing: tabs ----------

    fn overview_tab(&mut self, ui: &mut egui::Ui) {
        self.month_picker(ui);

        let mut money_in = 0;
        let mut money_out = 0;
        for t in &self.saved.transactions {
            if !self.in_month(t) {
                continue;
            }
            if t.cents >= 0 {
                money_in += t.cents;
            } else {
                money_out += t.cents;
            }
        }
        let net = money_in + money_out;

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            stat(ui, "Money in", money_in, GREEN);
            ui.add_space(24.0);
            stat(ui, "Money out", money_out, RED);
            ui.add_space(24.0);
            stat(ui, "Net", net, if net >= 0 { GREEN } else { RED });
        });
        ui.separator();

        egui::ScrollArea::vertical()
            .id_salt("overview")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                self.budgets_section(ui);
                ui.separator();
                self.category_chart(ui);
            });
    }

    fn budgets_section(&mut self, ui: &mut egui::Ui) {
        ui.heading("Budgets");
        let spending = self.spending_by_category();

        if self.month == ALL_MONTHS {
            ui.label(RichText::new("Pick a month to see budgets.").weak());
        } else if self.saved.budgets.is_empty() {
            ui.label(RichText::new("No budgets yet. Add one below.").weak());
        } else {
            let mut total_budget = 0;
            let mut total_spent = 0;
            for (category, budget) in &self.saved.budgets {
                let spent = *spending.get(category).unwrap_or(&0);
                total_budget += budget;
                total_spent += spent;
                budget_bar(ui, category, spent, *budget);
            }
            ui.add_space(4.0);
            let left = total_budget - total_spent;
            ui.label(
                RichText::new(format!(
                    "Budgeted categories: {} of {} spent, {} {}",
                    ledger::money(total_spent),
                    ledger::money(total_budget),
                    ledger::money(left.abs()),
                    if left >= 0 { "left" } else { "over" }
                ))
                .strong(),
            );
        }

        egui::CollapsingHeader::new("Edit budgets").show(ui, |ui| {
            let mut remove: Option<String> = None;
            egui::Grid::new("budget_edit")
                .num_columns(3)
                .striped(true)
                .show(ui, |ui| {
                    for (category, cents) in self.saved.budgets.iter_mut() {
                        ui.label(category.as_str());
                        let mut dollars = *cents as f64 / 100.0;
                        let drag = egui::DragValue::new(&mut dollars)
                            .speed(5.0)
                            .range(0.0..=1_000_000.0)
                            .prefix("$");
                        if ui.add(drag).changed() {
                            *cents = (dollars * 100.0).round() as i64;
                        }
                        if ui.small_button("✕").clicked() {
                            remove = Some(category.clone());
                        }
                        ui.end_row();
                    }
                });
            if let Some(c) = remove {
                self.saved.budgets.remove(&c);
            }

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let names = self.category_names();
                let selected = if self.budget_category.is_empty() {
                    "Category".to_string()
                } else {
                    self.budget_category.clone()
                };
                egui::ComboBox::from_id_salt("budget_cat")
                    .selected_text(selected)
                    .show_ui(ui, |ui| {
                        for n in names {
                            if n != "Income" && !self.saved.budgets.contains_key(&n) {
                                ui.selectable_value(&mut self.budget_category, n.clone(), n);
                            }
                        }
                    });
                ui.add(
                    egui::DragValue::new(&mut self.budget_amount)
                        .speed(5.0)
                        .range(0.0..=1_000_000.0)
                        .prefix("$"),
                );
                if ui.button("Add budget").clicked() && !self.budget_category.is_empty() {
                    let cents = (self.budget_amount * 100.0).round() as i64;
                    self.saved
                        .budgets
                        .insert(self.budget_category.clone(), cents);
                    self.budget_category.clear();
                    self.budget_amount = 0.0;
                }
            });
        });
    }

    fn category_chart(&self, ui: &mut egui::Ui) {
        let by_category = self.spending_by_category();
        let total: i64 = by_category.values().sum();
        let mut rows: Vec<(String, i64)> = by_category.into_iter().collect();
        rows.sort_by_key(|r| -r.1);

        ui.heading("Spending by category");
        if rows.is_empty() {
            ui.label("No spending this month.");
            return;
        }
        let biggest = rows[0].1 as f32;
        for (i, (category, cents)) in rows.iter().enumerate() {
            let colour = if category == UNCATEGORISED {
                Color32::GRAY
            } else {
                PALETTE[i % PALETTE.len()]
            };
            let percent = *cents as f64 * 100.0 / total as f64;
            hbar(
                ui,
                category,
                *cents as f32 / biggest,
                colour,
                &format!("{}  ({percent:.0}%)", ledger::money(*cents)),
            );
        }
    }

    fn transactions_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            self.month_picker(ui);
            ui.add_space(12.0);
            ui.label("Search:");
            ui.add(egui::TextEdit::singleline(&mut self.search).desired_width(160.0));
            ui.checkbox(&mut self.only_uncategorised, "Only uncategorised");
        });
        ui.label(
            RichText::new("Click a column to sort. Right-click a row to change its category.")
                .weak(),
        );

        let search = self.search.to_lowercase();
        let mut rows: Vec<usize> = Vec::new();
        for (i, t) in self.saved.transactions.iter().enumerate() {
            if !self.in_month(t) {
                continue;
            }
            if self.only_uncategorised && t.category != UNCATEGORISED {
                continue;
            }
            if !search.is_empty()
                && !t.description.to_lowercase().contains(&search)
                && !t.category.to_lowercase().contains(&search)
            {
                continue;
            }
            rows.push(i);
        }

        let list = &self.saved.transactions;
        rows.sort_by(|&a, &b| {
            let (a, b) = (&list[a], &list[b]);
            let order = match self.sort_by {
                SortBy::Date => a.ymd.cmp(&b.ymd),
                SortBy::Description => a.description.cmp(&b.description),
                SortBy::Category => a.category.cmp(&b.category),
                SortBy::Amount => a.cents.cmp(&b.cents),
            };
            if self.sort_ascending {
                order
            } else {
                order.reverse()
            }
        });

        let total: i64 = rows.iter().map(|&i| list[i].cents).sum();
        ui.label(format!(
            "{} transactions, total {}",
            rows.len(),
            ledger::money(total)
        ));

        let with_year = self.month == ALL_MONTHS;
        let categories = self.category_names();
        let mut clicked_description: Option<String> = None;
        let mut set_category: Option<(String, Option<String>)> = None;
        let mut new_sort: Option<SortBy> = None;

        egui::ScrollArea::vertical()
            .id_salt("transactions")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Grid::new("transactions_grid")
                    .num_columns(4)
                    .striped(true)
                    .spacing([18.0, 4.0])
                    .min_col_width(60.0)
                    .show(ui, |ui| {
                        for (label, by) in [
                            ("Date", SortBy::Date),
                            ("Description", SortBy::Description),
                            ("Category", SortBy::Category),
                            ("Amount", SortBy::Amount),
                        ] {
                            let arrow = if self.sort_by == by {
                                if self.sort_ascending { " ⏶" } else { " ⏷" }
                            } else {
                                ""
                            };
                            let text = RichText::new(format!("{label}{arrow}")).strong();
                            let clicked = if by == SortBy::Amount {
                                right_aligned(ui, |ui| ui.button(text).clicked())
                            } else {
                                ui.button(text).clicked()
                            };
                            if clicked {
                                new_sort = Some(by);
                            }
                        }
                        ui.end_row();

                        for &i in &rows {
                            let t = &list[i];
                            let uncategorised = t.category == UNCATEGORISED;
                            let overridden = self.saved.overrides.contains_key(&t.key());

                            ui.label(ledger::short_date(&t.ymd, with_year));
                            let desc = if uncategorised {
                                let r = ui.link(&t.description);
                                if r.clicked() {
                                    clicked_description = Some(t.description.clone());
                                }
                                r
                            } else {
                                ui.label(&t.description)
                            };
                            let cat_text = if uncategorised {
                                RichText::new(&t.category).italics().color(Color32::GRAY)
                            } else if overridden {
                                RichText::new(format!("{} ✎", t.category))
                            } else {
                                RichText::new(&t.category)
                            };
                            let cat = ui.label(cat_text);
                            let colour = if t.cents >= 0 {
                                GREEN
                            } else {
                                ui.visuals().text_color()
                            };
                            let amount = right_aligned(ui, |ui| {
                                ui.label(
                                    RichText::new(ledger::dollars(t.cents))
                                        .color(colour)
                                        .monospace(),
                                )
                            });
                            ui.end_row();

                            let row = desc.union(cat).union(amount);
                            row.context_menu(|ui| {
                                ui.label(RichText::new("Set category").strong());
                                for c in &categories {
                                    if ui.button(c).clicked() {
                                        set_category = Some((t.key(), Some(c.clone())));
                                        ui.close();
                                    }
                                }
                                if overridden {
                                    ui.separator();
                                    if ui.button("Back to rule").clicked() {
                                        set_category = Some((t.key(), None));
                                        ui.close();
                                    }
                                }
                            });
                        }
                    });

                if !self.warnings.is_empty() {
                    ui.add_space(8.0);
                    ui.collapsing(
                        format!("{} unreadable line(s)", self.warnings.len()),
                        |ui| {
                            for w in &self.warnings {
                                ui.label(w);
                            }
                        },
                    );
                }
            });

        if let Some(by) = new_sort {
            if self.sort_by == by {
                self.sort_ascending = !self.sort_ascending;
            } else {
                self.sort_by = by;
                self.sort_ascending = by != SortBy::Amount;
            }
        }
        if let Some((key, category)) = set_category {
            match category {
                Some(c) => {
                    self.saved.overrides.insert(key, c);
                }
                None => {
                    self.saved.overrides.remove(&key);
                }
            }
            self.recategorise();
        }
        if let Some(description) = clicked_description {
            let first = ledger::merchant(&description)
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_string();
            self.new_keyword = first;
            self.status =
                format!("Pick a category for \"{description}\" on the left and press Add rule");
        }
    }

    fn trends_tab(&mut self, ui: &mut egui::Ui) {
        let mut options = vec![ALL_SPENDING.to_string()];
        options.extend(self.category_names().into_iter().filter(|c| c != "Income"));
        ui.horizontal(|ui| {
            ui.label("Show:");
            egui::ComboBox::from_id_salt("trend_cat")
                .selected_text(self.trend_category.clone())
                .show_ui(ui, |ui| {
                    for o in &options {
                        ui.selectable_value(&mut self.trend_category, o.clone(), o);
                    }
                });
        });

        let months = self.months();
        if months.is_empty() {
            ui.label("No data yet.");
            return;
        }
        let mut per_month: Vec<(String, i64)> = Vec::new();
        for m in &months {
            let mut spent = 0;
            for t in &self.saved.transactions {
                if &t.month != m || t.cents >= 0 || t.category == "Income" {
                    continue;
                }
                if self.trend_category == ALL_SPENDING || t.category == self.trend_category {
                    spent += -t.cents;
                }
            }
            per_month.push((m.clone(), spent));
        }

        let budget = if self.trend_category == ALL_SPENDING {
            None
        } else {
            self.saved.budgets.get(&self.trend_category).copied()
        };
        let average = per_month.iter().map(|p| p.1).sum::<i64>() / per_month.len() as i64;

        ui.add_space(6.0);
        ui.label(format!(
            "Average {} a month over {} month(s){}",
            ledger::money(average),
            per_month.len(),
            budget
                .map(|b| format!(", budget {}", ledger::money(b)))
                .unwrap_or_default()
        ));
        ui.add_space(8.0);
        column_chart(ui, &per_month, budget);
    }

    fn subscriptions_tab(&mut self, ui: &mut egui::Ui) {
        let months = self.months().len();
        ui.heading("Repeating charges");
        ui.label(
            RichText::new("Merchants charged a similar amount in at least 2 different months.")
                .weak(),
        );
        if months < 2 {
            ui.label("Load at least two months of statements to find these.");
            return;
        }
        let subs = ledger::find_subscriptions(&self.saved.transactions, 2);
        if subs.is_empty() {
            ui.label("None found.");
            return;
        }
        let monthly: i64 = subs.iter().map(|s| -s.typical_cents).sum();
        ui.add_space(6.0);
        ui.label(
            RichText::new(format!(
                "About {} a month, {} a year",
                ledger::money(monthly),
                ledger::money(monthly * 12)
            ))
            .size(18.0)
            .strong(),
        );
        ui.add_space(6.0);

        egui::Grid::new("subs")
            .num_columns(4)
            .striped(true)
            .spacing([18.0, 4.0])
            .show(ui, |ui| {
                ui.label(RichText::new("Merchant").strong());
                ui.label(RichText::new("Category").strong());
                ui.label(RichText::new("Seen in").strong());
                ui.label(RichText::new("Each month").strong());
                ui.end_row();
                for s in &subs {
                    ui.label(&s.example)
                        .on_hover_text(format!("Grouped as \"{}\"", s.merchant));
                    ui.label(&s.category);
                    ui.label(format!("{} of {} months", s.months, months));
                    right_aligned(ui, |ui| {
                        ui.label(RichText::new(ledger::dollars(-s.typical_cents)).monospace())
                    });
                    ui.end_row();
                }
            });
    }
}

// ---------- the Insights tab and the local AI ----------

impl BudgetApp {
    fn model_files(&self) -> ai::ModelFiles {
        if self.saved.custom_model.is_empty() {
            ai::ModelFiles::in_dir(&ai::models_dir())
        } else {
            ai::ModelFiles {
                model: self.saved.custom_model.clone().into(),
                tokenizer: self.saved.custom_tokenizer.clone().into(),
            }
        }
    }

    fn ai_busy(&self) -> bool {
        self.ai_events.is_some()
    }

    /// The month the Insights tab talks about: the chosen one, or the
    /// latest when "All months" is picked.
    fn insights_month(&self) -> Option<String> {
        if self.month == ALL_MONTHS {
            self.months().last().cloned()
        } else {
            Some(self.month.clone())
        }
    }

    fn current_facts(&self) -> Vec<String> {
        match self.insights_month() {
            Some(month) => insights::facts(&self.saved.transactions, &month, &self.saved.budgets),
            None => vec!["Load a statement to see insights.".to_string()],
        }
    }

    /// Picks up words the AI has written since the last frame.
    fn poll_ai(&mut self) {
        let Some(events) = &self.ai_events else {
            return;
        };
        let mut finished = false;
        while let Ok(event) = events.try_recv() {
            match event {
                ai::Event::Loading => {
                    self.ai_status = "Loading the model into memory (first time only)…".into()
                }
                ai::Event::Thinking => self.ai_status = "Reading your numbers…".into(),
                ai::Event::Text(piece) => {
                    self.ai_status = "Writing…".into();
                    self.ai_answer.push_str(&piece);
                }
                ai::Event::Done => {
                    self.ai_status =
                        "Done. Written on this computer; check it against the facts above.".into();
                    finished = true;
                }
                ai::Event::Failed(e) => {
                    self.ai_status = e;
                    finished = true;
                }
            }
        }
        if finished {
            self.ai_events = None;
        }
    }

    fn start_ai(&mut self, ctx: &egui::Context, request: String) {
        if self.ai_busy() {
            return;
        }
        let (send, receive) = mpsc::channel();
        self.ai_events = Some(receive);
        self.ai_answer.clear();
        self.ai_status = "Starting…".into();
        self.ai_stop.store(false, Ordering::Relaxed);
        let ctx = ctx.clone();
        ai::ask(
            self.ai_engine.clone(),
            self.model_files(),
            ai::SYSTEM_PROMPT.to_string(),
            request,
            self.ai_stop.clone(),
            send,
            move || ctx.request_repaint(),
        );
    }

    fn start_download(&mut self, ctx: &egui::Context) {
        let progress = Arc::new(Mutex::new(ai::Download::default()));
        self.download = Some(progress.clone());
        self.download_cancel.store(false, Ordering::Relaxed);
        let ctx = ctx.clone();
        ai::start_download(
            ai::models_dir(),
            progress,
            self.download_cancel.clone(),
            move || ctx.request_repaint(),
        );
    }

    fn choose_model_files(&mut self) {
        let Some(model) = rfd::FileDialog::new()
            .set_title("Choose a Qwen2.5 model file (.gguf)")
            .add_filter("GGUF model", &["gguf"])
            .pick_file()
        else {
            return;
        };
        let Some(tokenizer) = rfd::FileDialog::new()
            .set_title("Choose the model's tokenizer.json")
            .add_filter("Tokenizer", &["json"])
            .pick_file()
        else {
            return;
        };
        self.saved.custom_model = model.display().to_string();
        self.saved.custom_tokenizer = tokenizer.display().to_string();
        self.forget_loaded_model();
        self.status = format!("Using model {}", file_name(&model));
    }

    fn forget_loaded_model(&mut self) {
        if let Ok(mut slot) = self.ai_engine.try_lock() {
            *slot = None;
        }
    }

    fn insights_tab(&mut self, ui: &mut egui::Ui) {
        self.month_picker(ui);
        let ctx = ui.ctx().clone();
        egui::ScrollArea::vertical()
            .id_salt("insights")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let facts = self.current_facts();
                ui.heading("Key facts");
                ui.label(RichText::new("Worked out by the app, so the numbers are exact.").weak());
                ui.add_space(4.0);
                for fact in &facts {
                    ui.horizontal_wrapped(|ui| {
                        ui.label("•");
                        ui.label(fact);
                    });
                }
                ui.add_space(8.0);
                ui.separator();
                self.ai_section(ui, &ctx, &facts);
            });
    }

    fn ai_section(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, facts: &[String]) {
        ui.heading("Ask the AI");
        ui.label(
            RichText::new(format!(
                "{} runs inside this app on your computer. Your transactions never leave it.",
                ai::MODEL_NAME
            ))
            .weak(),
        );
        ui.add_space(6.0);

        // 1. A download in progress.
        if let Some(progress) = self.download.clone() {
            let p = progress.lock().map(|p| p.clone()).unwrap_or_default();
            if !p.finished {
                let fraction = if p.total_bytes > 0 {
                    p.done_bytes as f32 / p.total_bytes as f32
                } else {
                    0.0
                };
                ui.label(format!(
                    "Downloading {}: {:.0} of {:.0} MB",
                    p.file,
                    p.done_bytes as f64 / 1e6,
                    p.total_bytes as f64 / 1e6
                ));
                ui.add(egui::ProgressBar::new(fraction).show_percentage());
                if ui.button("Pause").clicked() {
                    self.download_cancel.store(true, Ordering::Relaxed);
                }
                return;
            }
            if let Some(e) = &p.error {
                ui.colored_label(RED, e);
            }
            self.download = None;
        }

        // 2. No model yet.
        let files = self.model_files();
        if !files.exist() {
            ui.label(
                "The AI needs a one-off download of about 1.1 GB. After that it works offline.",
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui
                    .button(RichText::new("⬇ Download the AI model").strong())
                    .clicked()
                {
                    self.saved.custom_model.clear();
                    self.saved.custom_tokenizer.clear();
                    self.start_download(ctx);
                }
                if ui.button("Use files I already have…").clicked() {
                    self.choose_model_files();
                }
            });
            if !self.saved.custom_model.is_empty() {
                ui.colored_label(RED, "The model files you picked can't be found any more.");
                if ui.button("Forget them").clicked() {
                    self.saved.custom_model.clear();
                    self.saved.custom_tokenizer.clear();
                }
            }
            return;
        }

        // 3. Ready to go.
        let has_data = self.insights_month().is_some();
        let busy = self.ai_busy();
        ui.horizontal(|ui| {
            let button = egui::Button::new(RichText::new("Give me insights").strong());
            if ui.add_enabled(has_data && !busy, button).clicked() {
                let history = insights::history_table(&self.saved.transactions, 6);
                self.start_ai(ctx, ai::insights_request(facts, &history));
            }
            if busy && ui.button("■ Stop").clicked() {
                self.ai_stop.store(true, Ordering::Relaxed);
            }
        });
        ui.horizontal(|ui| {
            let edit = egui::TextEdit::singleline(&mut self.ai_question)
                .hint_text("Ask something, e.g. Where can I cut back?")
                .desired_width(380.0);
            let response = ui.add_enabled(!busy, edit);
            let pressed_enter =
                response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let ask = ui
                .add_enabled(!busy && has_data, egui::Button::new("Ask"))
                .clicked();
            if (ask || pressed_enter) && !self.ai_question.trim().is_empty() {
                let history = insights::history_table(&self.saved.transactions, 6);
                let request = ai::question_request(facts, &history, self.ai_question.trim());
                self.start_ai(ctx, request);
            }
        });

        if !self.ai_status.is_empty() {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if busy {
                    ui.spinner();
                }
                ui.label(RichText::new(&self.ai_status).weak());
            });
        }
        if !self.ai_answer.is_empty() {
            ui.add_space(6.0);
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(&self.ai_answer).size(15.0));
            });
        }

        ui.add_space(10.0);
        ui.collapsing("Model files", |ui| {
            ui.label(format!("Model: {}", files.model.display()));
            ui.label(format!("Tokenizer: {}", files.tokenizer.display()));
            ui.horizontal(|ui| {
                if ui.button("Use different files…").clicked() {
                    self.choose_model_files();
                }
                if !self.saved.custom_model.is_empty()
                    && ui.button("Back to the download").clicked()
                {
                    self.saved.custom_model.clear();
                    self.saved.custom_tokenizer.clear();
                    self.forget_loaded_model();
                }
            });
        });
    }
}

// ---------- small drawing helpers ----------

/// Draws something right-aligned in a fixed-width cell, so amounts line up
/// on the decimal point without stretching the table.
fn right_aligned<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let height = ui.spacing().interact_size.y;
    ui.allocate_ui_with_layout(
        egui::vec2(100.0, height),
        Layout::right_to_left(Align::Center),
        add,
    )
    .inner
}

fn stat(ui: &mut egui::Ui, label: &str, cents: i64, colour: Color32) {
    ui.vertical(|ui| {
        ui.label(RichText::new(label).weak());
        ui.label(
            RichText::new(ledger::money(cents))
                .size(22.0)
                .strong()
                .color(colour),
        );
    });
}

/// A labelled horizontal bar, `fraction` from 0 to 1.
fn hbar(ui: &mut egui::Ui, label: &str, fraction: f32, colour: Color32, right: &str) {
    ui.horizontal(|ui| {
        ui.add_sized([120.0, 20.0], egui::Label::new(label).truncate());
        let width = (ui.available_width() - 190.0).max(40.0);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 18.0), egui::Sense::hover());
        let mut bar = rect;
        bar.set_width((rect.width() * fraction.clamp(0.0, 1.0)).max(2.0));
        ui.painter().rect_filled(bar, 3.0, colour);
        ui.label(right);
    });
}

/// A budget progress bar: green under 80%, amber to 100%, red when over.
fn budget_bar(ui: &mut egui::Ui, category: &str, spent: i64, budget: i64) {
    let fraction = if budget > 0 {
        spent as f32 / budget as f32
    } else {
        1.0
    };
    let colour = if fraction > 1.0 {
        RED
    } else if fraction > 0.8 {
        AMBER
    } else {
        GREEN
    };
    ui.horizontal(|ui| {
        ui.add_sized([120.0, 20.0], egui::Label::new(category).truncate());
        let width = (ui.available_width() - 190.0).max(40.0);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 18.0), egui::Sense::hover());
        let painter = ui.painter();
        painter.rect_filled(rect, 3.0, ui.visuals().faint_bg_color);
        let mut bar = rect;
        bar.set_width(rect.width() * fraction.clamp(0.0, 1.0));
        painter.rect_filled(bar, 3.0, colour);
        let left = budget - spent;
        let text = if left >= 0 {
            format!("{} of {}", ledger::money(spent), ledger::money(budget))
        } else {
            format!("{} over", ledger::money(-left))
        };
        let text_colour = if left >= 0 {
            ui.visuals().text_color()
        } else {
            RED
        };
        ui.label(RichText::new(text).color(text_colour));
    });
}

/// Vertical bars, one per month, with an optional dashed budget line.
fn column_chart(ui: &mut egui::Ui, data: &[(String, i64)], budget: Option<i64>) {
    let height = 260.0;
    let width = ui.available_width().min(900.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height + 40.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let text_colour = ui.visuals().text_color();
    let font = egui::FontId::proportional(12.0);

    let max_value = data
        .iter()
        .map(|d| d.1)
        .max()
        .unwrap_or(0)
        .max(budget.unwrap_or(0))
        .max(1) as f32;
    let chart_top = rect.top() + 18.0;
    let chart_bottom = rect.top() + height;
    let slot = rect.width() / data.len() as f32;
    let bar_width = (slot * 0.6).min(70.0);

    painter.line_segment(
        [
            egui::pos2(rect.left(), chart_bottom),
            egui::pos2(rect.right(), chart_bottom),
        ],
        egui::Stroke::new(1.0, ui.visuals().weak_text_color()),
    );

    for (i, (month, cents)) in data.iter().enumerate() {
        let centre = rect.left() + slot * (i as f32 + 0.5);
        let bar_height = (chart_bottom - chart_top) * (*cents as f32 / max_value);
        let over = budget.map(|b| *cents > b).unwrap_or(false);
        let colour = if over { RED } else { PALETTE[0] };
        let bar = egui::Rect::from_min_max(
            egui::pos2(centre - bar_width / 2.0, chart_bottom - bar_height),
            egui::pos2(centre + bar_width / 2.0, chart_bottom),
        );
        painter.rect_filled(bar, 3.0, colour);
        painter.text(
            egui::pos2(centre, bar.top() - 3.0),
            egui::Align2::CENTER_BOTTOM,
            ledger::money(*cents),
            font.clone(),
            text_colour,
        );
        painter.text(
            egui::pos2(centre, chart_bottom + 6.0),
            egui::Align2::CENTER_TOP,
            ledger::month_label(month),
            font.clone(),
            text_colour,
        );
    }

    if let Some(b) = budget {
        let y = chart_bottom - (chart_bottom - chart_top) * (b as f32 / max_value);
        let mut x = rect.left();
        while x < rect.right() {
            painter.line_segment(
                [egui::pos2(x, y), egui::pos2((x + 6.0).min(rect.right()), y)],
                egui::Stroke::new(1.5, AMBER),
            );
            x += 10.0;
        }
        painter.text(
            egui::pos2(rect.right(), y - 2.0),
            egui::Align2::RIGHT_BOTTOM,
            "budget",
            font,
            AMBER,
        );
    }
}

fn file_name(path: &Path) -> String {
    match path.file_name() {
        Some(n) => n.to_string_lossy().to_string(),
        None => path.display().to_string(),
    }
}

impl eframe::App for BudgetApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_dropped_files(&ctx);
        self.poll_ai();

        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(4.0);
            self.top_bar(ui);
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                for (tab, label) in [
                    (Tab::Overview, "Overview"),
                    (Tab::Transactions, "Transactions"),
                    (Tab::Trends, "Trends"),
                    (Tab::Subscriptions, "Subscriptions"),
                    (Tab::Insights, "Insights"),
                ] {
                    ui.selectable_value(&mut self.saved.tab, tab, RichText::new(label).size(15.0));
                }
            });
            ui.add_space(4.0);
        });

        egui::Panel::left("rules")
            .resizable(true)
            .default_size(250.0)
            .show(ui, |ui| {
                ui.add_space(6.0);
                self.rules_panel(ui);
            });

        egui::CentralPanel::default().show(ui, |ui| {
            ui.add_space(4.0);
            match self.saved.tab {
                Tab::Overview => self.overview_tab(ui),
                Tab::Transactions => self.transactions_tab(ui),
                Tab::Trends => self.trends_tab(ui),
                Tab::Subscriptions => self.subscriptions_tab(ui),
                Tab::Insights => self.insights_tab(ui),
            }
        });

        // Show a hint while files are dragged over the window.
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            let screen = ctx.content_rect();
            let painter = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::unique("drop_overlay"),
            ));
            painter.rect_filled(screen, 0.0, Color32::from_black_alpha(160));
            painter.text(
                screen.center(),
                egui::Align2::CENTER_CENTER,
                "Drop CSV statements to add them",
                egui::FontId::proportional(28.0),
                Color32::WHITE,
            );
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, eframe::APP_KEY, &self.saved);
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Budget")
            .with_inner_size([1150.0, 760.0])
            .with_min_inner_size([780.0, 500.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native(
        "Budget",
        options,
        Box::new(|cc| Ok(Box::new(BudgetApp::new(cc)))),
    )
}
