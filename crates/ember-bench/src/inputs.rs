//! Deterministic inputs: the same sizes always give the same text.

use std::path::Path;

/// A small xorshift generator, so runs are repeatable without a dependency.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

const WORDS: &[&str] = &[
    "lorem",
    "ipsum",
    "dolor",
    "sit",
    "amet",
    "consectetur",
    "adipiscing",
    "elit",
    "sed",
    "do",
    "eiusmod",
    "tempor",
    "incididunt",
    "ut",
    "labore",
    "et",
    "dolore",
    "magna",
    "aliqua",
    "zażółć",
    "gęślą",
    "jaźń",
    "数据",
    "größe",
];

/// About `bytes` of prose: lines of 4–16 words (a few non-ASCII), like a log or a text dump.
pub fn plain_text(bytes: usize) -> String {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut out = String::with_capacity(bytes + 128);
    while out.len() < bytes {
        let n = 4 + rng.below(13);
        for i in 0..n {
            if i > 0 {
                out.push(' ');
            }
            out.push_str(WORDS[rng.below(WORDS.len())]);
        }
        out.push('\n');
    }
    out
}

/// One line of about `bytes`, like minified JavaScript.
pub fn long_line(bytes: usize) -> String {
    let mut rng = Rng(0xD1B5_4A32_D192_ED03);
    let mut out = String::with_capacity(bytes + 64);
    while out.len() < bytes {
        let a = rng.below(1000);
        out.push_str(&format!("var a{a}=function(b){{return b+{a}}};"));
    }
    out
}

/// About `bytes` of Rust: structs, impls, functions with loops, matches, strings and comments.
pub fn rust_source(bytes: usize) -> String {
    let mut rng = Rng(0xA076_1D64_78BD_642F);
    let mut out = String::with_capacity(bytes + 1024);
    let mut i = 0;
    while out.len() < bytes {
        let n = rng.below(100);
        out.push_str(&format!(
            "/// Item number {i}: a generated block.\n\
             #[derive(Clone, Debug, Default)]\n\
             pub struct Item{i} {{\n    id: u64,\n    name: String,\n    values: Vec<i32>,\n}}\n\n\
             impl Item{i} {{\n    pub fn new(id: u64) -> Self {{\n        Self {{ id, name: format!(\"item-{{id}}\"), values: vec![{n}; 4] }}\n    }}\n\n\
             \x20   pub fn total(&self) -> i64 {{\n        let mut sum = 0i64;\n        for v in &self.values {{\n            // Skip negatives.\n            if *v < 0 {{ continue; }}\n            sum += i64::from(*v) * {n};\n        }}\n        match self.id % 3 {{\n            0 => sum,\n            1 => sum / 2,\n            _ => -sum,\n        }}\n    }}\n}}\n\n"
        ));
        i += 1;
    }
    out
}

/// Writes `files` source-like files of `lines` lines each under `root`, in
/// nested folders, with a `needle_<n>` in every tenth line. Returns the bytes written.
pub fn project(root: &Path, files: usize, lines: usize) -> usize {
    let mut rng = Rng(0xE703_7ED1_A0B4_28DB);
    let mut total = 0;
    for f in 0..files {
        let dir = root.join(format!("pkg{}", f % 50)).join(format!("mod{}", f % 7));
        std::fs::create_dir_all(&dir).expect("create folder");
        let mut text = String::new();
        for l in 0..lines {
            if l % 10 == 0 {
                text.push_str(&format!("    let needle_{} = compute({l});\n", rng.below(10_000)));
            } else {
                let w = WORDS[rng.below(WORDS.len())];
                text.push_str(&format!("    // {w} {} {w}\n", rng.below(1_000_000)));
            }
        }
        total += text.len();
        std::fs::write(dir.join(format!("file{f}.rs")), text).expect("write file");
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inputs_have_the_asked_size_and_are_repeatable() {
        let a = plain_text(50_000);
        assert!((50_000..50_200).contains(&a.len()));
        assert_eq!(a, plain_text(50_000));
        assert_eq!(long_line(10_000).lines().count(), 1);
        let rust = rust_source(20_000);
        assert!(rust.len() >= 20_000 && rust.contains("pub struct Item0"));
    }

    #[test]
    fn projects_have_needles_in_nested_folders() {
        let dir = tempfile::tempdir().unwrap();
        let bytes = project(dir.path(), 12, 30);
        let file = dir.path().join("pkg3/mod3/file3.rs");
        let text = std::fs::read_to_string(file).unwrap();
        assert_eq!(text.lines().count(), 30);
        assert_eq!(text.matches("needle_").count(), 3);
        assert!(bytes > 12 * 30 * 10);
    }
}
