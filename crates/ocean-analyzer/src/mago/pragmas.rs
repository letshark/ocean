//! Mago's comment pragmas, `@mago-ignore` and `@mago-expect`, silence its
//! reports at one place, type errors included. Ocean allows no per-site
//! exception but `#[Allow(lint, reason:)]` on its own lints, and never
//! for an error (ADR-0002). Mago 1.59.0 has no switch to stop reading
//! them, so the adapter neutralizes them before Mago reads the files:
//! in each comment token, the `@` that starts a pragma becomes a space,
//! byte for byte, so every offset and line stays where it was. Each one
//! is reported as a `comment-pragma` error, and what it named is
//! reported as if it were not there.
//!
//! A pragma is found as Mago finds it: a line of a comment that starts,
//! after the comment's opening and, in a block comment, a leading `*`,
//! with `@mago-ignore` or `@mago-expect`. The same words elsewhere in a
//! comment, or in a string, are left alone.

use std::borrow::Cow;

use mago_database::file::FileType;
use mago_database::{Database, DatabaseReader};
use mago_reporting::{Annotation, Issue};
use mago_span::{Position, Span};
use mago_syntax::lexer::Lexer;
use mago_syntax::settings::LexerSettings;
use mago_syntax::token::TokenKind;
use mago_syntax_core::input::Input;

/// The code of a neutralized pragma: an error, not configurable.
pub const COMMENT_PRAGMA: &str = "comment-pragma";

const PRAGMAS: [&[u8]; 2] = [b"@mago-ignore", b"@mago-expect"];

/// Neutralizes every pragma in the project's own files of `database` and
/// returns a `comment-pragma` error for each.
pub fn neutralize(database: &mut Database) -> Vec<Issue> {
    let files: Vec<_> = database.files_with_type(FileType::Host).collect();
    let mut issues = Vec::new();
    for file in files {
        let offsets = pragma_offsets(file.id, &file.contents);
        if offsets.is_empty() {
            continue;
        }
        let mut contents = file.contents.to_vec();
        for &offset in &offsets {
            contents[offset] = b' ';
            let start = u32::try_from(offset).unwrap_or(u32::MAX);
            let span = Span::new(
                file.id,
                Position::new(start),
                Position::new(start.saturating_add(12)),
            );
            issues.push(
                Issue::error("Mago's comment pragmas are not read in Ocean.")
                    .with_code(COMMENT_PRAGMA)
                    .with_annotation(
                        Annotation::primary(span)
                            .with_message("What it names is reported as if it were not here."),
                    )
                    .with_help(
                        "Fix the code. One of Ocean's lints is allowed at one place with #[Allow(lint, reason: '...')]; Mago's warnings follow ocean.toml's levels, and its errors are always errors.",
                    ),
            );
        }
        database.update(file.id, Cow::Owned(contents));
    }
    issues
}

/// The offsets of the `@` of every pragma in `contents`, in its comments.
fn pragma_offsets(file: mago_database::file::FileId, contents: &[u8]) -> Vec<usize> {
    let mut lexer = Lexer::new(Input::new(file, contents), LexerSettings::default());
    let mut offsets = Vec::new();
    // A syntax error ends the scan: the file fails the check anyway.
    while let Some(Ok(token)) = lexer.advance() {
        let (open, close) = match token.kind {
            TokenKind::SingleLineComment => (2, 0),
            TokenKind::HashComment => (1, 0),
            TokenKind::MultiLineComment => (2, 2),
            TokenKind::DocBlockComment => (3, 2),
            _ => continue,
        };
        let block = close > 0;
        let value = token.value;
        let Some(body) = value.get(open..value.len().saturating_sub(close)) else {
            continue;
        };
        let start = token.start.offset as usize + open;
        let mut line_start = 0;
        for line in body.split(|&byte| byte == b'\n') {
            let mut text = line.trim_ascii_start();
            if block && let Some(rest) = text.strip_prefix(b"*") {
                text = rest.trim_ascii_start();
            }
            if PRAGMAS.iter().any(|pragma| text.starts_with(pragma)) {
                let within = line.len() - text.len();
                offsets.push(start + line_start + within);
            }
            line_start += line.len() + 1;
        }
    }
    offsets
}

#[cfg(test)]
mod tests {
    use mago_allocator::LocalArena;
    use mago_collector::pragma::Pragma;
    use mago_database::file::{File, FileId};
    use mago_span::HasSpan;
    use mago_syntax::parser::parse_file;

    use super::*;

    fn found(source: &str) -> Vec<&str> {
        pragma_offsets(FileId::new(b"a.php"), source.as_bytes())
            .into_iter()
            .map(|offset| &source[offset..offset + 12])
            .collect()
    }

    #[test]
    fn every_comment_form_is_found() {
        let source = "<?php\n\
            // @mago-ignore analysis:a\n\
            # @mago-expect lint:b\n\
            /* @mago-ignore all */\n\
            /**\n * Text.\n *   @mago-expect analysis:c(2)\n */\n\
            f(); //@mago-ignore analysis:d\n";
        assert_eq!(
            found(source),
            [
                "@mago-ignore",
                "@mago-expect",
                "@mago-ignore",
                "@mago-expect",
                "@mago-ignore"
            ]
        );
    }

    #[test]
    fn the_words_elsewhere_are_left_alone() {
        let source = "<?php\n\
            // see the @mago-ignore pragma\n\
            $a = '// @mago-ignore analysis:a';\n\
            /* text, then\n   more @mago-expect */\n";
        assert_eq!(found(source), Vec::<&str>::new());
    }

    /// The scan copies Mago's reading of a pragma, so Mago's own collector
    /// must find exactly the same well-formed ones: a Mago release that
    /// reads pragmas differently fails here. (A malformed one, which Mago
    /// drops, is still neutralized and reported.)
    #[test]
    fn the_scan_finds_what_magos_collector_reads() {
        let probes = [
            include_str!("../../tests/fixtures/rules/comment_pragma.bad.php"),
            // CRLF line endings.
            "<?php\r\n// @mago-ignore analysis:a\r\n/**\r\n * @mago-expect analysis:b\r\n */\r\nf();\r\n",
            // A tab or a form feed before the `@`, tabs around the `*`.
            "<?php\n//\t@mago-ignore analysis:a\n/*\n\t*\t@mago-ignore analysis:b */\n//\x0C@mago-ignore analysis:c\n",
            // What Mago does not read: a vertical tab, a non-breaking
            // space, two stars, upper case.
            "<?php\n//\x0B@mago-ignore analysis:a\n// \u{a0}@mago-ignore analysis:b\n/*\n ** @mago-ignore analysis:c */\n// @MAGO-IGNORE analysis:d\n",
            // A heredoc is not a comment; a comment after an attribute is.
            "<?php\n$a = <<<EOT\n// @mago-ignore analysis:a\nEOT;\n#[\\Deprecated] // @mago-ignore analysis:b\nfunction g(): void {}\n",
        ];
        let mut total = 0;
        for source in probes {
            let arena = LocalArena::new();
            let file = File::ephemeral(
                Cow::Borrowed(b"a.php"),
                Cow::Owned(source.as_bytes().to_vec()),
            );
            let program = parse_file(&arena, &file);
            let magos: Vec<usize> = Pragma::extract(
                &arena,
                &file,
                program.trivia.as_slice(),
                &["analysis", "analyzer", "analyser", "lint", "linter"],
            )
            .iter()
            .map(|pragma| pragma.span.start_offset() as usize)
            .collect();
            assert_eq!(pragma_offsets(file.id, &file.contents), magos, "{source}");
            total += magos.len();
        }
        // The fixture's seven, two with CRLF, three with tabs and a form
        // feed, none Mago does not read, one after an attribute.
        assert_eq!(total, 13);
    }
}
