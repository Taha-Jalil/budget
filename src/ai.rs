// ai.rs: a small language model (Qwen2.5 1.5B Instruct) running inside the
// app, on the CPU, with no internet once the model is downloaded.
//
// Two jobs live here:
// - downloading the model files once (about 1.1 GB), with resume;
// - running the model on a background thread and streaming its words back.
//
// The model only ever sees the facts that insights.rs worked out, so it
// explains numbers rather than calculating them.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use candle_core::quantized::gguf_file;
use candle_core::{Device, Tensor};
use candle_transformers::generation::{LogitsProcessor, Sampling};
use candle_transformers::models::quantized_qwen2::ModelWeights;
use tokenizers::Tokenizer;

pub const MODEL_NAME: &str = "Qwen2.5 1.5B Instruct";
pub const MODEL_FILE: &str = "qwen2.5-1.5b-instruct-q4_k_m.gguf";
pub const TOKENIZER_FILE: &str = "tokenizer.json";
const MODEL_URL: &str = "https://huggingface.co/Qwen/Qwen2.5-1.5B-Instruct-GGUF/resolve/main/qwen2.5-1.5b-instruct-q4_k_m.gguf";
const TOKENIZER_URL: &str =
    "https://huggingface.co/Qwen/Qwen2.5-1.5B-Instruct/resolve/main/tokenizer.json";

const MAX_NEW_TOKENS: usize = 450;

/// Where downloaded models are kept, next to the app's saved settings.
/// On Windows that is %APPDATA%\Budget\data\models.
pub fn models_dir() -> PathBuf {
    match eframe::storage_dir("Budget") {
        Some(dir) => dir.join("models"),
        None => PathBuf::from("models"),
    }
}

/// The two files the model needs.
#[derive(Clone, Debug)]
pub struct ModelFiles {
    pub model: PathBuf,
    pub tokenizer: PathBuf,
}

impl ModelFiles {
    pub fn in_dir(dir: &Path) -> Self {
        ModelFiles {
            model: dir.join(MODEL_FILE),
            tokenizer: dir.join(TOKENIZER_FILE),
        }
    }

    pub fn exist(&self) -> bool {
        self.model.is_file() && self.tokenizer.is_file()
    }
}

// ---------- downloading ----------

#[derive(Default, Clone)]
pub struct Download {
    pub file: String,
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub finished: bool,
    pub error: Option<String>,
}

/// Downloads both model files into `dir` on a background thread.
/// `BUDGET_MODEL_URL` and `BUDGET_TOKENIZER_URL` override the addresses
/// (handy for testing against a local server).
pub fn start_download(
    dir: PathBuf,
    progress: Arc<Mutex<Download>>,
    cancel: Arc<AtomicBool>,
    repaint: impl Fn() + Send + 'static,
) {
    std::thread::spawn(move || {
        let model_url = std::env::var("BUDGET_MODEL_URL").unwrap_or(MODEL_URL.to_string());
        let tok_url = std::env::var("BUDGET_TOKENIZER_URL").unwrap_or(TOKENIZER_URL.to_string());
        let files = ModelFiles::in_dir(&dir);
        let jobs = [(tok_url, files.tokenizer), (model_url, files.model)];

        let mut result = fs::create_dir_all(&dir).map_err(|e| e.to_string());
        for (url, dest) in jobs {
            if result.is_err() {
                break;
            }
            if dest.is_file() {
                continue;
            }
            if let Ok(mut p) = progress.lock() {
                p.file = dest.file_name().unwrap().to_string_lossy().to_string();
                p.done_bytes = 0;
                p.total_bytes = 0;
            }
            result = download_file(&url, &dest, &progress, &cancel, &repaint);
        }
        if let Ok(mut p) = progress.lock() {
            p.finished = true;
            p.error = result.err();
        }
        repaint();
    });
}

/// Downloads `url` to `dest`. Writes to `dest.part` first and renames it at
/// the end, so a half-finished file is never mistaken for a model. If a
/// `.part` file is already there, carries on from where it stopped.
fn download_file(
    url: &str,
    dest: &Path,
    progress: &Mutex<Download>,
    cancel: &AtomicBool,
    repaint: &impl Fn(),
) -> Result<(), String> {
    let part = dest.with_extension("part");
    let already = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);

    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .build(),
        )
        .build()
        .into();
    let mut request = agent.get(url);
    if already > 0 {
        request = request.header("Range", format!("bytes={already}-"));
    }
    let response = request
        .call()
        .map_err(|e| format!("Download failed: {e}"))?;

    // 206 means the server is sending only the rest of the file.
    let resuming = response.status() == 206;
    let length: u64 = response
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let start = if resuming { already } else { 0 };
    if let Ok(mut p) = progress.lock() {
        p.done_bytes = start;
        p.total_bytes = start + length;
    }

    let mut out = if resuming {
        OpenOptions::new().append(true).open(&part)
    } else {
        File::create(&part)
    }
    .map_err(|e| format!("Couldn't write {}: {e}", part.display()))?;

    let mut reader = response.into_body().into_reader();
    let mut buffer = vec![0u8; 1 << 16];
    let mut done = start;
    let mut since_repaint = 0usize;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("Download paused. Press Download again to carry on.".to_string());
        }
        let n = reader
            .read(&mut buffer)
            .map_err(|e| format!("Download interrupted: {e}. Press Download to carry on."))?;
        if n == 0 {
            break;
        }
        out.write_all(&buffer[..n])
            .map_err(|e| format!("Couldn't write the model file: {e}"))?;
        done += n as u64;
        since_repaint += n;
        if since_repaint > 1 << 20 {
            since_repaint = 0;
            if let Ok(mut p) = progress.lock() {
                p.done_bytes = done;
            }
            repaint();
        }
    }
    drop(out);
    if length > 0 && done < start + length {
        return Err("Download ended early. Press Download to carry on.".to_string());
    }
    fs::rename(&part, dest).map_err(|e| format!("Couldn't save {}: {e}", dest.display()))?;
    Ok(())
}

// ---------- running the model ----------

/// A loaded model, kept between questions so it only loads once.
pub struct Engine {
    model: ModelWeights,
    tokenizer: Tokenizer,
    stop_tokens: Vec<u32>,
    device: Device,
}

impl Engine {
    pub fn load(files: &ModelFiles) -> Result<Engine, String> {
        let device = Device::Cpu;
        let mut file = File::open(&files.model)
            .map_err(|e| format!("Couldn't open {}: {e}", files.model.display()))?;
        let content = gguf_file::Content::read(&mut file)
            .map_err(|e| format!("Not a usable model file: {e}"))?;
        let model = ModelWeights::from_gguf(content, &mut file, &device)
            .map_err(|e| format!("Couldn't load the model (is it a Qwen2.5 GGUF?): {e}"))?;
        let tokenizer = Tokenizer::from_file(&files.tokenizer)
            .map_err(|e| format!("Couldn't read tokenizer.json: {e}"))?;
        let stop_tokens = ["<|im_end|>", "<|endoftext|>"]
            .iter()
            .filter_map(|t| tokenizer.token_to_id(t))
            .collect();
        Ok(Engine {
            model,
            tokenizer,
            stop_tokens,
            device,
        })
    }

    /// Writes a reply to `user`, sending each new piece of text to `send`
    /// as soon as it is ready. Stops early if `stop` becomes true.
    pub fn generate(
        &mut self,
        system: &str,
        user: &str,
        stop: &AtomicBool,
        mut send: impl FnMut(&str),
    ) -> Result<(), String> {
        let err = |e: candle_core::Error| e.to_string();
        // Qwen's chat format.
        let prompt = format!(
            "<|im_start|>system\n{system}<|im_end|>\n<|im_start|>user\n{user}<|im_end|>\n<|im_start|>assistant\n"
        );
        let prompt_tokens = self
            .tokenizer
            .encode(prompt, false)
            .map_err(|e| e.to_string())?
            .get_ids()
            .to_vec();

        self.model.clear_kv_cache();
        let mut sampler = LogitsProcessor::from_sampling(
            seed(),
            Sampling::TopP {
                p: 0.9,
                temperature: 0.6,
            },
        );

        // Read the whole prompt in one go, then one new token at a time.
        let input = Tensor::new(prompt_tokens.as_slice(), &self.device)
            .and_then(|t| t.unsqueeze(0))
            .map_err(err)?;
        let logits = self
            .model
            .forward(&input, 0)
            .and_then(|l| l.squeeze(0))
            .map_err(err)?;
        let mut next = sampler.sample(&logits).map_err(err)?;

        let mut generated: Vec<u32> = Vec::new();
        let mut shown = 0; // bytes of text already sent
        for i in 0..MAX_NEW_TOKENS {
            if self.stop_tokens.contains(&next) || stop.load(Ordering::Relaxed) {
                break;
            }
            generated.push(next);

            // Decode everything so far and send only the new part. Wait if
            // the text ends in half a character (emoji span several tokens).
            let text = self
                .tokenizer
                .decode(&generated, true)
                .map_err(|e| e.to_string())?;
            if text.len() > shown && !text.ends_with('\u{FFFD}') && text.is_char_boundary(shown) {
                send(&text[shown..]);
                shown = text.len();
            }

            let input = Tensor::new(&[next], &self.device)
                .and_then(|t| t.unsqueeze(0))
                .map_err(err)?;
            let logits = self
                .model
                .forward(&input, prompt_tokens.len() + i)
                .and_then(|l| l.squeeze(0))
                .map_err(err)?;
            // Discourage repeating the same words over and over.
            let recent = &generated[generated.len().saturating_sub(64)..];
            let logits = candle_transformers::utils::apply_repeat_penalty(&logits, 1.1, recent)
                .map_err(err)?;
            next = sampler.sample(&logits).map_err(err)?;
        }
        Ok(())
    }
}

fn seed() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(42)
}

/// Messages from the AI thread to the window.
pub enum Event {
    Loading,
    Thinking,
    Text(String),
    Done,
    Failed(String),
}

/// Runs one question on a background thread. Loads the model the first
/// time; after that the same loaded model is reused.
pub fn ask(
    engine: Arc<Mutex<Option<Engine>>>,
    files: ModelFiles,
    system: String,
    user: String,
    stop: Arc<AtomicBool>,
    events: Sender<Event>,
    repaint: impl Fn() + Send + 'static,
) {
    std::thread::spawn(move || {
        let send = |e: Event| {
            let _ = events.send(e);
            repaint();
        };
        let mut slot = match engine.lock() {
            Ok(slot) => slot,
            Err(_) => {
                return send(Event::Failed(
                    "The AI stopped working. Restart the app.".into(),
                ));
            }
        };
        if slot.is_none() {
            send(Event::Loading);
            match Engine::load(&files) {
                Ok(e) => *slot = Some(e),
                Err(e) => return send(Event::Failed(e)),
            }
        }
        send(Event::Thinking);
        let engine = slot.as_mut().unwrap();
        let result = engine.generate(&system, &user, &stop, |piece| {
            send(Event::Text(piece.to_string()));
        });
        match result {
            Ok(()) => send(Event::Done),
            Err(e) => send(Event::Failed(e)),
        }
    });
}

/// The standing instructions for the model.
pub const SYSTEM_PROMPT: &str = "You are a friendly, careful money coach inside a personal budgeting app in Singapore. \
Amounts are in SGD. You are given facts that the app has already calculated. \
Use only those facts. Never invent or recalculate numbers: copy amounts exactly as written. \
If the facts don't answer the question, say so. \
Keep it short and practical, and don't give investment advice.";

/// The most text taken from the person's own files, so the prompt stays
/// small enough for a small model on a laptop CPU to read quickly.
pub const MAX_FILE_CHARS: usize = 3000;
pub const MAX_CONTEXT_CHARS: usize = 6000;

/// The system prompt plus the person's own rules, if any. Their rules can
/// change tone and focus, but the rule about facts stays on top.
pub fn system_prompt(rules: &str) -> String {
    let rules = rules.trim();
    if rules.is_empty() {
        return SYSTEM_PROMPT.to_string();
    }
    format!(
        "{SYSTEM_PROMPT}\n\nThe person using the app gave you these rules and notes. \
         Follow them, except that the facts always win, and never invent numbers:\n{rules}"
    )
}

/// Text from the person's context files, to add to a request. Files are
/// read each time, so edits show up without re-adding them. Long files are
/// cut short, and missing ones are mentioned rather than failing the ask.
pub fn context_block(paths: &[String]) -> String {
    let mut out = String::new();
    let mut used = 0;
    for path in paths {
        let name = Path::new(path)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| path.clone());
        let text = match fs::read(path) {
            Ok(bytes) => String::from_utf8_lossy(&bytes).to_string(),
            Err(_) => continue,
        };
        let room = MAX_CONTEXT_CHARS.saturating_sub(used).min(MAX_FILE_CHARS);
        if room == 0 {
            break;
        }
        let mut text: String = text.trim().chars().take(room + 1).collect();
        if text.chars().count() > room {
            text = text.chars().take(room).collect();
            text.push_str(" […cut short]");
        }
        used += text.chars().count();
        out.push_str(&format!("\n--- {name} ---\n{text}\n"));
    }
    if out.is_empty() {
        return out;
    }
    format!(
        "\n\nBackground from my own notes (use it to understand me; it may be out of date, \
         so take this month's numbers only from the facts above):{out}"
    )
}

/// The request for the "Give me insights" button.
pub fn insights_request(facts: &[String], history: &str) -> String {
    format!(
        "Facts for this month:\n{}\n\nSpending by category in recent months:\n{history}\n\n\
         Give me 3 to 5 short bullet points: what stands out, anything to watch, \
         and one practical tip for next month.",
        numbered(facts)
    )
}

/// The request for a typed question.
pub fn question_request(facts: &[String], history: &str, question: &str) -> String {
    format!(
        "Facts for this month:\n{}\n\nSpending by category in recent months:\n{history}\n\n\
         My question: {question}",
        numbered(facts)
    )
}

fn numbered(facts: &[String]) -> String {
    facts
        .iter()
        .enumerate()
        .map(|(i, f)| format!("{}. {f}", i + 1))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_and_files_join_the_prompt() {
        assert_eq!(system_prompt("  "), SYSTEM_PROMPT);
        let with = system_prompt("I'm a student. Transfers to savings aren't spending.");
        assert!(with.starts_with(SYSTEM_PROMPT));
        assert!(with.contains("Transfers to savings"));

        let dir = std::env::temp_dir().join("budget-context-test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let goals = dir.join("goals.md");
        fs::write(&goals, "Save $200 a month for a trip.").unwrap();
        let long = dir.join("long.txt");
        fs::write(&long, "é".repeat(MAX_FILE_CHARS + 50)).unwrap();
        let paths = vec![
            goals.display().to_string(),
            dir.join("missing.txt").display().to_string(),
            long.display().to_string(),
        ];
        let block = context_block(&paths);
        assert!(block.contains("--- goals.md ---\nSave $200"), "{block}");
        assert!(!block.contains("missing.txt"));
        assert!(block.contains("[…cut short]"));
        assert!(context_block(&[]).is_empty());
    }

    /// Runs the model in `BUDGET_MODEL_DIR` (or the app's own download).
    /// Ignored by default because it needs the model files:
    ///     cargo test --release -- --ignored --nocapture
    #[test]
    #[ignore]
    fn model_writes_an_answer() {
        let dir = std::env::var("BUDGET_MODEL_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| models_dir());
        let files = ModelFiles::in_dir(&dir);
        assert!(files.exist(), "no model files in {}", dir.display());

        let mut engine = Engine::load(&files).unwrap();
        let facts = vec!["In Nov 2026, spending was $474.36.".to_string()];
        let request = insights_request(&facts, "");
        let stop = AtomicBool::new(false);
        let started = std::time::Instant::now();
        let mut answer = String::new();
        engine
            .generate(SYSTEM_PROMPT, &request, &stop, |piece| {
                print!("{piece}");
                answer.push_str(piece);
            })
            .unwrap();
        println!("\n[{:.1}s]", started.elapsed().as_secs_f32());
        assert!(!answer.is_empty());
    }

    /// Downloads from the addresses in BUDGET_MODEL_URL and
    /// BUDGET_TOKENIZER_URL into a temporary folder.
    #[test]
    #[ignore]
    fn downloads_and_resumes() {
        let dir = std::env::temp_dir().join("budget-download-test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        // Pretend an earlier download stopped after 1000 bytes.
        let url = std::env::var("BUDGET_MODEL_URL").unwrap();
        let first = ureq::get(&url).call().unwrap().into_body().read_to_vec();
        let first = first.unwrap_or_default();
        fs::write(dir.join(MODEL_FILE).with_extension("part"), &first[..1000]).unwrap();

        let progress = Arc::new(Mutex::new(Download::default()));
        start_download(
            dir.clone(),
            progress.clone(),
            Arc::new(AtomicBool::new(false)),
            || {},
        );
        while !progress.lock().unwrap().finished {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(progress.lock().unwrap().error, None);
        let got = fs::read(dir.join(MODEL_FILE)).unwrap();
        assert_eq!(got, first, "resumed file should match the original");
        assert!(ModelFiles::in_dir(&dir).exist());
    }
}
