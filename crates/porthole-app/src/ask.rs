//! Questions on the command line that never take a command's line: only a line starting with `!`
//! answers (`!yes`, `!no`, `!never`, optionally followed by the question's id), so input piped in
//! by a script still reaches the session while a question is open. One question shows at a time.

use std::collections::VecDeque;
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Yes,
    No,
    Never,
}

pub struct Question {
    pub id: &'static str,
    pub text: String,
    /// Runs on its own thread (sending a report can take seconds); returns the line to show.
    pub on_answer: Box<dyn FnOnce(Answer) -> String + Send>,
}

#[derive(Clone, Copy)]
pub struct Style {
    pub json: bool,
    pub interactive: bool,
}

static OPEN: Mutex<VecDeque<Question>> = Mutex::new(VecDeque::new());

pub fn is_answer(line: &str) -> bool {
    line.trim_start().starts_with('!')
}

pub fn ask(question: Question, style: Style) {
    let mut open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    if open.is_empty() {
        show(&question, style);
    }
    open.push_back(question);
}

/// Takes a `!` line; any reply is printed, never treated as a command.
pub fn answer(line: &str, style: Style) {
    let mut words = line.trim().trim_start_matches('!').split_whitespace();
    let answer = match words.next().map(str::to_ascii_lowercase).as_deref() {
        Some("yes" | "y") => Some(Answer::Yes),
        Some("no" | "n") => Some(Answer::No),
        Some("never") => Some(Answer::Never),
        _ => None,
    };
    let id = words.next();
    let mut open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    let Some(at) = (match id {
        Some(id) => open.iter().position(|q| q.id == id),
        None => (!open.is_empty()).then_some(0),
    }) else {
        print(style, None, &crate::cli_text::tr("cli_ask_none"));
        return;
    };
    let Some(answer) = answer else {
        print(style, None, &crate::cli_text::tr("cli_ask_hint"));
        return;
    };
    let Some(question) = open.remove(at) else { return };
    if let Some(next) = open.front() {
        show(next, style);
    }
    drop(open);
    if style.json {
        let word = match answer {
            Answer::Yes => "yes",
            Answer::No => "no",
            Answer::Never => "never",
        };
        println!("{}", serde_json::json!({"event": "answered", "id": question.id, "answer": word}));
    }
    let id = question.id;
    std::thread::spawn(move || {
        let reply = (question.on_answer)(answer);
        print(style, Some(id), &reply);
    });
}

fn show(question: &Question, style: Style) {
    if style.json {
        println!(
            "{}",
            serde_json::json!({"event": "question", "id": question.id, "message": question.text, "answers": ["!yes", "!no", "!never"]})
        );
    } else {
        print(style, None, &format!("[?] {} {}", question.text, crate::cli_text::tr("cli_ask_hint")));
    }
}

fn print(style: Style, id: Option<&str>, text: &str) {
    use std::io::Write as _;
    if style.json {
        let mut event = serde_json::json!({"event": "info", "message": text});
        if let Some(id) = id {
            event["id"] = id.into();
        }
        println!("{event}");
    } else if style.interactive {
        print!("\r\x1b[2K{text}\n{}", crate::output::PROMPT);
        let _ = std::io::stdout().flush();
    } else {
        println!("{text}");
    }
}
