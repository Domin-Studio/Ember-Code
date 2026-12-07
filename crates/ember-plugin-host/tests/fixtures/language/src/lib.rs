//! Test fixture: answers language features for plain text. The definition of a
//! word is its first occurrence in any `.txt` file of the folder; hover names
//! the word.

wit_bindgen::generate!({
    world: "language-extension",
    path: "../../../../../sdk/wit",
});

use ember::plugin::{host, integrations};
use exports::ember::plugin::language::{Guest as Language, Location};
use exports::ember::plugin::plugin::{Command, Guest};

struct Fixture;

fn word_at(text: &str, line: u32, column: u32) -> Option<String> {
    let l: Vec<char> = text.lines().nth(line as usize)?.chars().collect();
    let is_word = |c: &char| c.is_alphanumeric() || *c == '_';
    let col = (column as usize).min(l.len());
    let start = (0..col).rev().take_while(|&i| is_word(&l[i])).last().unwrap_or(col);
    let end = (col..l.len()).take_while(|&i| is_word(&l[i])).last().map_or(col, |i| i + 1);
    (start < end).then(|| l[start..end].iter().collect())
}

impl Guest for Fixture {
    fn activate() -> Vec<Command> {
        Vec::new()
    }
    fn run_command(_id: String) -> Result<(), String> {
        Ok(())
    }
    fn active_file_changed(_path: Option<String>) {}
}

impl Language for Fixture {
    fn languages() -> Vec<String> {
        vec!["plaintext".into()]
    }

    fn definition(_path: String, text: String, line: u32, column: u32) -> Vec<Location> {
        let Some(word) = word_at(&text, line, column) else { return Vec::new() };
        let mut out = Vec::new();
        for file in integrations::find_files("**/*.txt", 50) {
            let Ok(content) = host::read_file(&file) else { continue };
            for (i, l) in content.lines().enumerate() {
                if let Some(at) = l.find(&format!("def {word}")) {
                    let col = l[..at].chars().count() as u32 + 4;
                    let end = col + word.chars().count() as u32;
                    out.push(Location { path: file.clone(), line: i as u32, column: col, end_line: i as u32, end_column: end });
                }
            }
        }
        out
    }

    fn hover(_path: String, text: String, line: u32, column: u32) -> Option<String> {
        word_at(&text, line, column).map(|w| format!("the word {w}"))
    }
}

export!(Fixture);
