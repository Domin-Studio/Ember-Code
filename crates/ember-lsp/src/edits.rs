//! Text changes in both directions: the smallest change event describing an
//! edit (incremental document sync) and the per-file edits in a server's
//! `WorkspaceEdit` (rename, code actions, `workspace/applyEdit`).

use crate::position::{Encoding, char_to_position};
use crate::uri::uri_to_path;
use lsp_types::{
    DocumentChangeOperation, DocumentChanges, Range, TextDocumentContentChangeEvent, TextEdit, WorkspaceEdit,
};
use ropey::Rope;
use std::path::PathBuf;

/// The single change that turns `old` into `new`: everything between their
/// common start and common end. None when the texts are equal.
pub fn incremental_change(old: &Rope, new: &Rope, enc: Encoding) -> Option<TextDocumentContentChangeEvent> {
    let prefix = old.chars().zip(new.chars()).take_while(|(a, b)| a == b).count();
    let (old_len, new_len) = (old.len_chars(), new.len_chars());
    if prefix == old_len && prefix == new_len {
        return None;
    }
    let max_suffix = old_len.min(new_len) - prefix;
    let (mut a, mut b) = (old.chars_at(old_len), new.chars_at(new_len));
    let mut suffix = 0;
    while suffix < max_suffix && a.prev() == b.prev() {
        suffix += 1;
    }
    let range = Range { start: char_to_position(old, prefix, enc), end: char_to_position(old, old_len - suffix, enc) };
    Some(TextDocumentContentChangeEvent {
        range: Some(range),
        range_length: None,
        text: new.slice(prefix..new_len - suffix).to_string(),
    })
}

/// A server's workspace edit as text edits per file. File operations
/// (create, rename, delete) are not applied; `skipped` counts them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileEdits {
    pub files: Vec<(PathBuf, Vec<TextEdit>)>,
    pub skipped: usize,
}

pub fn file_edits(edit: WorkspaceEdit) -> FileEdits {
    let mut out = FileEdits::default();
    let push = |uri: &lsp_types::Uri, edits: Vec<TextEdit>, out: &mut FileEdits| match uri_to_path(uri) {
        Some(path) => match out.files.iter_mut().find(|(p, _)| *p == path) {
            Some((_, list)) => list.extend(edits),
            None => out.files.push((path, edits)),
        },
        None => out.skipped += 1,
    };
    match edit.document_changes {
        Some(DocumentChanges::Edits(docs)) => {
            for d in docs {
                let edits = d.edits.into_iter().map(text_edit).collect();
                push(&d.text_document.uri, edits, &mut out);
            }
        }
        Some(DocumentChanges::Operations(ops)) => {
            for op in ops {
                match op {
                    DocumentChangeOperation::Edit(d) => {
                        let edits = d.edits.into_iter().map(text_edit).collect();
                        push(&d.text_document.uri, edits, &mut out);
                    }
                    DocumentChangeOperation::Op(_) => out.skipped += 1,
                }
            }
        }
        None => {
            for (uri, edits) in edit.changes.unwrap_or_default() {
                push(&uri, edits, &mut out);
            }
        }
    }
    out
}

fn text_edit(e: lsp_types::OneOf<TextEdit, lsp_types::AnnotatedTextEdit>) -> TextEdit {
    match e {
        lsp_types::OneOf::Left(e) => e,
        lsp_types::OneOf::Right(a) => a.text_edit,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lsp_types::Position;

    fn change(old: &str, new: &str) -> Option<(u32, u32, u32, u32, String)> {
        incremental_change(&Rope::from(old), &Rope::from(new), Encoding::Utf16).map(|c| {
            let r = c.range.unwrap();
            (r.start.line, r.start.character, r.end.line, r.end.character, c.text)
        })
    }

    #[test]
    fn smallest_change() {
        assert_eq!(change("same", "same"), None);
        assert_eq!(change("fn main() {}", "fn main2() {}"), Some((0, 7, 0, 7, "2".into())), "insert");
        assert_eq!(change("abc\ndef\n", "abc\nf\n"), Some((1, 0, 1, 2, "".into())), "delete");
        assert_eq!(change("aaaa", "aa"), Some((0, 2, 0, 4, "".into())), "repeated chars: prefix wins");
        assert_eq!(change("x\n", "x\ny\nz\n"), Some((1, 0, 1, 0, "y\nz\n".into())), "new lines");
        assert_eq!(change("é🔥a", "é🔥ba"), Some((0, 3, 0, 3, "b".into())), "UTF-16 columns");
    }

    #[test]
    fn applying_the_change_gives_the_new_text() {
        for (old, new) in [("hello world", "hello brave new world"), ("a\nb\nc", "a\nc"), ("", "text"), ("t", "")] {
            let c = incremental_change(&Rope::from(old), &Rope::from(new), Encoding::Utf8).unwrap();
            let r = c.range.unwrap();
            let mut rope = Rope::from(old);
            let s = crate::position_to_char(&rope, r.start, Encoding::Utf8);
            let e = crate::position_to_char(&rope, r.end, Encoding::Utf8);
            rope.remove(s..e);
            rope.insert(s, &c.text);
            assert_eq!(rope.to_string(), new);
        }
    }

    #[test]
    #[allow(clippy::mutable_key_type)] // lsp_types::Uri as a map key, as the protocol type defines it
    fn workspace_edits_by_file() {
        let uri = |p: &str| crate::path_to_uri(std::path::Path::new(p));
        let (a, b) = if cfg!(windows) { ("C:\\p\\a.rs", "C:\\p\\b.rs") } else { ("/p/a.rs", "/p/b.rs") };
        let edit = |l| TextEdit {
            range: Range { start: Position::new(l, 0), end: Position::new(l, 1) },
            new_text: "x".into(),
        };
        let mut changes = std::collections::HashMap::new();
        changes.insert(uri(a), vec![edit(0), edit(2)]);
        let flat = file_edits(WorkspaceEdit { changes: Some(changes), ..Default::default() });
        assert_eq!(flat.files, vec![(PathBuf::from(a), vec![edit(0), edit(2)])]);

        let doc = |p: &str, l| lsp_types::TextDocumentEdit {
            text_document: lsp_types::OptionalVersionedTextDocumentIdentifier { uri: uri(p), version: None },
            edits: vec![lsp_types::OneOf::Left(edit(l))],
        };
        let ops = vec![
            DocumentChangeOperation::Edit(doc(a, 1)),
            DocumentChangeOperation::Op(lsp_types::ResourceOp::Create(lsp_types::CreateFile {
                uri: uri(b),
                options: None,
                annotation_id: None,
            })),
            DocumentChangeOperation::Edit(doc(a, 3)),
        ];
        let flat = file_edits(WorkspaceEdit {
            document_changes: Some(DocumentChanges::Operations(ops)),
            ..Default::default()
        });
        assert_eq!(flat.files, vec![(PathBuf::from(a), vec![edit(1), edit(3)])]);
        assert_eq!(flat.skipped, 1, "the file creation is reported, not applied");
    }
}
