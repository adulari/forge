//! Instruction files cut to a token budget, for a model whose provider caps the size of a request
//! (request_limit.rs). Every cut says so in the text the model reads and names the file, so the
//! rest is one `read_file` away.

use std::path::Path;

use super::{display, InstructionFile};
use crate::tokens;

/// Below this share a file's opening lines say too little to be worth a note of their own.
const MIN_SHARE: usize = 64;
/// Files a shared note names before it only counts them.
const NAMED_FILES: usize = 8;

/// `files` in about `budget` tokens. A file that fits an equal share is kept whole and leaves the
/// rest of its share to the others, so one huge file cannot push out a short, more specific one.
pub(crate) fn clip(
    files: &[&InstructionFile],
    root: &Path,
    budget: usize,
    limit: u32,
) -> Vec<InstructionFile> {
    let sizes: Vec<usize> = files.iter().map(|f| tokens::count_text(&f.body)).collect();
    if sizes.iter().sum::<usize>() <= budget {
        return files.iter().map(|f| (*f).clone()).collect();
    }
    if budget < MIN_SHARE * files.len() {
        return left_out(files, root, limit);
    }
    let mut by_size: Vec<usize> = (0..files.len()).collect();
    by_size.sort_by_key(|&i| sizes[i]);
    let mut shares = vec![0; files.len()];
    let mut left = budget;
    for (done, &i) in by_size.iter().enumerate() {
        shares[i] = sizes[i].min(left / (files.len() - done));
        left -= shares[i];
    }
    files
        .iter()
        .zip(sizes.iter().zip(shares))
        .map(|(file, (&size, share))| {
            let mut file = (*file).clone();
            if size > share {
                let kept = head(&file.body, share);
                file.body = format!(
                    "{kept}\n\n[cut here: the first ~{share} of ~{size} tokens of {} are shown, \
                     because this model's provider takes at most {limit} tokens per minute. Read \
                     the file for the rest.]",
                    display(&file.path, root)
                );
            }
            file
        })
        .collect()
}

fn left_out(files: &[&InstructionFile], root: &Path, limit: u32) -> Vec<InstructionFile> {
    let Some(last) = files.last() else {
        return Vec::new();
    };
    let mut names = files
        .iter()
        .rev()
        .take(NAMED_FILES)
        .map(|f| display(&f.path, root))
        .collect::<Vec<_>>()
        .join(", ");
    if files.len() > NAMED_FILES {
        names.push_str(&format!(" and {} more", files.len() - NAMED_FILES));
    }
    let mut note = (*last).clone();
    note.via = None;
    note.body = format!(
        "[left out: this model's provider takes at most {limit} tokens per minute, which leaves no \
         room for the project instructions. Read them before you change anything: {names}]"
    );
    vec![note]
}

/// The leading whole lines of `text` that fit `budget` tokens.
fn head(text: &str, budget: usize) -> &str {
    let mut end = 0;
    let mut used = 0;
    for line in text.split_inclusive('\n') {
        used += tokens::count_text(line);
        if used > budget {
            break;
        }
        end += line.len();
    }
    text[..end].trim_end()
}

#[cfg(test)]
mod tests {
    use super::super::Origin;
    use super::*;

    fn file(path: &str, body: String) -> InstructionFile {
        InstructionFile {
            path: path.into(),
            body,
            origin: Origin::Project,
            via: None,
            claude_loads: false,
        }
    }

    fn lines(n: usize) -> String {
        (0..n).map(|i| format!("Rule {i}: be careful.\n")).collect()
    }

    fn size(files: &[InstructionFile]) -> usize {
        files.iter().map(|f| tokens::count_text(&f.body)).sum()
    }

    #[test]
    fn a_large_file_is_cut_and_a_short_one_beside_it_is_not() {
        let (big, small) = (
            file("/w/AGENTS.md", lines(900)),
            file("/w/CLAUDE.md", lines(5)),
        );
        let out = clip(&[&big, &small], Path::new("/w"), 500, 8_000);
        assert_eq!(out[1].body, small.body);
        assert!(out[0].body.starts_with("Rule 0: be careful.\nRule 1"));
        assert!(out[0].body.contains("tokens of AGENTS.md are shown"));
        assert!(out[0].body.contains("8000 tokens per minute"));
        assert!(size(&out) < 600, "{}", size(&out));
    }

    #[test]
    fn files_that_fit_are_unchanged() {
        let one = file("/w/AGENTS.md", lines(5));
        assert_eq!(clip(&[&one], Path::new("/w"), 500, 8_000)[0].body, one.body);
    }

    #[test]
    fn no_room_leaves_one_note_naming_the_files() {
        let (a, b) = (
            file("/w/AGENTS.md", lines(900)),
            file("/w/CLAUDE.md", lines(900)),
        );
        let out = clip(&[&a, &b], Path::new("/w"), 20, 8_000);
        assert_eq!(out.len(), 1);
        assert!(
            out[0].body.contains("CLAUDE.md, AGENTS.md"),
            "{}",
            out[0].body
        );
    }
}
