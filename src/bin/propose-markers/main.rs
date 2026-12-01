#![forbid(unsafe_code)]

// Helps write the truth.txt of a case. It paints marker lines and does not decide them: a person
// says where the spans are and this fills in the columns. Nothing here judges its own output.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use linejudge::truth::Marks;
use linejudge::truth::{COMMENT_MARKS, STRING_MARKS};

const USAGE: &str = r#"propose-markers <spec>

    Run from the root of this repository, it writes the truth.txt of every case the spec names.
    A truth.txt carries one marker line under a copy of each source line, saying of every byte
    whether it is inside a string, inside a comment, part of a tag that bounds another language,
    or none of those. You say where the spans and the tags are; this only fills in the columns,
    so read what it wrote before believing it. 'cargo test' then refuses a truth that does not
    match its input.

    Case 1070 is a worked example. Its first line is

        /* block */ // trailing

    which holds two comments, so its spec is

        == 1070
        1 C /*| block |*/
        1 C //| trailing

    In case 1070, on line 1, there is a comment that the symbol /* opens and the symbol */
    closes, and another that // opens and nothing closes, so it runs to the end of the line.
    The first bar ends the opening symbol, the second begins the closing one; with no second
    bar the span runs to the end of the line, and a closing bar at the very end, like \|"|,
    bounds the span without a closing symbol. What comes out is

        /* block */ // trailing
        CCcccccccUU CCccccccccc

    where C and U mark the bytes of a comment's opening and closing symbols and c the bytes
    between them, S Z and s say the same about a string, a dot is a byte that belongs to no
    span, and a space stays a space.

    A span that crosses lines is one row naming its whole range, with ' ... ' standing for the
    lines between, which need nothing said about them:

        3-5 C /*| ... |*/

    A tag that opens a stretch of another language is a row of kind >, the language in
    parentheses, and the tag that closes it a row of kind <; the same parentheses on an S or C
    row label the span itself as the region, a doc comment read as Markdown being the one in the
    corpus:

        2 > (JavaScript) <SCRIPT>
        5 < </SCRIPT>
        1 C (Markdown optional rust-doc-comment) ///| A documented function.

    A region that is fair to count either way says so with the word optional and the name of the
    reading a counter answers, `rust-doc-comment` rather than `Markdown`, since one counter can
    read a Rust doc comment as Markdown and not a Java one.

    A tag written over several lines has a > row on each of them, and each line names the
    language once: the same language on every line is one tag opening one region. A tag written
    as < and a name runs to the > that ends it, and every line up to there has to carry a > row
    naming that same language, or the truth is refused when it is read. The name of each
    attribute and its = sign are bytes of the tag too, so a line holding only attributes stays
    inside the tag:

        1 > (SCSS) <style
        2 > (SCSS) lang=
        2 S "|scss|"
        3 > (SCSS) scoped
        4 > (SCSS) >

    Tags nest, and every line belongs to the innermost of them, so a php file whose page holds a
    script is written as two pairs one inside the other:

        2 > (HTML) ?>
        4 > (JavaScript) <script>
        7 < </script>
        9 < <?php

    Lines are numbered from 1 and a line no row names comes out as all dots, which is what a
    line of plain code is. Rows touching one line are written in the order they sit on it, and
    each is searched for after the previous one ends. A text that is still ambiguous is refused,
    and the refusal is answered by writing @2 right after it for the second occurrence: at the
    end of a one-line row, or after the opener or closer of a span that crosses lines, like
    /*@1| ... |*/@2.
"#;

const BYTE_ORDER_MARK: char = '\u{feff}';
const OPTIONAL_WORD: &str = "optional";

enum Item {
    Span {
        from: usize,
        to: usize,
        marks: Marks,
        label: Option<String>,
        opener: String,
        opener_occurrence: Option<usize>,
        interior: String,
        closer: Option<String>,
        occurrence: Option<usize>,
    },
    Tag {
        line: usize,
        kind: char,
        label: Option<String>,
        text: String,
        occurrence: Option<usize>,
    },
}

fn main() -> ExitCode {
    let Some(spec_path) = env::args().nth(1).filter(|arg| !arg.starts_with('-')) else {
        eprintln!("{USAGE}");
        return ExitCode::FAILURE;
    };
    match run(&spec_path) {
        Ok(written) => {
            println!("{written} truths written");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

fn run(spec_path: &str) -> Result<usize, String> {
    let spec = fs::read_to_string(spec_path).map_err(|e| format!("{spec_path}: {e}"))?;
    let cases = parse_spec(&spec)?;
    for (id, items) in &cases {
        write_truth(id, items)?;
    }
    Ok(cases.len())
}

fn parse_spec(spec: &str) -> Result<Vec<(String, Vec<Item>)>, String> {
    let mut cases: Vec<(String, Vec<Item>)> = Vec::new();
    let mut id = String::new();
    let mut items: Vec<Item> = Vec::new();

    for row in spec.lines().chain(std::iter::once("==")) {
        let row = row.trim_end();
        if row.starts_with("//") || row.is_empty() {
            continue;
        }
        if let Some(next) = row.strip_prefix("==") {
            if !id.is_empty() {
                cases.push((std::mem::take(&mut id), std::mem::take(&mut items)));
            }
            id = next.trim().to_string();
            continue;
        }
        items.push(parse_row(row).map_err(|e| format!("{id}: {e}"))?);
    }
    Ok(cases)
}

fn parse_row(row: &str) -> Result<Item, String> {
    let (range, rest) = row.split_once(' ').ok_or_else(|| format!("[{row}] names nothing"))?;
    let (from, to) = match range.split_once('-') {
        Some((from, to)) => (parse_line(from)?, parse_line(to)?),
        None => (parse_line(range)?, parse_line(range)?),
    };
    let (kind, rest) = rest.split_once(' ').ok_or_else(|| format!("[{row}] has no text"))?;
    let (label, text) = split_label(rest.trim_start())?;
    let (text, occurrence) = split_occurrence(text);

    let marks = match kind {
        "S" => STRING_MARKS,
        "C" => COMMENT_MARKS,
        ">" | "<" => {
            if from != to {
                return Err(format!("[{row}] gives a tag a range, and a tag row is one line"));
            }
            let kind = match kind {
                "<" => '<',
                _ => '>',
            };
            return Ok(Item::Tag { line: from, kind, label, text: text.to_string(), occurrence });
        }
        _ => return Err(format!("[{kind}] is not S, C, > or <")),
    };

    let mut parts = text.split('|');
    let (opener, opener_occurrence) = split_occurrence(parts.next().unwrap_or_default());
    let Some(interior) = parts.next() else {
        return Err(format!("[{text}] has no bar after its opening symbol"));
    };
    let closer = parts.next().map(str::to_string);
    if parts.next().is_some() {
        return Err(format!("[{text}] holds more bars than a span can mean"));
    }
    if from == to && opener_occurrence.is_some() {
        return Err(format!("[{row}] is one line, so an occurrence goes at the end of the row"));
    }
    if from != to && interior.trim() != "..." {
        return Err(format!("[{text}] crosses lines, so its middle is written ' ... '"));
    }
    if from != to && closer.is_none() && occurrence.is_some() {
        return Err(format!(
            "[{row}] has no closing symbol, so an occurrence goes after the opener"
        ));
    }
    Ok(Item::Span {
        from,
        to,
        marks,
        label,
        opener: opener.to_string(),
        opener_occurrence,
        interior: interior.to_string(),
        closer,
        occurrence,
    })
}

fn parse_line(text: &str) -> Result<usize, String> {
    text.parse().map_err(|_| format!("[{text}] is no line number"))
}

fn split_label(text: &str) -> Result<(Option<String>, &str), String> {
    let Some(inside) = text.strip_prefix('(') else { return Ok((None, text)) };
    let Some(end) = inside.find(')') else { return Ok((None, text)) };
    let named = &inside[..end];
    if named.contains('|') {
        return Ok((None, text));
    }
    let named = named.trim();
    let label = match named.rsplit_once(OPTIONAL_WORD) {
        Some((_, reading)) if reading.trim().is_empty() => {
            return Err(format!(
                "[{named}] says {OPTIONAL_WORD} and does not name the reading, such as \
                 (HTML optional vue-template)"
            ));
        }
        Some((language, reading)) => {
            format!("{} ({OPTIONAL_WORD} {})", language.trim(), reading.trim())
        }
        None => named.to_string(),
    };
    Ok((Some(label), inside[end + 1..].trim_start()))
}

fn split_occurrence(text: &str) -> (&str, Option<usize>) {
    let Some(at) = text.rfind('@') else { return (text, None) };
    match text[at + 1..].parse::<usize>() {
        Ok(number) if number > 0 => (&text[..at], Some(number)),
        _ => (text, None),
    }
}

fn write_truth(id: &str, items: &[Item]) -> Result<(), String> {
    let dir = find_case(id)?;
    let input = fs::read_dir(&dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| path.file_name().is_some_and(|n| n.to_string_lossy().starts_with("input.")))
        .ok_or_else(|| format!("{id} has no input"))?;
    let text = fs::read_to_string(&input).map_err(|e| format!("{}: {e}", input.display()))?;
    let truth = propose_for(id, items, &text)?;
    fs::write(dir.join("truth.txt"), truth).map_err(|e| format!("{id}: {e}"))
}

// A byte order mark is no byte of the first line, so it gets no column, but the copy keeps it, as
// `Truth::read` requires.
fn propose_for(id: &str, items: &[Item], text: &str) -> Result<String, String> {
    let (mark, text) = match text.strip_prefix(BYTE_ORDER_MARK) {
        Some(rest) => (BYTE_ORDER_MARK.to_string(), rest),
        None => (String::new(), text),
    };
    Ok(mark + &build_truth(id, items, &text.lines().collect::<Vec<&str>>())?)
}

fn build_truth(id: &str, items: &[Item], sources: &[&str]) -> Result<String, String> {
    let mut markers: Vec<Vec<u8>> = sources
        .iter()
        .map(|line| {
            line.bytes().map(|byte| if byte.is_ascii_whitespace() { byte } else { b'.' }).collect()
        })
        .collect();
    let mut lone: BTreeMap<usize, u8> = BTreeMap::new();
    let mut labels: BTreeMap<usize, String> = BTreeMap::new();
    let mut cursors: BTreeMap<usize, usize> = BTreeMap::new();

    for item in items {
        paint(id, item, sources, &mut markers, &mut lone, &mut labels, &mut cursors)?;
    }

    let mut out = String::new();
    for (index, source) in sources.iter().enumerate() {
        out.push_str(source);
        out.push('\n');
        let mut marker = if source.is_empty() {
            lone.get(&index).map(|byte| (*byte as char).to_string()).unwrap_or_default()
        } else {
            String::from_utf8(markers[index].clone()).map_err(|e| format!("{id}: {e}"))?
        };
        if let Some(label) = labels.get(&index) {
            marker.push(' ');
            marker.push_str(label);
        }
        if !marker.is_empty() {
            out.push_str(&marker);
            out.push('\n');
        }
    }
    Ok(out)
}

fn paint(
    id: &str,
    item: &Item,
    sources: &[&str],
    markers: &mut [Vec<u8>],
    lone: &mut BTreeMap<usize, u8>,
    labels: &mut BTreeMap<usize, String>,
    cursors: &mut BTreeMap<usize, usize>,
) -> Result<(), String> {
    match item {
        Item::Tag { line, kind, label, text, occurrence } => {
            let index = line - 1;
            let at = find_text(id, sources, index, text, *occurrence, cursors)?;
            for offset in 0..text.len() {
                markers[index][at + offset] = *kind as u8;
            }
            note_label(id, labels, index, label)?;
            Ok(())
        }
        Item::Span {
            from,
            to,
            marks,
            label,
            opener,
            opener_occurrence,
            interior,
            closer,
            occurrence,
        } => {
            let opens = marks.opener as u8;
            let inside = marks.interior as u8;
            let closes = marks.closer as u8;
            let first = from - 1;
            let last = to - 1;
            if from == to {
                let text = format!("{opener}{interior}{}", closer.as_deref().unwrap_or_default());
                let at = find_text(id, sources, first, &text, *occurrence, cursors)?;
                paint_run(&mut markers[first][at..at + text.len()], inside);
                paint_run(&mut markers[first][at..at + opener.len()], opens);
                let closer_len = closer.as_deref().unwrap_or_default().len();
                paint_run(&mut markers[first][at + text.len() - closer_len..at + text.len()], closes);
                if closer.is_none() {
                    paint_run(&mut markers[first][at + opener.len()..], inside);
                }
                note_label(id, labels, first, label)?;
                return Ok(());
            }
            let at = find_text(id, sources, first, opener, *opener_occurrence, cursors)?;
            paint_run(&mut markers[first][at..], inside);
            paint_run(&mut markers[first][at..at + opener.len()], opens);
            cursors.insert(first, sources[first].len());
            for index in first + 1..last {
                if sources[index].is_empty() {
                    lone.insert(index, inside);
                } else {
                    paint_run(&mut markers[index], inside);
                }
            }
            match closer {
                Some(closing) => {
                    let at = find_text(id, sources, last, closing, *occurrence, cursors)?;
                    paint_run(&mut markers[last][..at], inside);
                    paint_run(&mut markers[last][at..at + closing.len()], closes);
                }
                None => {
                    if sources[last].is_empty() {
                        lone.insert(last, inside);
                    } else {
                        paint_run(&mut markers[last], inside);
                    }
                }
            }
            note_label(id, labels, first, label)?;
            Ok(())
        }
    }
}

fn paint_run(run: &mut [u8], mark: u8) {
    for byte in run {
        *byte = mark;
    }
}

fn note_label(
    id: &str,
    labels: &mut BTreeMap<usize, String>,
    index: usize,
    label: &Option<String>,
) -> Result<(), String> {
    let Some(label) = label else { return Ok(()) };
    if labels.insert(index, label.clone()).is_some() {
        return Err(format!("{id} line {}: two labels on one line", index + 1));
    }
    Ok(())
}

// Refuses an ambiguous text instead of guessing. Knowing which occurrence is the span would take
// knowing the language, but counting them and demanding an @2 does not.
fn find_text(
    id: &str,
    sources: &[&str],
    index: usize,
    text: &str,
    occurrence: Option<usize>,
    cursors: &mut BTreeMap<usize, usize>,
) -> Result<usize, String> {
    let source = sources
        .get(index)
        .ok_or_else(|| format!("{id} line {}: the input has no such line", index + 1))?;
    if text.is_empty() {
        return Err(format!("{id} line {}: an empty text", index + 1));
    }
    let cursor = *cursors.get(&index).unwrap_or(&0);
    let hits: Vec<usize> =
        source[cursor..].match_indices(text).map(|(at, _)| cursor + at).collect();
    let chosen = match (hits.len(), occurrence) {
        (0, _) => {
            return Err(format!("{id} line {}: [{text}] is not in it past column {cursor}", index + 1));
        }
        (1, None) => hits[0],
        (found, None) => {
            return Err(format!(
                "{id} line {}: [{text}] is there {found} times, write @2 right after it",
                index + 1
            ));
        }
        (found, Some(wanted)) if wanted <= found => hits[wanted - 1],
        (found, Some(wanted)) => {
            return Err(format!(
                "{id} line {}: [{text}] is asked for as @{wanted} and is there {found} times",
                index + 1
            ));
        }
    };
    cursors.insert(index, chosen + text.len());
    Ok(chosen)
}

fn find_case(id: &str) -> Result<PathBuf, String> {
    let groups = fs::read_dir("cases").map_err(|e| format!("cases: {e}"))?;
    for group in groups.flatten() {
        let Ok(entries) = fs::read_dir(group.path()) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(&format!("{id}-")) {
                return Ok(entry.path());
            }
        }
    }
    Err(format!("no case starts with {id}-"))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use linejudge::truth::Truth;

    use super::*;

    // One file holding every shape at once, which covers the interactions the single-shape tests
    // below cannot see. It is not a case and the corpus never touches it, so correcting a case by
    // hand cannot break a test of this tool.
    #[test]
    fn the_golden_fixture_is_painted_byte_for_byte_and_the_reader_accepts_what_came_out() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/proposer");
        let read = |name: &str| {
            fs::read_to_string(dir.join(name))
                .unwrap_or_else(|e| panic!("{name}: {e}"))
                .replace("\r\n", "\n")
        };
        let input = read("input.html");
        let spec = read("spec.txt");

        let cases = parse_spec(&spec).unwrap();
        assert_eq!(cases.len(), 1, "the fixture spec names one case");
        let painted =
            build_truth("the golden", &cases[0].1, &input.lines().collect::<Vec<&str>>()).unwrap();
        if env::var("LINEJUDGE_UPDATE_GOLDEN").is_ok() {
            fs::write(dir.join("truth.txt"), &painted).unwrap_or_else(|e| panic!("truth.txt: {e}"));
        }
        let golden = read("truth.txt");
        assert_eq!(painted, golden);

        let truth = Truth::read(&golden, &input).unwrap_or_else(|f| panic!("{f:?}"));
        let language = |at: usize| {
            truth.lines[at].regions.last().map(|claim| claim.language.as_str())
        };
        assert_eq!(language(3), None, "the tag line stays with the page");
        assert_eq!(language(4), Some("TypeScript"));
        assert_eq!(language(5), Some("Markdown"), "the labeled doc block nests inside the script");
        assert_eq!(language(10), Some("TypeScript"));
        assert_eq!(language(15), None, "and so does the closing tag line");
        assert_eq!(language(17), Some("SCSS"));
        assert_eq!(language(19), None);
    }

    #[test]
    fn the_cases_readme_quotes_this_help_word_for_word() {
        let readme =
            fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("cases/README.md"))
                .unwrap_or_else(|e| panic!("cases/README.md: {e}"))
                .replace("\r\n", "\n");
        assert!(
            readme.contains(USAGE),
            "cases/README.md no longer quotes the propose-markers help exactly; paste the current \
             help into its fenced block"
        );
    }

    #[test]
    fn two_spans_on_one_line_are_painted_in_the_order_they_sit_on_it() {
        let truth = propose(&["/* block */ // trailing"], &["1 C /*| block |*/", "1 C //| trailing"]);
        assert_eq!(truth, "/* block */ // trailing\nCCcccccccUU CCccccccccc\n");
    }

    #[test]
    fn a_span_with_no_closing_bar_runs_to_the_end_of_the_line() {
        let truth = propose(&["x = 1; // a note"], &["1 C //| a note"]);
        assert_eq!(truth, "x = 1; // a note\n. . .. CCccccccc\n");
    }

    #[test]
    fn a_closing_bar_at_the_very_end_bounds_a_span_that_has_no_closing_symbol() {
        let truth = propose(&["(def q \\\")"], &["1 S \\|\"|"]);
        assert_eq!(truth, "(def q \\\")\n.... . Ss.\n");
    }

    #[test]
    fn an_unclosed_crossing_span_still_marks_an_empty_line_it_ends_on() {
        let source = ["// spliced onto nothing \\", "", "int x = 1;"];
        let truth = propose(&source, &["1-2 C //| ..."]);
        assert_eq!(
            truth,
            "// spliced onto nothing \\\nCCccccccccccccccccccccccc\n\nc\nint x = 1;\n... . . ..\n"
        );
    }

    #[test]
    fn a_crossing_span_owns_the_lines_between_its_symbols_whole() {
        let source = ["value = \"\"\"", "first", "", "third", "\"\"\"", "print(value)"];
        let truth = propose(&source, &["1-5 S \"\"\"| ... |\"\"\""]);
        assert_eq!(
            truth,
            "value = \"\"\"\n..... . SSS\nfirst\nsssss\n\ns\nthird\nsssss\n\"\"\"\nZZZ\n\
             print(value)\n............\n"
        );
    }

    #[test]
    fn a_tag_pair_is_marked_and_the_language_is_written_after_the_columns() {
        let source = ["<script>", "var x = 1;", "</script>"];
        let truth = propose(&source, &["1 > (JavaScript) <script>", "3 < </script>"]);
        assert_eq!(
            truth,
            "<script>\n>>>>>>>> JavaScript\nvar x = 1;\n... . . ..\n</script>\n<<<<<<<<<\n"
        );
    }

    #[test]
    fn a_tag_that_spans_lines_keeps_its_attribute_string_and_names_its_language_on_both_rows() {
        let source = ["<script", "  type=\"text/javascript\">", "</script>"];
        let spec = [
            "1 > (JavaScript) <script",
            "2 > (JavaScript) type=",
            "2 S \"|text/javascript|\"",
            "2 > >",
            "3 < </script>",
        ];
        let truth = propose(&source, &spec);
        assert_eq!(
            truth,
            "<script\n>>>>>>> JavaScript\n  type=\"text/javascript\">\n\
             \x20 >>>>>SsssssssssssssssZ> JavaScript\n</script>\n<<<<<<<<<\n"
        );
    }

    #[test]
    fn a_label_on_a_span_row_names_the_region_that_span_carries() {
        let spec = ["1 C (Markdown optional rust-doc-comment) ///| a doc line"];
        let truth = propose(&["/// a doc line"], &spec);
        assert_eq!(truth, "/// a doc line\nCCCccccccccccc Markdown (optional rust-doc-comment)\n");

        let unnamed = parse_row("1 C (Markdown optional) ///| a doc line")
            .err()
            .unwrap_or_else(|| panic!("a label with no reading was read anyway"));
        assert!(unnamed.contains("does not name the reading"), "{unnamed}");
    }

    // 6400's second line, where the closer is there twice: once ending the comment above and once
    // inside the '*/*' whose second half reopens it; and 1215's first line, where the opener is
    // there twice because a nested opener shares the middle slash of '/*/*/'.
    #[test]
    fn a_text_that_is_there_twice_is_refused_until_an_occurrence_is_named() {
        let source = ["int w = 8; /* tail", "*/ int z = 9; */* int y = 10;"];
        let refused = refuse(&source, &["1-2 C /*| ... |*/"]);
        assert!(refused.contains("write @2 right after it"), "{refused}");
        let truth = propose(&source, &["1-2 C /*| ... |*/@1"]);
        assert_eq!(
            truth,
            "int w = 8; /* tail\n... . . .. CCccccc\n*/ int z = 9; */* int y = 10;\n\
             UU ... . . .. ... ... . . ...\n"
        );

        let nested = ["/*/*/", "*/", "let x = 1;", "*/", "let y = 2;"];
        let refused = refuse(&nested, &["1-4 C /*| ... |*/"]);
        assert!(refused.contains("write @2 right after it"), "{refused}");
        let truth = propose(&nested, &["1-4 C /*@1| ... |*/"]);
        let hand_written = fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join(
                "cases/1000-comments/1215-nesting_openers_sharing_bytes_with_closers/truth.txt",
            ),
        )
        .unwrap()
        .replace("\r\n", "\n");
        assert_eq!(truth, hand_written);
    }

    #[test]
    fn a_row_the_grammar_does_not_allow_is_refused_with_what_is_wrong() {
        let refused = refuse(&["x = 1"], &["1 X //| nope"]);
        assert!(refused.contains("is not S, C, > or <"), "{refused}");
        let refused = refuse(&["x = 1"], &["1 C no bars here"]);
        assert!(refused.contains("no bar after its opening symbol"), "{refused}");
        let refused = refuse(&["x = 1", "y = 2"], &["1-2 C /*| middle |*/"]);
        assert!(refused.contains("' ... '"), "{refused}");
        let refused = refuse(&["<script>"], &["1-2 > (CSS) <script>"]);
        assert!(refused.contains("a tag row is one line"), "{refused}");
        let refused = refuse(&["/* a */ /* b */"], &["1 C /*@1| a |*/"]);
        assert!(refused.contains("is one line, so an occurrence goes at the end"), "{refused}");
        let refused = refuse(&["// a // b \\", "still"], &["1-2 C //| ...@1"]);
        assert!(refused.contains("has no closing symbol"), "{refused}");
    }

    #[test]
    fn a_byte_order_mark_stays_on_the_copy_and_gets_no_column() {
        let input = "\u{feff}// a\nint x;\n";
        let truth = propose_for("a test", &parse(&["1 C //| a"]), input).unwrap();
        assert_eq!(truth, "\u{feff}// a\nCCcc\nint x;\n... ..\n");
        Truth::read(&truth, input).unwrap_or_else(|f| panic!("{f:?}"));
    }

    fn propose(sources: &[&str], spec: &[&str]) -> String {
        build_truth("a test", &parse(spec), sources).unwrap()
    }

    fn refuse(sources: &[&str], spec: &[&str]) -> String {
        let items = match spec.iter().map(|row| parse_row(row)).collect::<Result<Vec<_>, _>>() {
            Ok(items) => items,
            Err(refused) => return refused,
        };
        build_truth("a test", &items, sources).unwrap_err()
    }

    fn parse(spec: &[&str]) -> Vec<Item> {
        spec.iter().map(|row| parse_row(row).unwrap()).collect()
    }
}
