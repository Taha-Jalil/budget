# Budget

A desktop budgeting app written in Rust. Open your bank statements (PDF or CSV, including Singapore banks like DBS/POSB) and it sorts every transaction into a category, then shows monthly budgets, spending charts, trends and repeating charges. A small AI model running on your own computer can explain your spending. Nothing leaves your computer: no bank login, and the only download is the AI model, once.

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

- **Overview:** a plain-English summary ("You spent $474.36 in November"), what came in, went out and was kept, budget bars, and where the money went.
- **Transactions:** grouped by week, with tidied-up names and a coloured label for each category. A yellow banner shows how many still need a category; pick one from the row, or right-click any row to change it (marked "yours").
- **Trends:** spending per month as a bar chart, for everything or one category, with the budget drawn as a dashed line.
- **Subscriptions:** merchants charged once a month for nearly the same amount, with the monthly and yearly total.
- **Insights:** key facts about the month (savings rate, biggest categories, changes from last month, budgets, biggest payments), plus a local AI that explains them. See below.
- **More → Export report…** saves the month's category totals and transactions as a CSV.
- **Remembers everything** (statements, rules, budgets, manual changes, theme, text size) between runs. Use More → Clear all transactions to start fresh.

Each category keeps one colour everywhere (Bills blue, Groceries green, Shopping orange, Food raspberry, Transport violet, Subscriptions teal), so you can spot it on any screen.

![Dark mode](screenshot-dark.png)
- **Rules:** a page of its own for keyword rules, grouped by category.
- **Light and dark mode** and text size, under **More**.

## Use your own statement

1. Download your statement from your bank's internet banking. **PDF** statements (what Singapore banks give you) and **CSV** exports both work.
2. Drag the file onto the window, or click **Add statements** (you can pick several at once).

Loading a statement that overlaps one you already loaded only adds the new transactions. Everything you load and every setting is saved straight away to `%APPDATA%\Budget\data\budget.ron` (on a Mac, `~/Library/Application Support/Budget/budget.ron`), so it's all there next time you open the app.

### PDF statements

The app doesn't have a separate reader per bank. It pulls the text out of the PDF and looks for lines that start with a date and end with an amount, which is how DBS/POSB, OCBC, UOB, Citi, HSBC, Standard Chartered and Maybank statements are laid out. To decide whether money went in or out it uses, in order: a `CR`/`DR` mark, a minus sign or brackets, the change in the running balance, and finally whether it's a credit card statement (where a plain amount is a charge). Lines like "Balance B/F" and totals are skipped, and a description that wraps onto a second line is joined back up.

Some banks' PDFs (DBS/POSB, for example) come out with all the text run together, with the amount glued onto a card number. For those, the app works each amount out from how much the running balance moved, which is exact. It also tidies the names: card numbers go, and PayNow lines become "PayNow to …" or "PayNow from …".

- **Password-protected PDF?** Open it in your PDF reader, choose **Print**, then **Save as PDF**. The copy has no password.
- **Scanned PDF (a picture of a page)?** There's no text to read, so the app will say it found nothing. Use the CSV export instead.
- **If the app ever closes on its own**, it leaves a `crash.txt` in `%APPDATA%\Budget\data`. Send that file along with the bug report.
- So far this has only been tested on made-up PDFs in bank-account, credit-card and signed-amount layouts, not on real bank statements. If yours comes out wrong, the lines it couldn't read are listed at the bottom of the Transactions tab.

### CSV files

The app looks for a header row with a **date** column, a **description** column (also accepts Reference, Details, Merchant), and either one **Amount** column or separate **Debit** and **Credit** columns. Lines of account info above the header are skipped. Dates can be `2026-11-03`, `03/11/2026` or `03 Nov 2026`. Amounts like `-12.50`, `1,500.00`, `(12.50)` and `12.50 DR` all work. Lines it can't read are listed at the bottom of the Transactions tab.

## Categories, rules and budgets

A rule is a keyword and a category: any description containing `grab` becomes `Transport`. The top matching rule wins, and rules you add go to the top. Rules are grouped by category on the left.

- On the **Rules** page, type a keyword, pick a category, then press **Add rule**. From a transaction, choose **Make a rule for this…** to start one.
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


### Your rules and notes for the AI

Under **Your rules and notes for the AI** on the Insights tab you can:

- write **rules** it should always follow, like "I'm a uni student, keep tips cheap" or "Transfers to my own savings account aren't spending";
- add **files** (`.txt`, `.md` or `.csv`), like a `goals.md`. They're read fresh every time you ask, so edit them whenever.

The facts from your statements still come first: the AI is told never to take this month's numbers from your notes. Only the first 3,000 characters of each file (6,000 in total) are read, so answers stay quick on a laptop.

## How the code is laid out

- `src/ledger.rs`: reading statements, money maths, dates, categorising, merging without duplicates and finding subscriptions. No GUI code. Money is stored as whole cents in an `i64`, never as a decimal `f64`, to avoid rounding errors.
- `src/pdf.rs`: reading PDF statements (text pulled out with `pdf-extract`, then matched line by line).
- `src/insights.rs`: works out the key facts for a month. No AI here, just Rust.
- `src/ai.rs`: downloads the model and runs it on a background thread with [candle](https://github.com/huggingface/candle), Hugging Face's pure-Rust machine learning library.
- `src/view.rs` and `src/theme.rs`: drawing every screen, and the fonts and colours.
- `src/main.rs`: the app's data and what the buttons do, built with [egui](https://github.com/emilk/egui) through `eframe`. File dialogs come from `rfd`.
- `assets/sample_statement.csv`: the made-up sample data.

Run the tests with `cargo test`.

## Ideas for later

- Read bank transaction-alert emails to update automatically.
- Create a brand-new category from the right-click menu.

## How this was made

Built with [Claude](https://claude.ai) (Anthropic's AI) writing the code, while I chose the features, the design and the direction, and tested it on my own bank statements. My hand-written Rust practice lives in separate repositories.

## Licence

MIT, see [LICENSE](LICENSE). The bundled fonts have their own licence (below).

## Fonts

The app bundles Instrument Sans, Bricolage Grotesque and IBM Plex Mono, all under the SIL Open Font License (see `assets/fonts/`).

## Download

Ready-made Windows builds are on the repository's **Releases** page. They're built automatically by `.github/workflows/release.yml` each time a version tag such as `v0.1.0` is pushed.
