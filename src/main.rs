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
mod pdf;
mod theme;
mod view;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};

use eframe::egui;
use serde::{Deserialize, Serialize};

use ledger::{Rule, Transaction, UNCATEGORISED};

const SAMPLE: &str = include_str!("../assets/sample_statement.csv");
const ALL_MONTHS: &str = "All months";
const ALL_SPENDING: &str = "All spending";

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
enum Tab {
    Overview,
    Transactions,
    Trends,
    Subscriptions,
    Insights,
    Rules,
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
    dark_mode: bool,
    zoom: f32,
    tab: Tab,
    // Model files picked by hand. Empty means the downloaded ones.
    custom_model: String,
    custom_tokenizer: String,
    // Which set of default rules this person has seen (see RULES_VERSION).
    rules_version: u32,
    // The person's own rules for the AI, and text files it should read.
    ai_rules: String,
    ai_files: Vec<String>,
}

impl Default for Saved {
    fn default() -> Self {
        Saved {
            rules: ledger::default_rules(),
            budgets: BTreeMap::new(),
            overrides: HashMap::new(),
            transactions: Vec::new(),
            sources: Vec::new(),
            dark_mode: false,
            zoom: 1.0,
            tab: Tab::Overview,
            custom_model: String::new(),
            rules_version: 0,
            ai_rules: String::new(),
            ai_files: Vec::new(),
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
    editing_budgets: bool,
    // The local AI.
    ai_engine: Arc<Mutex<Option<ai::Engine>>>,
    ai_events: Option<Receiver<ai::Event>>,
    ai_stop: Arc<AtomicBool>,
    ai_status: String,
    ai_answer: String,
    ai_question: String,
    ai_asked: String,
    download: Option<Arc<Mutex<ai::Download>>>,
    download_cancel: Arc<AtomicBool>,
    // What was last written to the save file, to spot changes.
    last_written: String,
}

/// The app's own save file, written straight away whenever anything changes.
/// (eframe's built-in saving writes on a background thread, which can be cut
/// off when the window closes, so settings and statements were lost.)
fn save_file() -> Option<PathBuf> {
    eframe::storage_dir("Budget").map(|dir| dir.join("budget.ron"))
}

/// Reads the save file. `None` means there isn't one yet (first launch).
fn read_save_file() -> Option<Result<Saved, String>> {
    let path = save_file()?;
    let text = std::fs::read_to_string(&path).ok()?;
    Some(ron::de::from_str(&text).map_err(|e| {
        // Keep the unreadable file rather than overwrite it.
        let _ = std::fs::copy(&path, path.with_extension("ron.unreadable"));
        e.to_string()
    }))
}

/// Writes to a temporary file first and then swaps it in, so a crash or
/// power cut mid-write can't leave a half-written save file.
fn write_save_file(text: &str) -> Result<(), String> {
    let path = save_file().ok_or("no folder to save in")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let temp = path.with_extension("ron.tmp");
    std::fs::write(&temp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&temp, &path).map_err(|e| e.to_string())
}

impl BudgetApp {
    /// Saves if anything changed since the last save. Called every frame;
    /// encoding is quick, and frames only run while the app is in use.
    fn save_if_changed(&mut self) {
        let Ok(text) = ron::ser::to_string_pretty(&self.saved, ron::ser::PrettyConfig::default())
        else {
            return;
        };
        if text == self.last_written {
            return;
        }
        match write_save_file(&text) {
            Ok(()) => self.last_written = text,
            Err(e) => self.status = format!("Couldn't save your data: {e}"),
        }
    }

    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut load_problem = None;
        let (saved, has_save): (Saved, bool) = match read_save_file() {
            Some(Ok(saved)) => (saved, true),
            Some(Err(e)) => {
                load_problem = Some(format!(
                    "Your saved data couldn't be read ({e}). A copy was kept as budget.ron.unreadable."
                ));
                (Saved::default(), true)
            }
            // No save file yet: take what eframe's older saving kept, if any.
            None => match cc
                .storage
                .and_then(|s| eframe::get_value::<Saved>(s, eframe::APP_KEY))
            {
                Some(saved) => (saved, true),
                None => (Saved::default(), false),
            },
        };
        let mut saved = saved;
        if saved.rules_version < ledger::RULES_VERSION {
            // Add default rules that are new since last time, without
            // touching rules the person added or changed.
            for rule in ledger::default_rules() {
                let known = saved
                    .rules
                    .iter()
                    .any(|r| r.keyword.eq_ignore_ascii_case(&rule.keyword));
                if !known {
                    saved.rules.push(rule);
                }
            }
            saved.rules_version = ledger::RULES_VERSION;
        }
        // Only a brand-new install gets the sample data, so clearing
        // everything doesn't bring the sample back on the next launch.
        let first_run = !has_save;

        let mut app = BudgetApp {
            saved,
            status: String::new(),
            warnings: Vec::new(),
            month: ALL_MONTHS.to_string(),
            search: String::new(),
            only_uncategorised: false,
            sort_by: SortBy::Date,
            sort_ascending: false,
            new_keyword: String::new(),
            new_category: String::new(),
            trend_category: ALL_SPENDING.to_string(),
            budget_category: String::new(),
            budget_amount: 0.0,
            editing_budgets: false,
            ai_engine: Arc::new(Mutex::new(None)),
            ai_events: None,
            ai_stop: Arc::new(AtomicBool::new(false)),
            ai_status: String::new(),
            ai_answer: String::new(),
            ai_question: String::new(),
            ai_asked: String::new(),
            download: None,
            download_cancel: Arc::new(AtomicBool::new(false)),
            last_written: String::new(),
        };
        theme::install(&cc.egui_ctx);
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
        if let Some(problem) = load_problem {
            app.status = problem;
        }
        // Files given on the command line, e.g. from Windows "Open with".
        for arg in std::env::args_os().skip(1) {
            app.load_path(Path::new(&arg));
        }
        app
    }

    fn apply_look(&self, ctx: &egui::Context) {
        if self.saved.dark_mode {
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
        let is_pdf = path
            .extension()
            .map(|e| e.to_string_lossy().eq_ignore_ascii_case("pdf"))
            .unwrap_or(false);
        let result = if is_pdf {
            pdf::load_pdf(path, &self.saved.rules)
        } else {
            ledger::load_statement(path, &self.saved.rules).map_err(|e| e.to_string())
        };
        match result {
            Ok(loaded) => self.add_loaded(loaded, file_name(path)),
            Err(e) => self.status = format!("Couldn't open {}: {e}", file_name(path)),
        }
    }

    fn open_statements(&mut self) {
        let picked = rfd::FileDialog::new()
            .set_title("Open bank statements (PDF or CSV)")
            .add_filter("Statements", &["pdf", "csv"])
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
            let ext = path
                .extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if ext == "csv" || ext == "pdf" {
                self.load_path(&path);
            } else {
                self.status = format!("{} isn't a PDF or CSV statement", file_name(&path));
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

    fn save_pdf_text(&mut self) {
        let Some(pdf) = rfd::FileDialog::new()
            .set_title("Pick a PDF statement")
            .add_filter("PDF", &["pdf"])
            .pick_file()
        else {
            return;
        };
        let text = match pdf::describe_pdf(&pdf, &self.saved.rules) {
            Ok(text) => text,
            Err(e) => {
                self.status = format!("Couldn't open {}: {e}", file_name(&pdf));
                return;
            }
        };
        let Some(out) = rfd::FileDialog::new()
            .set_title("Save what the app read")
            .add_filter("Text", &["txt"])
            .set_file_name("statement-text.txt")
            .save_file()
        else {
            return;
        };
        self.status = match std::fs::write(&out, text) {
            Ok(()) => format!(
                "Saved {}. Blank out anything private before sharing it.",
                file_name(&out)
            ),
            Err(e) => format!("Couldn't save: {e}"),
        };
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
            ai::system_prompt(&self.saved.ai_rules),
            request + &ai::context_block(&self.saved.ai_files),
            self.ai_stop.clone(),
            send,
            move || ctx.request_repaint(),
        );
    }

    fn add_ai_files(&mut self) {
        let picked = rfd::FileDialog::new()
            .set_title("Add notes for the AI")
            .add_filter("Text", &["txt", "md", "csv"])
            .pick_files();
        for path in picked.unwrap_or_default() {
            let path = path.display().to_string();
            if !self.saved.ai_files.contains(&path) {
                self.saved.ai_files.push(path);
            }
        }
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
        self.draw(ui);
        self.save_if_changed();
    }

    fn save(&mut self, _storage: &mut dyn eframe::Storage) {
        self.save_if_changed();
    }

    fn on_exit(&mut self) {
        self.save_if_changed();
    }
}

/// The app has no console window on Windows, so a crash would vanish
/// without a word. This writes what went wrong to crash.txt in the app's
/// data folder (on Windows, %APPDATA%\\Budget\\data), then lets the
/// usual handling carry on.
fn log_crashes() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // Panics on the PDF worker thread are caught and shown as a message.
        if std::thread::current().name() != Some("pdf")
            && let Some(dir) = eframe::storage_dir("Budget")
        {
            let _ = std::fs::create_dir_all(&dir);
            let report = format!(
                "Budget crashed.\n\n{info}\n\n{}\n",
                std::backtrace::Backtrace::force_capture()
            );
            let _ = std::fs::write(dir.join("crash.txt"), report);
        }
        previous(info);
    }));
}

fn main() -> eframe::Result {
    log_crashes();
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

#[cfg(test)]
mod save_tests {
    use super::*;

    #[test]
    fn saved_state_round_trips() {
        let mut saved = Saved::default();
        saved.transactions = ledger::load_statement_text(SAMPLE, &saved.rules)
            .unwrap()
            .transactions;
        saved.sources.push("statement.pdf".into());
        saved.budgets.insert("Food".into(), 15000);
        saved.overrides.insert("key".into(), "Food".into());
        saved.ai_rules = "I'm a student".into();
        let text = ron::ser::to_string(&saved).expect("encode");
        let back: Saved = ron::de::from_str(&text).expect("decode");
        assert_eq!(back.transactions.len(), saved.transactions.len());
        assert_eq!(back.ai_rules, "I'm a student");
    }
}
