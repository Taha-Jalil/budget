# Budget

A desktop budgeting app written in Rust. Open bank statement CSVs and it sorts every transaction into a category, then shows monthly budgets, spending charts, trends and repeating charges. Nothing leaves your computer: no bank login and no internet connection needed.

![Budget app screenshot](screenshot.png)

## Run it on Windows

You already have Rust installed. In a terminal:

```
cd C:\dev\rust\budget
cargo run --release
```

The first build downloads the libraries and takes a few minutes. After that it starts in seconds. The finished program is `target\release\budget.exe`, which you can double-click or pin to the taskbar.

It opens with made-up sample data so you can try it straight away.

## What it does

![Transactions tab](screenshot-transactions.png)

- **Overview:** money in, out and net for the month, budget progress bars (green, amber near the limit, red when over), and spending by category.
- **Transactions:** every transaction with short dates and lined-up amounts. Click a column header to sort, search by text, or show only uncategorised ones. Right-click a row to change its category by hand (marked ✎).
- **Trends:** spending per month as a bar chart, for everything or one category, with the budget drawn as a dashed line.
- **Subscriptions:** merchants charged once a month for nearly the same amount, with the monthly and yearly total.
- **Insights:** key facts about the month (savings rate, biggest categories, changes from last month, budgets, biggest payments), plus a local AI that explains them. See below.
- **Export report…** saves the month's category totals and transactions as a CSV.
- **Remembers everything** (statements, rules, budgets, manual changes, theme, text size) between runs. Use More → Clear all transactions to start fresh.
- **Light/dark** toggle and **A−/A+** text size, top right.

## Use your own statement

1. In your bank's internet banking, download your transaction history as **CSV**.
2. Drag the file onto the window, or click **Open statements…** (you can pick several at once).

Loading a statement that overlaps one you already loaded only adds the new transactions. The app looks for a header row with a **date** column, a **description** column (also accepts Reference, Details, Merchant), and either one **Amount** column or separate **Debit** and **Credit** columns. Lines of account info above the header are skipped. Dates can be `2026-11-03`, `03/11/2026` or `03 Nov 2026`. Amounts like `-12.50`, `1,500.00`, `(12.50)` and `12.50 DR` all work. Lines it can't read are listed at the bottom of the Transactions tab.

## Categories, rules and budgets

A rule is a keyword and a category: any description containing `grab` becomes `Transport`. The top matching rule wins, and rules you add go to the top. Rules are grouped by category on the left.

- Click a blue **uncategorised** description to start a rule for it, pick a category, then press **Add rule**.
- **Import… / Export…** share rules as a CSV. **Reset** goes back to the built-in rules.
- Set monthly budgets under **Overview → Edit budgets**.

## Local AI insights

![Insights tab](screenshot-insights.png)

The Insights tab runs a small language model, **Qwen2.5 1.5B Instruct**, inside the app on your CPU. No graphics card or internet is needed once it's downloaded, and your transactions never leave your computer.

- The first time, press **Download the AI model**. It fetches about 1.1 GB from Hugging Face into `%APPDATA%\Budget\data\models`. If the download stops, pressing it again carries on where it left off.
- **Give me insights** writes a few bullet points about the month. Or type a question, such as "Where can I cut back?", and press **Ask**.
- The app does all the maths itself and gives the model the finished facts. Small models are bad at arithmetic, so the model only explains numbers; it never calculates them. It can still get things wrong, so check it against the Key facts list above it.
- The first answer takes longer while the model loads into memory (about 1.5 GB of RAM).
- Already have the files? **Use files I already have…** takes any Qwen2.5 `.gguf` model plus its `tokenizer.json`.

To try the model from the command line: `cargo test --release -- --ignored --nocapture`.

## How the code is laid out

- `src/ledger.rs`: reading statements, money maths, dates, categorising, merging without duplicates and finding subscriptions. No GUI code. Money is stored as whole cents in an `i64`, never as a decimal `f64`, to avoid rounding errors.
- `src/insights.rs`: works out the key facts for a month. No AI here, just Rust.
- `src/ai.rs`: downloads the model and runs it on a background thread with [candle](https://github.com/huggingface/candle), Hugging Face's pure-Rust machine learning library.
- `src/main.rs`: the window, built with [egui](https://github.com/emilk/egui) through `eframe`. File dialogs come from `rfd`.
- `assets/sample_statement.csv`: the made-up sample data.

Run the tests with `cargo test`.

## Ideas for later

- Read bank transaction-alert emails to update automatically.
- Create a brand-new category from the right-click menu.

## Download

Ready-made Windows builds are on the repository's **Releases** page. They're built automatically by `.github/workflows/release.yml` each time a version tag such as `v0.1.0` is pushed.
