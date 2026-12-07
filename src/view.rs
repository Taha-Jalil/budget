// view.rs: drawing every screen in the "paper ledger" style.
//
// main.rs holds the app's data and what the buttons do; this file only
// lays things out. Colours and fonts come from theme.rs.

use std::collections::{BTreeMap, BTreeSet};

use eframe::egui;
use egui::text::{LayoutJob, TextFormat};
use egui::{Align, Color32, FontId, Layout, RichText, Stroke, UiBuilder};

use crate::theme::{self, Palette, category_colour};
use crate::{ALL_MONTHS, ALL_SPENDING, BudgetApp, SortBy, Tab, ai, insights, ledger};
use ledger::UNCATEGORISED;

const LONG_MONTHS: [&str; 12] = [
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

/// "2026-11" -> "November 2026".
fn long_month(month: &str) -> String {
    let m: usize = month.get(5..7).and_then(|m| m.parse().ok()).unwrap_or(1);
    format!(
        "{} {}",
        LONG_MONTHS[m.clamp(1, 12) - 1],
        month.get(..4).unwrap_or("")
    )
}

/// "2026-11" -> "November".
fn month_name(month: &str) -> String {
    let m: usize = month.get(5..7).and_then(|m| m.parse().ok()).unwrap_or(1);
    LONG_MONTHS[m.clamp(1, 12) - 1].to_string()
}

fn days_in_month(month: &str) -> u32 {
    let y: u32 = month.get(..4).and_then(|y| y.parse().ok()).unwrap_or(2000);
    let m: u32 = month.get(5..7).and_then(|m| m.parse().ok()).unwrap_or(1);
    match m {
        2 if (y.is_multiple_of(4) && !y.is_multiple_of(100)) || y.is_multiple_of(400) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// The week a date falls in, as a heading: "22–28 November".
fn week_heading(ymd: &str) -> String {
    let day: u32 = ymd.get(8..10).and_then(|d| d.parse().ok()).unwrap_or(1);
    let month = ymd.get(..7).unwrap_or("");
    let start = (day - 1) / 7 * 7 + 1;
    let end = (start + 6).min(days_in_month(month));
    let year = ymd.get(..4).unwrap_or("");
    format!("{start}–{end} {} {year}", month_name(month))
}

/// Money without the dollar sign, for tidy columns: "−23.40", "+40.00".
fn signed(cents: i64) -> String {
    if cents < 0 {
        format!("−{}", ledger::dollars(-cents))
    } else {
        format!("+{}", ledger::dollars(cents))
    }
}

/// Runs `add` in a box of a fixed width, laid out with `layout`.
fn cell<R>(
    ui: &mut egui::Ui,
    width: f32,
    layout: Layout,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let height = ui.spacing().interact_size.y;
    ui.allocate_ui_with_layout(egui::vec2(width, height), layout, |ui| {
        ui.set_min_size(egui::vec2(width, height));
        add(ui)
    })
    .inner
}

fn left() -> Layout {
    Layout::left_to_right(Align::Center)
}

fn right() -> Layout {
    Layout::right_to_left(Align::Center)
}

impl BudgetApp {
    pub(crate) fn draw(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let p = Palette::of(ui);

        egui::Panel::top("top")
            .frame(
                egui::Frame::new()
                    .fill(p.paper)
                    .inner_margin(egui::Margin::symmetric(40, 14)),
            )
            .show(ui, |ui| self.top_bar(ui));

        egui::Panel::bottom("status")
            .frame(
                egui::Frame::new()
                    .fill(p.paper)
                    .inner_margin(egui::Margin::symmetric(40, 6)),
            )
            .show(ui, |ui| self.status_bar(ui));

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.paper).inner_margin(egui::Margin {
                left: 40,
                right: 40,
                top: 28,
                bottom: 0,
            }))
            .show(ui, |ui| match self.saved.tab {
                Tab::Overview => self.overview_tab(ui),
                Tab::Transactions => self.transactions_tab(ui),
                Tab::Trends => self.trends_tab(ui),
                Tab::Subscriptions => self.subscriptions_tab(ui),
                Tab::Insights => self.insights_tab(ui),
                Tab::Rules => self.rules_tab(ui),
            });

        // A hint while files are dragged over the window.
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            let screen = ctx.content_rect();
            let painter = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::unique("drop_overlay"),
            ));
            painter.rect_filled(screen, 0.0, p.paper.gamma_multiply(0.92));
            painter.text(
                screen.center(),
                egui::Align2::CENTER_CENTER,
                "Drop your statements to add them",
                FontId::new(30.0, theme::display()),
                p.ink,
            );
        }
    }

    // ---------- top and bottom bars ----------

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        ui.horizontal(|ui| {
            let mut job = LayoutJob::default();
            let mut format = TextFormat::simple(FontId::new(25.0, theme::display()), p.ink);
            format.coords.push("wght", 700.0);
            job.append("budget", 0.0, format.clone());
            format.color = p.accent;
            job.append(".", 0.0, format);
            ui.label(job);
            ui.add_space(26.0);

            for (tab, label) in [
                (Tab::Overview, "Overview"),
                (Tab::Transactions, "Transactions"),
                (Tab::Trends, "Trends"),
                (Tab::Subscriptions, "Subscriptions"),
                (Tab::Insights, "Insights"),
                (Tab::Rules, "Rules"),
            ] {
                if nav_link(ui, label, self.saved.tab == tab).clicked() {
                    self.saved.tab = tab;
                }
                ui.add_space(10.0);
            }

            ui.with_layout(right(), |ui| {
                self.more_menu(ui);
                if theme::ink_button(ui, "Add statements")
                    .on_hover_text("PDF or CSV. You can also drag files onto the window.")
                    .clicked()
                {
                    self.open_statements();
                }
                self.month_picker(ui);
            });
        });
    }

    fn more_menu(&mut self, ui: &mut egui::Ui) {
        ui.menu_button("More ▾", |ui| {
            if ui.button("Export report…").clicked() {
                self.export_report();
                ui.close();
            }
            if ui.button("Save what the app read from a PDF…").clicked() {
                self.save_pdf_text();
                ui.close();
            }
            if ui.button("Load sample data").clicked() {
                self.load_sample();
                ui.close();
            }
            if ui.button("Clear all transactions").clicked() {
                self.clear_data();
                ui.close();
            }
            ui.separator();
            let label = if self.saved.dark_mode {
                "Light mode"
            } else {
                "Dark mode"
            };
            if ui.button(label).clicked() {
                self.saved.dark_mode = !self.saved.dark_mode;
                self.apply_look(ui.ctx());
            }
            ui.horizontal(|ui| {
                ui.label("Text size");
                if ui.button("A−").clicked() {
                    self.saved.zoom = (self.saved.zoom - 0.1).max(0.7);
                    self.apply_look(ui.ctx());
                }
                if ui.button("A+").clicked() {
                    self.saved.zoom = (self.saved.zoom + 0.1).min(2.0);
                    self.apply_look(ui.ctx());
                }
            });
        });
    }

    fn month_picker(&mut self, ui: &mut egui::Ui) {
        let mut months = vec![ALL_MONTHS.to_string()];
        months.extend(self.months());
        let label = |m: &str| {
            if m == ALL_MONTHS {
                m.to_string()
            } else {
                long_month(m)
            }
        };
        egui::ComboBox::from_id_salt("month")
            .selected_text(label(&self.month))
            .width(170.0)
            .show_ui(ui, |ui| {
                for m in months.iter().rev() {
                    ui.selectable_value(&mut self.month, m.clone(), label(m));
                }
            });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let sources = if self.saved.sources.is_empty() {
                "No statements loaded yet".to_string()
            } else {
                self.saved.sources.join(" · ")
            };
            ui.label(RichText::new(sources).size(13.0).weak());
            if !self.status.is_empty() {
                ui.label(
                    RichText::new(format!("·  {}", self.status))
                        .size(13.0)
                        .weak(),
                );
            }
        });
    }

    /// The month a screen talks about, and words for it ("in November").
    fn period(&self) -> (Option<String>, String) {
        if self.month == ALL_MONTHS {
            let n = self.months().len();
            (
                None,
                format!("across {n} month{}", if n == 1 { "" } else { "s" }),
            )
        } else {
            (
                Some(self.month.clone()),
                format!("in {}", month_name(&self.month)),
            )
        }
    }

    fn empty_state(&mut self, ui: &mut egui::Ui) {
        ui.add_space(60.0);
        ui.vertical_centered(|ui| {
            ui.label(theme::heading("Drop a bank statement here to start.", 34.0));
            ui.add_space(8.0);
            ui.label(
                RichText::new(
                    "Download a PDF e-statement (or a CSV) from internet banking, then drag it onto this window.",
                )
                .weak(),
            );
            ui.add_space(16.0);
            ui.horizontal(|ui| {
                let width = 330.0;
                ui.add_space((ui.available_width() - width).max(0.0) / 2.0);
                if theme::ink_button(ui, "Choose a statement…").clicked() {
                    self.open_statements();
                }
                if ui.button("Try the sample data").clicked() {
                    self.load_sample();
                }
            });
        });
    }

    // ---------- Overview ----------

    fn overview_tab(&mut self, ui: &mut egui::Ui) {
        if self.saved.transactions.is_empty() {
            self.empty_state(ui);
            return;
        }
        egui::ScrollArea::vertical()
            .id_salt("overview")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                self.headline(ui);
                ui.add_space(30.0);
                ui.spacing_mut().item_spacing.x = 56.0;
                ui.columns(2, |cols| {
                    for col in cols.iter_mut() {
                        col.spacing_mut().item_spacing.x = 10.0;
                    }
                    cols[0].spacing_mut().item_spacing.y = 6.0;
                    cols[1].spacing_mut().item_spacing.y = 6.0;
                    self.budgets_section(&mut cols[0]);
                    self.where_it_went(&mut cols[1]);
                });
                ui.add_space(30.0);
            });
    }

    fn headline(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let (month, period) = self.period();
        let mut money_in = 0;
        for t in &self.saved.transactions {
            if self.in_month(t) && t.cents > 0 {
                money_in += t.cents;
            }
        }
        let spent: i64 = self.spending_by_category().values().sum();
        let kept = money_in - spent;

        let mut job = LayoutJob::default();
        let mut words = TextFormat::simple(FontId::new(44.0, theme::display()), p.ink);
        words.coords.push("wght", 520.0);
        let mut amount = TextFormat::simple(FontId::new(40.0, theme::mono_medium()), p.ink);
        amount.background = p.highlight;
        job.append("You spent ", 0.0, words.clone());
        job.append(&format!(" {} ", ledger::money(spent)), 0.0, amount);
        job.append(&format!(" {period}."), 0.0, words);
        ui.label(job);
        ui.add_space(10.0);

        let mut sentence = String::new();
        if let Some(m) = &month {
            let previous = self.months().into_iter().filter(|x| x < m).max();
            if let Some(prev) = previous {
                let before: i64 = insights::spending_by_category(&self.saved.transactions, &prev)
                    .values()
                    .sum();
                let diff = spent - before;
                let word = if diff >= 0 { "more" } else { "less" };
                sentence.push_str(&format!(
                    "That's {} {word} than {}. ",
                    ledger::money(diff.abs()),
                    month_name(&prev)
                ));
            }
        }
        if money_in == 0 {
            sentence.push_str("No money came in.");
        } else if kept >= 0 {
            sentence.push_str(&format!(
                "You kept {} of the {} that came in.",
                ledger::money(kept),
                ledger::money(money_in)
            ));
        } else {
            sentence.push_str(&format!(
                "You spent {} more than came in.",
                ledger::money(-kept)
            ));
        }
        ui.label(
            RichText::new(sentence)
                .size(18.0)
                .color(p.ink.gamma_multiply(0.85)),
        );
        ui.add_space(18.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            theme::stat_box(
                ui,
                "Came in",
                &ledger::money(money_in),
                category_colour("Income"),
            );
            theme::stat_box(
                ui,
                "Went out",
                &ledger::money(spent),
                category_colour("Shopping"),
            );
            theme::stat_box(ui, "Kept", &ledger::money(kept), category_colour("Bills"));
        });
    }

    fn budgets_section(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let mut toggle = false;
        let editing = self.editing_budgets;
        theme::section_title(ui, "Budgets", |ui| {
            if ui.link(if editing { "Done" } else { "Change" }).clicked() {
                toggle = true;
            }
        });
        if toggle {
            self.editing_budgets = !self.editing_budgets;
        }

        let spending = self.spending_by_category();
        if self.month == ALL_MONTHS {
            ui.add_space(6.0);
            ui.label(RichText::new("Pick a month at the top to compare with your budgets.").weak());
        } else if self.saved.budgets.is_empty() && !self.editing_budgets {
            ui.add_space(6.0);
            ui.label(RichText::new("No budgets yet. Press Change to add one.").weak());
        } else {
            for (category, budget) in &self.saved.budgets {
                let spent = spending.get(category).copied().unwrap_or(0);
                let remaining = budget - spent;
                let fraction = if *budget > 0 {
                    spent as f32 / *budget as f32
                } else {
                    1.0
                };
                let (text, colour) = if remaining < 0 {
                    (format!("{} over", ledger::money(-remaining)), p.over)
                } else if fraction >= 0.85 {
                    (format!("{} left", ledger::money(remaining)), p.warn)
                } else {
                    (format!("{} left", ledger::money(remaining)), p.ink)
                };
                ui.horizontal(|ui| {
                    ui.set_min_height(40.0);
                    cell(ui, 130.0, left(), |ui| {
                        theme::dot(ui, category_colour(category));
                        ui.label(category.as_str());
                    });
                    let width = (ui.available_width() - 140.0).max(40.0);
                    theme::bar(ui, width, fraction, category_colour(category));
                    ui.with_layout(right(), |ui| {
                        ui.label(theme::money(text).color(colour))
                            .on_hover_text(format!(
                                "{} of {}",
                                ledger::money(spent),
                                ledger::money(*budget)
                            ));
                    });
                });
                theme::rule(ui, 1.0, p.rule);
            }
        }

        if self.editing_budgets {
            ui.add_space(10.0);
            self.budget_editor(ui);
        }
    }

    fn budget_editor(&mut self, ui: &mut egui::Ui) {
        let mut remove: Option<String> = None;
        egui::Grid::new("budget_edit")
            .num_columns(3)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                for (category, cents) in self.saved.budgets.iter_mut() {
                    ui.horizontal(|ui| {
                        theme::dot(ui, category_colour(category));
                        ui.label(category.as_str());
                    });
                    let mut dollars = *cents as f64 / 100.0;
                    let drag = egui::DragValue::new(&mut dollars)
                        .speed(5.0)
                        .range(0.0..=1_000_000.0)
                        .prefix("$");
                    if ui.add(drag).changed() {
                        *cents = (dollars * 100.0).round() as i64;
                    }
                    if ui.small_button("Remove").clicked() {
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
    }

    fn where_it_went(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        theme::section_title(ui, "Where it went", |_| {});
        let mut rows: Vec<(String, i64)> = self.spending_by_category().into_iter().collect();
        rows.sort_by(|a, b| {
            let a_unsorted = a.0 == UNCATEGORISED;
            let b_unsorted = b.0 == UNCATEGORISED;
            a_unsorted.cmp(&b_unsorted).then(b.1.cmp(&a.1))
        });
        if rows.is_empty() {
            ui.add_space(6.0);
            ui.label(RichText::new("Nothing spent yet.").weak());
            return;
        }
        ui.add_space(10.0);
        let parts: Vec<(Color32, f32)> = rows
            .iter()
            .map(|(c, cents)| (category_colour(c), *cents as f32))
            .collect();
        theme::segmented_bar(ui, &parts);
        ui.add_space(4.0);

        let mut go_sort = false;
        for (category, cents) in &rows {
            ui.horizontal(|ui| {
                ui.set_min_height(34.0);
                theme::dot(ui, category_colour(category));
                if category == UNCATEGORISED {
                    ui.label(RichText::new("Not sorted yet").color(p.muted));
                    if ui.link("sort them").clicked() {
                        go_sort = true;
                    }
                } else {
                    ui.label(category.as_str());
                }
                ui.with_layout(right(), |ui| {
                    ui.label(theme::money(ledger::dollars(*cents)))
                });
            });
            theme::rule(ui, 1.0, p.rule);
        }
        let total: i64 = rows.iter().map(|r| r.1).sum();
        ui.horizontal(|ui| {
            ui.set_min_height(34.0);
            ui.label(theme::bold("Total"));
            ui.with_layout(right(), |ui| {
                ui.label(
                    RichText::new(ledger::money(total))
                        .family(theme::mono_medium())
                        .size(14.5),
                )
            });
        });
        if go_sort {
            self.saved.tab = Tab::Transactions;
            self.only_uncategorised = true;
        }
    }

    // ---------- Transactions ----------

    fn transactions_tab(&mut self, ui: &mut egui::Ui) {
        if self.saved.transactions.is_empty() {
            self.empty_state(ui);
            return;
        }
        let p = Palette::of(ui);
        let (_, period) = self.period();

        let in_period: Vec<usize> = (0..self.saved.transactions.len())
            .filter(|&i| self.in_month(&self.saved.transactions[i]))
            .collect();
        let unsorted = in_period
            .iter()
            .filter(|&&i| self.saved.transactions[i].category == UNCATEGORISED)
            .count();

        // Heading and search.
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(theme::heading(
                    format!("{} transactions {period}", in_period.len()),
                    32.0,
                ));
                ui.label(
                    RichText::new("Right-click any line to put it in a different category.").weak(),
                );
            });
            ui.with_layout(right(), |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text("Search, e.g. grab")
                        .desired_width(260.0)
                        .margin(egui::Margin::symmetric(12, 9)),
                );
            });
        });
        ui.add_space(12.0);

        // The "needs a category" banner.
        if unsorted > 0 || self.only_uncategorised {
            let mut toggle = false;
            egui::Frame::new()
                .fill(p.highlight)
                .corner_radius(egui::CornerRadius::same(8))
                .inner_margin(egui::Margin::symmetric(16, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        if unsorted == 0 {
                            ui.label(theme::bold("All sorted. Nice."));
                        } else {
                            let lines = if unsorted == 1 {
                                "line needs"
                            } else {
                                "lines need"
                            };
                            ui.label(theme::bold(format!("{unsorted} {lines} a category.")));
                            ui.label("Sort them once and the app remembers next time.");
                        }
                        ui.with_layout(right(), |ui| {
                            let text = if self.only_uncategorised {
                                "Show everything"
                            } else {
                                "Show only those"
                            };
                            if ui.link(theme::bold(text).color(p.ink)).clicked() {
                                toggle = true;
                            }
                        });
                    });
                });
            if toggle {
                self.only_uncategorised = !self.only_uncategorised;
            }
            ui.add_space(10.0);
        }

        // Sort choices.
        let mut new_sort: Option<SortBy> = None;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Sort by").weak());
            for (label, by) in [
                ("Date", SortBy::Date),
                ("Amount", SortBy::Amount),
                ("Category", SortBy::Category),
                ("Name", SortBy::Description),
            ] {
                let active = self.sort_by == by;
                let arrow = match (active, self.sort_ascending) {
                    (true, true) => " ↑",
                    (true, false) => " ↓",
                    _ => "",
                };
                let text = RichText::new(format!("{label}{arrow}"));
                let text = if active {
                    text.color(p.ink).variation("wght", 620.0)
                } else {
                    text.color(p.muted)
                };
                if ui
                    .add(egui::Label::new(text).sense(egui::Sense::click()))
                    .clicked()
                {
                    new_sort = Some(by);
                }
            }
        });

        // Which rows to show, in order.
        let search = self.search.to_lowercase();
        let list = &self.saved.transactions;
        let mut rows: Vec<usize> = in_period
            .iter()
            .copied()
            .filter(|&i| !self.only_uncategorised || list[i].category == UNCATEGORISED)
            .filter(|&i| {
                search.is_empty()
                    || list[i].description.to_lowercase().contains(&search)
                    || list[i].category.to_lowercase().contains(&search)
            })
            .collect();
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

        let monthly: BTreeSet<String> = ledger::find_subscriptions(list, 2)
            .into_iter()
            .map(|s| s.merchant)
            .collect();
        let categories = self.category_names();
        let with_month = self.month == ALL_MONTHS;
        let group_by_week = self.sort_by == SortBy::Date;
        let mut action: Option<RowAction> = None;

        egui::ScrollArea::vertical()
            .id_salt("transactions")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let mut last_group = String::new();
                if rows.is_empty() {
                    ui.add_space(20.0);
                    ui.label(RichText::new("Nothing matches.").weak());
                }
                for &i in &rows {
                    let t = &self.saved.transactions[i];
                    if group_by_week {
                        let group = week_heading(&t.ymd);
                        if group != last_group {
                            ui.add_space(16.0);
                            ui.label(
                                RichText::new(&group)
                                    .size(13.0)
                                    .color(p.muted)
                                    .variation("wght", 600.0),
                            );
                            ui.add_space(6.0);
                            theme::rule(ui, 2.0, p.ink);
                            last_group = group;
                        }
                    }
                    let row = TxRow {
                        t,
                        overridden: self.saved.overrides.contains_key(&t.key()),
                        monthly: monthly.contains(&ledger::merchant(&t.description)),
                        with_month,
                    };
                    if let Some(a) = row.show(ui, &p, &categories) {
                        action = Some(a);
                    }
                }

                if !self.warnings.is_empty() {
                    ui.add_space(14.0);
                    ui.collapsing(
                        format!("{} line(s) couldn't be read", self.warnings.len()),
                        |ui| {
                            for w in &self.warnings {
                                ui.label(w);
                            }
                        },
                    );
                }
                ui.add_space(24.0);
            });

        if let Some(by) = new_sort {
            if self.sort_by == by {
                self.sort_ascending = !self.sort_ascending;
            } else {
                self.sort_by = by;
                self.sort_ascending = matches!(by, SortBy::Description | SortBy::Category);
                // Newest first and biggest spend first read best.
            }
        }
        match action {
            Some(RowAction::Set(key, category)) => {
                self.saved.overrides.insert(key, category);
                self.recategorise();
            }
            Some(RowAction::Reset(key)) => {
                self.saved.overrides.remove(&key);
                self.recategorise();
            }
            Some(RowAction::MakeRule(description)) => {
                let keyword = ledger::merchant(&description)
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_string();
                self.new_keyword = keyword;
                self.saved.tab = Tab::Rules;
                self.status = format!("Pick a category for \"{description}\" and press Add rule");
            }
            None => {}
        }
    }

    // ---------- Trends ----------

    fn trends_tab(&mut self, ui: &mut egui::Ui) {
        if self.saved.transactions.is_empty() {
            self.empty_state(ui);
            return;
        }
        let p = Palette::of(ui);
        let mut options = vec![ALL_SPENDING.to_string()];
        options.extend(self.category_names().into_iter().filter(|c| c != "Income"));

        ui.horizontal(|ui| {
            ui.label(theme::heading("Spending by month", 32.0));
            ui.with_layout(right(), |ui| {
                egui::ComboBox::from_id_salt("trend_cat")
                    .selected_text(self.trend_category.clone())
                    .width(170.0)
                    .show_ui(ui, |ui| {
                        for o in &options {
                            ui.selectable_value(&mut self.trend_category, o.clone(), o);
                        }
                    });
                ui.label(RichText::new("Show").weak());
            });
        });

        let months = self.months();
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
        let average = per_month.iter().map(|p| p.1).sum::<i64>() / per_month.len().max(1) as i64;
        let what = if self.trend_category == ALL_SPENDING {
            "in total".to_string()
        } else {
            format!("on {}", self.trend_category)
        };
        let mut sentence = format!(
            "On average you spend {} a month {what}.",
            ledger::money(average)
        );
        if let Some(b) = budget {
            sentence.push_str(&format!(" The budget is {}.", ledger::money(b)));
        }
        ui.label(RichText::new(sentence).size(17.0));
        ui.add_space(24.0);

        let colour = if self.trend_category == ALL_SPENDING {
            p.ink.gamma_multiply(0.8)
        } else {
            category_colour(&self.trend_category)
        };
        column_chart(ui, &p, &per_month, budget, colour);
    }

    // ---------- Subscriptions ----------

    fn subscriptions_tab(&mut self, ui: &mut egui::Ui) {
        if self.saved.transactions.is_empty() {
            self.empty_state(ui);
            return;
        }
        let p = Palette::of(ui);
        let months = self.months().len();
        ui.label(theme::heading("Repeating charges", 32.0));
        ui.label(RichText::new("Things you pay once a month for about the same amount.").weak());
        ui.add_space(18.0);
        if months < 2 {
            ui.label("Load at least two months of statements to spot these.");
            return;
        }
        let subs = ledger::find_subscriptions(&self.saved.transactions, 2);
        if subs.is_empty() {
            ui.label("None found. Nice.");
            return;
        }
        let monthly: i64 = subs.iter().map(|s| -s.typical_cents).sum();
        let mut job = LayoutJob::default();
        let words = TextFormat::simple(FontId::new(24.0, theme::display()), p.ink);
        let mut amount = TextFormat::simple(FontId::new(22.0, theme::mono_medium()), p.ink);
        amount.background = p.highlight;
        job.append("About ", 0.0, words.clone());
        job.append(&format!(" {} ", ledger::money(monthly)), 0.0, amount);
        job.append(
            &format!(" a month, or {} a year.", ledger::money(monthly * 12)),
            0.0,
            words,
        );
        ui.label(job);
        ui.add_space(22.0);

        theme::section_title(ui, "Charges", |_| {});
        for s in &subs {
            ui.horizontal(|ui| {
                ui.set_min_height(44.0);
                theme::dot(ui, category_colour(&s.category));
                let width = (ui.available_width() - 470.0).max(160.0);
                cell(ui, width, left(), |ui| {
                    ui.label(ledger::tidy_name(&s.example))
                        .on_hover_text(&s.example);
                });
                cell(ui, 190.0, left(), |ui| {
                    theme::chip(ui, &s.category);
                });
                cell(ui, 150.0, left(), |ui| {
                    ui.label(RichText::new(format!("in {} of {} months", s.months, months)).weak());
                });
                ui.with_layout(right(), |ui| {
                    ui.label(theme::money(format!(
                        "{}/mo",
                        ledger::dollars(-s.typical_cents)
                    )));
                });
            });
            theme::rule(ui, 1.0, p.rule);
        }
    }

    // ---------- Rules ----------

    fn rules_tab(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        egui::ScrollArea::vertical()
            .id_salt("rules")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.label(theme::heading("Rules", 32.0));
                ui.label(
                    RichText::new(
                        "A rule is a keyword and a category. Any description containing the keyword gets that category. The top rule wins.",
                    )
                    .weak(),
                );
                ui.add_space(20.0);
                ui.spacing_mut().item_spacing.x = 56.0;
                ui.columns(2, |cols| {
                    for col in cols.iter_mut() {
                        col.spacing_mut().item_spacing.x = 10.0;
                    }
                    self.add_rule_card(&mut cols[0]);
                    self.rule_list(&mut cols[1], &p);
                });
                ui.add_space(24.0);
            });
    }

    fn add_rule_card(&mut self, ui: &mut egui::Ui) {
        let names = self.category_names();
        let mut add = false;
        theme::card(ui, |ui| {
            ui.label(theme::heading("Add a rule", 22.0));
            ui.add_space(8.0);
            egui::Grid::new("add_rule")
                .num_columns(2)
                .spacing([12.0, 10.0])
                .show(ui, |ui| {
                    ui.label("Keyword");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_keyword)
                            .hint_text("e.g. grab")
                            .desired_width(220.0),
                    );
                    ui.end_row();
                    ui.label("Category");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.new_category)
                            .hint_text("e.g. Transport")
                            .desired_width(220.0),
                    );
                    ui.end_row();
                });
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                for name in &names {
                    if theme::tinted_button(ui, name, category_colour(name), true).clicked() {
                        self.new_category = name.clone();
                    }
                }
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if theme::ink_button(ui, "Add rule").clicked() {
                    add = true;
                }
            });
        });
        if add {
            self.add_rule();
        }

        ui.add_space(14.0);
        ui.horizontal(|ui| {
            if ui.button("Import…").clicked() {
                self.open_rules();
            }
            if ui.button("Export…").clicked() {
                self.save_rules();
            }
            if ui.button("Reset to built-in").clicked() {
                self.saved.rules = ledger::default_rules();
                self.recategorise();
                self.status = "Rules reset to the built-in ones".to_string();
            }
        });
        if !self.saved.overrides.is_empty() {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!(
                        "You changed {} transaction(s) by hand.",
                        self.saved.overrides.len()
                    ))
                    .weak(),
                );
                if ui.link("Undo all").clicked() {
                    self.saved.overrides.clear();
                    self.recategorise();
                }
            });
        }
    }

    fn rule_list(&mut self, ui: &mut egui::Ui, p: &Palette) {
        let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (i, rule) in self.saved.rules.iter().enumerate() {
            groups.entry(rule.category.clone()).or_default().push(i);
        }
        let mut remove: Option<usize> = None;
        theme::section_title(ui, &format!("{} rules", self.saved.rules.len()), |_| {});
        for (category, indexes) in &groups {
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                theme::dot(ui, category_colour(category));
                ui.label(theme::bold(category.as_str()));
                ui.label(RichText::new(indexes.len().to_string()).weak());
            });
            ui.horizontal_wrapped(|ui| {
                for &i in indexes {
                    let text = format!("{}  ✕", self.saved.rules[i].keyword);
                    if ui
                        .add(egui::Button::new(RichText::new(text).size(13.5)).small())
                        .on_hover_text("Delete this rule")
                        .clicked()
                    {
                        remove = Some(i);
                    }
                }
            });
            ui.add_space(4.0);
            theme::rule(ui, 1.0, p.rule);
        }
        if let Some(i) = remove {
            self.saved.rules.remove(i);
            self.recategorise();
        }
    }

    // ---------- Insights ----------

    fn insights_tab(&mut self, ui: &mut egui::Ui) {
        if self.saved.transactions.is_empty() {
            self.empty_state(ui);
            return;
        }
        let ctx = ui.ctx().clone();
        let facts = self.current_facts();
        let title = match self.insights_month() {
            Some(m) => format!("Notes on {}", month_name(&m)),
            None => "Notes".to_string(),
        };
        let mut categories = self.category_names();
        categories.push("Income".to_string());

        egui::ScrollArea::vertical()
            .id_salt("insights")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 56.0;
                ui.columns(2, |cols| {
                    for col in cols.iter_mut() {
                        col.spacing_mut().item_spacing.x = 10.0;
                    }
                    notes(&mut cols[0], &title, &facts, &categories);
                    self.ask_card(&mut cols[1], &ctx, &facts);
                });
                ui.add_space(24.0);
            });
    }

    /// Rules and text files the person wants the AI to keep in mind.
    fn ai_rules_section(&mut self, ui: &mut egui::Ui) {
        let p = Palette::of(ui);
        let count = usize::from(!self.saved.ai_rules.trim().is_empty()) + self.saved.ai_files.len();
        let title = if count == 0 {
            "Your rules and notes for the AI".to_string()
        } else {
            format!("Your rules and notes for the AI ({count})")
        };
        ui.collapsing(RichText::new(title).size(13.0).weak(), |ui| {
            ui.label(
                RichText::new(
                    "The AI reads these every time you ask. Your statements are still \
                     where the numbers come from.",
                )
                .size(13.0)
                .color(p.muted),
            );
            ui.add_space(6.0);
            ui.label(theme::bold("Rules"));
            ui.add(
                egui::TextEdit::multiline(&mut self.saved.ai_rules)
                    .hint_text(
                        "For example:\nI'm a uni student, so keep tips cheap and simple.\n\
                         Transfers to my own savings account aren't spending.\n\
                         I'm trying to save $200 a month for a trip.",
                    )
                    .desired_rows(4)
                    .desired_width(f32::INFINITY)
                    .margin(egui::Margin::symmetric(10, 8)),
            );
            ui.add_space(8.0);
            ui.label(theme::bold("Files"));
            let mut remove = None;
            for (i, path) in self.saved.ai_files.iter().enumerate() {
                let name = std::path::Path::new(path)
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| path.clone());
                let missing = !std::path::Path::new(path).exists();
                ui.horizontal(|ui| {
                    let label = RichText::new(&name).size(14.0);
                    ui.label(if missing { label.color(p.over) } else { label })
                        .on_hover_text(path);
                    if missing {
                        ui.label(RichText::new("can't be found").size(12.5).color(p.over));
                    }
                    if ui.small_button("Remove").clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                self.saved.ai_files.remove(i);
            }
            if self.saved.ai_files.is_empty() {
                ui.label(
                    RichText::new("No files yet. Text, Markdown or CSV files work, like a goals.md.")
                        .size(13.0)
                        .color(p.muted),
                );
            }
            if ui.button("Add files…").clicked() {
                self.add_ai_files();
            }
            ui.label(
                RichText::new(format!(
                    "Only the first {} characters of each file are read ({} in total), so the AI stays quick.",
                    ai::MAX_FILE_CHARS,
                    ai::MAX_CONTEXT_CHARS
                ))
                .size(12.5)
                .color(p.muted),
            );
        });
    }

    fn ask_card(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, facts: &[String]) {
        let p = Palette::of(ui);
        let mut start: Option<(String, String)> = None; // (what was asked, request)
        let history = insights::history_table(&self.saved.transactions, 6);

        theme::card(ui, |ui| {
            ui.label(theme::heading("Ask about your money", 24.0));
            ui.label(
                RichText::new(format!(
                    "{} runs on your computer. Nothing leaves it.",
                    ai::MODEL_NAME
                ))
                .weak(),
            );
            ui.add_space(12.0);

            // 1. A download in progress.
            if let Some(progress) = self.download.clone() {
                let d = progress.lock().map(|d| d.clone()).unwrap_or_default();
                if !d.finished {
                    let fraction = if d.total_bytes > 0 {
                        d.done_bytes as f32 / d.total_bytes as f32
                    } else {
                        0.0
                    };
                    ui.label(format!(
                        "Downloading {}: {:.0} of {:.0} MB",
                        d.file,
                        d.done_bytes as f64 / 1e6,
                        d.total_bytes as f64 / 1e6
                    ));
                    ui.add_space(4.0);
                    theme::bar(ui, ui.available_width(), fraction, p.accent);
                    ui.add_space(8.0);
                    if ui.button("Pause").clicked() {
                        self.download_cancel
                            .store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    return;
                }
                if let Some(e) = &d.error {
                    ui.label(RichText::new(e).color(p.over));
                }
                self.download = None;
            }

            // 2. No model yet.
            let files = self.model_files();
            if !files.exist() {
                ui.label(
                    "It needs a one-off download of about 1.1 GB. After that it works offline.",
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if theme::accent_button(ui, "Download the AI model", true).clicked() {
                        self.saved.custom_model.clear();
                        self.saved.custom_tokenizer.clear();
                        self.start_download(ctx);
                    }
                    if ui.button("Use files I already have…").clicked() {
                        self.choose_model_files();
                    }
                });
                if !self.saved.custom_model.is_empty() {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("The model files you picked can't be found any more.")
                            .color(p.over),
                    );
                    if ui.link("Forget them").clicked() {
                        self.saved.custom_model.clear();
                        self.saved.custom_tokenizer.clear();
                    }
                }
                return;
            }

            // 3. Ready.
            let busy = self.ai_busy();
            ui.horizontal_wrapped(|ui| {
                let suggestions = [
                    ("How did this month go?", "Income"),
                    ("Where can I cut back?", "Shopping"),
                    ("What changed since last month?", "Bills"),
                ];
                for (i, (question, colour)) in suggestions.iter().enumerate() {
                    if theme::tinted_button(ui, question, category_colour(colour), !busy).clicked()
                    {
                        let request = if i == 0 {
                            ai::insights_request(facts, &history)
                        } else {
                            ai::question_request(facts, &history, question)
                        };
                        start = Some((question.to_string(), request));
                    }
                }
            });

            if !self.ai_asked.is_empty() || busy {
                ui.add_space(12.0);
                theme::rule(ui, 1.0, p.rule);
                ui.add_space(10.0);
                ui.label(theme::bold(self.ai_asked.as_str()));
                ui.add_space(4.0);
                if !self.ai_answer.is_empty() {
                    ui.label(
                        RichText::new(&self.ai_answer)
                            .size(15.5)
                            .line_height(Some(24.0)),
                    );
                }
                ui.horizontal(|ui| {
                    if busy {
                        ui.spinner();
                    }
                    if !self.ai_status.is_empty() {
                        ui.label(RichText::new(&self.ai_status).size(13.0).weak());
                    }
                    if busy && ui.link("Stop").clicked() {
                        self.ai_stop
                            .store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                });
            }

            ui.add_space(12.0);
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 80.0).max(120.0);
                let response = ui.add_enabled(
                    !busy,
                    egui::TextEdit::singleline(&mut self.ai_question)
                        .hint_text("Type a question")
                        .desired_width(width)
                        .margin(egui::Margin::symmetric(12, 9)),
                );
                let entered =
                    response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let asked = theme::accent_button(ui, "Ask", !busy).clicked();
                let question = self.ai_question.trim().to_string();
                if (entered || asked) && !question.is_empty() {
                    let request = ai::question_request(facts, &history, &question);
                    start = Some((question, request));
                }
            });

            ui.add_space(10.0);
            self.ai_rules_section(ui);
            ui.collapsing(RichText::new("Model files").size(13.0).weak(), |ui| {
                ui.label(
                    RichText::new(files.model.display().to_string())
                        .size(12.5)
                        .weak(),
                );
                ui.label(
                    RichText::new(files.tokenizer.display().to_string())
                        .size(12.5)
                        .weak(),
                );
                ui.horizontal(|ui| {
                    if ui.small_button("Use different files…").clicked() {
                        self.choose_model_files();
                    }
                    if !self.saved.custom_model.is_empty()
                        && ui.small_button("Back to the download").clicked()
                    {
                        self.saved.custom_model.clear();
                        self.saved.custom_tokenizer.clear();
                        self.forget_loaded_model();
                    }
                });
            });
        });

        if let Some((asked, request)) = start {
            self.ai_asked = asked;
            self.ai_question.clear();
            self.start_ai(ctx, request);
        }
    }
}

// ---------- pieces used above ----------

fn nav_link(ui: &mut egui::Ui, label: &str, active: bool) -> egui::Response {
    let p = Palette::of(ui);
    let text = if active {
        RichText::new(label).color(p.ink).variation("wght", 620.0)
    } else {
        RichText::new(label).color(p.muted)
    };
    let response = ui.add(egui::Label::new(text).sense(egui::Sense::click()));
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if active || response.hovered() {
        let colour = if active { p.ink } else { p.line };
        let r = response.rect;
        ui.painter().line_segment(
            [
                egui::pos2(r.left(), r.bottom() + 6.0),
                egui::pos2(r.right(), r.bottom() + 6.0),
            ],
            Stroke::new(2.0, colour),
        );
    }
    response
}

/// The numbered "Notes on November" list.
fn notes(ui: &mut egui::Ui, title: &str, facts: &[String], categories: &[String]) {
    let p = Palette::of(ui);
    ui.label(theme::heading(title, 32.0));
    ui.label(RichText::new("Worked out from your statements, so these numbers are exact.").weak());
    ui.add_space(14.0);
    theme::rule(ui, 2.0, p.ink);
    for (i, fact) in facts.iter().enumerate() {
        // Colour each note by the first category it mentions.
        let lower = fact.to_lowercase();
        let mentioned = categories
            .iter()
            .filter(|c| c.as_str() != UNCATEGORISED)
            .find(|c| lower.contains(&c.to_lowercase()))
            .cloned();
        let colour = match mentioned {
            Some(c) => category_colour(&c),
            None if lower.contains("came in") => category_colour("Income"),
            None if lower.contains("every month") => category_colour("Subscriptions"),
            None => theme::UNSORTED,
        };
        let (fill, ink) = p.tint(colour);
        ui.add_space(10.0);
        ui.horizontal_top(|ui| {
            let (badge, _) = ui.allocate_exact_size(egui::vec2(30.0, 30.0), egui::Sense::hover());
            ui.painter().rect_filled(badge, 8.0, fill);
            ui.painter().text(
                badge.center(),
                egui::Align2::CENTER_CENTER,
                format!("{:02}", i + 1),
                FontId::new(13.0, theme::mono_medium()),
                ink,
            );
            ui.add_space(4.0);
            ui.add(egui::Label::new(RichText::new(fact).size(15.5).line_height(Some(23.0))).wrap());
        });
        ui.add_space(10.0);
        theme::rule(ui, 1.0, p.rule);
    }
}

enum RowAction {
    Set(String, String),
    Reset(String),
    MakeRule(String),
}

struct TxRow<'a> {
    t: &'a ledger::Transaction,
    overridden: bool,
    monthly: bool,
    with_month: bool,
}

impl TxRow<'_> {
    fn show(&self, ui: &mut egui::Ui, p: &Palette, categories: &[String]) -> Option<RowAction> {
        let t = self.t;
        let unsorted = t.category == UNCATEGORISED;
        let mut action = None;

        let height = 44.0;
        let (rect, response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), height),
            egui::Sense::click(),
        );
        if unsorted {
            ui.painter().rect_filled(rect, 0.0, p.highlight_row);
        } else if response.hovered() {
            ui.painter().rect_filled(rect, 0.0, p.hover);
        }
        ui.painter().line_segment(
            [rect.left_bottom(), rect.right_bottom()],
            Stroke::new(1.0, p.rule),
        );

        let inner = rect.shrink2(egui::vec2(8.0, 0.0));
        ui.scope_builder(UiBuilder::new().max_rect(inner).layout(left()), |ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let date = if self.with_month {
                format!(
                    "{} {}",
                    ledger::weekday(&t.ymd),
                    ledger::short_date(&t.ymd, false)
                )
            } else {
                format!(
                    "{} {}",
                    ledger::weekday(&t.ymd),
                    t.ymd.get(8..10).unwrap_or("")
                )
            };
            cell(
                ui,
                if self.with_month { 110.0 } else { 80.0 },
                left(),
                |ui| {
                    ui.label(RichText::new(date).monospace().size(13.0).color(p.muted));
                },
            );
            let width = (ui.available_width() - 200.0 - 130.0).max(120.0);
            cell(ui, width, left(), |ui| {
                ui.add(egui::Label::new(ledger::tidy_name(&t.description)).truncate())
                    .on_hover_text(&t.description);
                if self.monthly {
                    ui.label(RichText::new("· every month").size(13.0).color(p.muted));
                }
            });
            cell(ui, 200.0, left(), |ui| {
                if unsorted {
                    ui.menu_button(RichText::new("Pick a category ▾").size(13.5), |ui| {
                        for c in categories {
                            if ui.button(c).clicked() {
                                action = Some(RowAction::Set(t.key(), c.clone()));
                                ui.close();
                            }
                        }
                        ui.separator();
                        if ui.button("Make a rule for this…").clicked() {
                            action = Some(RowAction::MakeRule(t.description.clone()));
                            ui.close();
                        }
                    });
                } else {
                    theme::chip(ui, &t.category);
                    if self.overridden {
                        ui.label(RichText::new("· yours").size(12.5).color(p.muted))
                            .on_hover_text("You changed this one. Right-click to undo.");
                    }
                }
            });
            ui.with_layout(right(), |ui| {
                let colour = if t.cents > 0 { p.accent } else { p.ink };
                ui.label(theme::money(signed(t.cents)).color(colour));
            });
        });

        response.context_menu(|ui| {
            ui.label(theme::bold("Put in category"));
            for c in categories {
                if ui.button(c).clicked() {
                    action = Some(RowAction::Set(t.key(), c.clone()));
                    ui.close();
                }
            }
            ui.separator();
            if self.overridden && ui.button("Back to the rule").clicked() {
                action = Some(RowAction::Reset(t.key()));
                ui.close();
            }
            if ui.button("Make a rule for this…").clicked() {
                action = Some(RowAction::MakeRule(t.description.clone()));
                ui.close();
            }
        });
        action
    }
}

/// Vertical bars, one per month, with an optional dashed budget line.
fn column_chart(
    ui: &mut egui::Ui,
    p: &Palette,
    data: &[(String, i64)],
    budget: Option<i64>,
    colour: Color32,
) {
    if data.is_empty() {
        return;
    }
    let height = 300.0;
    let width = ui.available_width().min(960.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height + 40.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let small = FontId::new(13.0, egui::FontFamily::Monospace);
    let label_font = FontId::new(14.0, egui::FontFamily::Proportional);

    let max_value = data
        .iter()
        .map(|d| d.1)
        .max()
        .unwrap_or(0)
        .max(budget.unwrap_or(0))
        .max(1) as f32;
    let top = rect.top() + 24.0;
    let bottom = rect.top() + height;
    let slot = rect.width() / data.len() as f32;
    let bar_width = (slot * 0.5).min(64.0);

    painter.line_segment(
        [
            egui::pos2(rect.left(), bottom),
            egui::pos2(rect.right(), bottom),
        ],
        Stroke::new(2.0, p.ink),
    );
    for (i, (month, cents)) in data.iter().enumerate() {
        let centre = rect.left() + slot * (i as f32 + 0.5);
        let h = (bottom - top) * (*cents as f32 / max_value);
        let over = budget.map(|b| *cents > b).unwrap_or(false);
        let fill = if over { p.over } else { colour };
        let bar = egui::Rect::from_min_max(
            egui::pos2(centre - bar_width / 2.0, bottom - h),
            egui::pos2(centre + bar_width / 2.0, bottom),
        );
        painter.rect_filled(
            bar,
            egui::CornerRadius {
                nw: 4,
                ne: 4,
                sw: 0,
                se: 0,
            },
            fill,
        );
        painter.text(
            egui::pos2(centre, bar.top() - 4.0),
            egui::Align2::CENTER_BOTTOM,
            ledger::dollars(*cents),
            small.clone(),
            p.ink,
        );
        painter.text(
            egui::pos2(centre, bottom + 8.0),
            egui::Align2::CENTER_TOP,
            ledger::month_label(month),
            label_font.clone(),
            p.muted,
        );
    }
    if let Some(b) = budget {
        let y = bottom - (bottom - top) * (b as f32 / max_value);
        let mut x = rect.left();
        while x < rect.right() {
            painter.line_segment(
                [egui::pos2(x, y), egui::pos2((x + 6.0).min(rect.right()), y)],
                Stroke::new(1.5, p.warn),
            );
            x += 11.0;
        }
        painter.text(
            egui::pos2(rect.right(), y - 3.0),
            egui::Align2::RIGHT_BOTTOM,
            "budget",
            label_font,
            p.warn,
        );
    }
}
