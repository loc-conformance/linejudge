//! The hand-verified strings and comments of one case, as its `truth.txt` writes them.
//!
//! Under a copy of every source line comes one marker character per character: `S` `s` `Z` for a
//! string's opening symbol, its bytes and its closing symbol, `C` `c` `U` for a comment's, and `.`
//! for a byte in neither. Whitespace outside a span stays as it is, and a blank line a span runs
//! across carries a lone `s` or `c`. A byte order mark that opens the input stays on the copy of the
//! first line and gets no marker.
//!
//! A tag opening a stretch of another language is marked `>` and the tag closing it `<`, with the
//! language written past the markers of every line the opening tag covers. A region with no tag of
//! its own is named where its span opens. Which lines belong to a region is worked out here and
//! never declared.

use crate::faults::Faults;

// A form feed is whitespace, as the deriver reads it, so it stays as it is under its own line.
const ALPHABET: &str = "SsZCcU.>< \t\x0c";
// An encoding signature, not text. The copy of the first line keeps it so that an input that loses
// it fails, but the line is judged by what comes after it.
const BYTE_ORDER_MARK: char = '\u{feff}';
/// The three characters that mark a comment.
pub const COMMENT_MARKS: Marks = Marks { name: "comment", opener: 'C', interior: 'c', closer: 'U' };
const KINDS: [Marks; 2] = [STRING_MARKS, COMMENT_MARKS];
const OPTIONAL_WORD: &str = "optional";
/// Marks a character that is in neither a string nor a comment.
pub const RESIDUE: char = '.';
/// The three characters that mark a string.
pub const STRING_MARKS: Marks = Marks { name: "string", opener: 'S', interior: 's', closer: 'Z' };
/// Marks the tag that closes a stretch of another language.
pub const TAG_CLOSES: char = '<';
/// Marks the tag that opens a stretch of another language.
pub const TAG_OPENS: char = '>';

/// One case's `truth.txt`, already read.
#[derive(Debug)]
pub struct Truth {
    /// One entry per line of the input, in order from the first.
    pub lines: Vec<TruthLine>,
}

impl Truth {
    /// Reads the marker file against the input it describes. The copies of the source inside
    /// `truth.txt` are there so an input edited without its markers fails loudly.
    pub fn read(marked: &str, input: &str) -> Result<Truth, Faults> {
        let mut faults = Vec::new();
        let (input, signed) = strip_byte_order_mark(input);
        let (marked, copied) = strip_byte_order_mark(marked);
        if signed != copied {
            let (has, lacks) = match signed {
                true => ("the input", "the copy of the first line"),
                false => ("the copy of the first line", "the input"),
            };
            faults.push(format!(
                "{has} starts with a byte order mark and {lacks} does not, though the two look the \
                 same on screen"
            ));
            return Err(faults.into());
        }
        let mut lines = Vec::new();
        let mut rows = marked.lines().peekable();

        for source in input.lines() {
            let Some(copy) = rows.next() else {
                faults.push("the truth ends before its input does".to_string());
                return Err(faults.into());
            };
            if copy != source {
                faults.push(format!("a copy differs from the input: [{source}] against [{copy}]"));
                return Err(faults.into());
            }
            if !source.is_ascii() {
                faults.push(format!(
                    "[{source}] holds a character above ASCII, and a case input has to be ASCII: \
                     markers are written one to a byte and read one to a character, and the two \
                     agree only there"
                ));
                return Err(faults.into());
            }
            if source.is_empty() {
                let inside =
                    |row: &str| KINDS.iter().any(|marks| row == marks.interior.to_string());
                let marker = match rows.peek().is_some_and(|row| inside(row)) {
                    true => rows.next().unwrap_or_default().to_string(),
                    false => String::new(),
                };
                lines.push(RawLine { source: source.to_string(), marker, label: None });
                continue;
            }
            let Some(row) = rows.next() else {
                faults.push(format!("no marker line under [{source}]"));
                return Err(faults.into());
            };
            match split_marker(row, source) {
                Ok((marker, label)) => {
                    lines.push(RawLine { source: source.to_string(), marker, label })
                }
                Err(message) => faults.push(message),
            }
        }
        if let Some(extra) = rows.next() {
            faults.push(format!("the truth holds [{extra}] past the end of its input"));
        }
        // A marker that did not parse leaves no line behind, so the walk below would be reading
        // one file's markers against another file's lines.
        if faults.is_empty() {
            check_span_structure(&lines, &mut faults);
            check_element_tags_reach_their_end(&lines, &mut faults);
        }
        if !faults.is_empty() {
            return Err(faults.into());
        }

        let regions = assign_regions(&lines)?;
        Ok(Truth {
            lines: lines
                .into_iter()
                .zip(regions)
                .map(|(raw, regions)| TruthLine {
                    source: raw.source,
                    marker: raw.marker,
                    regions,
                })
                .collect(),
        })
    }

    // The questions a dialect has to have answered before this file's answer can be worked out.
    pub(crate) fn find_optional_readings(&self) -> Vec<&str> {
        let mut found: Vec<&str> = self
            .lines
            .iter()
            .flat_map(|line| line.regions.iter())
            .filter_map(|claim| claim.reading.as_deref())
            .collect();
        found.sort_unstable();
        found.dedup();
        found
    }
}

/// One line of the input beside the markers under it.
#[derive(Debug)]
pub struct TruthLine {
    /// The line itself. The rules need to know whether a character is a letter or a space, which
    /// the marker does not say: it says only which string or comment the character belongs to.
    pub source: String,
    /// One character per character of the source, from the alphabet this module describes.
    pub marker: String,
    /// Every region this line is inside, the outermost first. A counter that does not count an
    /// optional region on its own still needs the region around it, so the whole stack is kept.
    pub regions: Vec<RegionClaim>,
}

impl TruthLine {
    /// The line cut where what covers it changes, keeping every character of the source, so a
    /// report can paint the line without reading the alphabet itself.
    ///
    /// Walked by character rather than by byte, which lines up with the markers only because a
    /// case input is ASCII.
    pub fn cut_into_stretches(&self) -> Vec<(Covering, String)> {
        let marks: Vec<char> = self.marker.chars().collect();
        let mut stretches: Vec<(Covering, String)> = Vec::new();
        for (at, letter) in self.source.chars().enumerate() {
            let covering = Covering::of(marks.get(at).copied().unwrap_or(RESIDUE));
            match stretches.last_mut() {
                Some((last, text)) if *last == covering => text.push(letter),
                _ => stretches.push((covering, letter.to_string())),
            }
        }
        stretches
    }

    // The innermost region this counter counts on its own, `counted_readings` naming the readings
    // it does count. A counter that leaves one out gives the line to the region around it.
    pub(crate) fn find_region(&self, counted_readings: &[&str]) -> Option<&RegionClaim> {
        self.regions.iter().rev().find(|claim| match &claim.reading {
            None => true,
            Some(reading) => counted_readings.contains(&reading.as_str()),
        })
    }
}

/// What covers one stretch of a line, as the marks under it say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Covering {
    /// A comment, symbols included.
    Comment,
    /// A string, symbols included.
    String,
    /// A tag that opens or closes a stretch of another language.
    Tag,
    /// Neither, which is what the rules call the residue of a line.
    Residue,
}

impl Covering {
    /// What one marker character says about the byte under it.
    pub fn of(mark: char) -> Covering {
        match mark {
            _ if STRING_MARKS.owns(mark) => Covering::String,
            _ if COMMENT_MARKS.owns(mark) => Covering::Comment,
            TAG_OPENS | TAG_CLOSES => Covering::Tag,
            _ => Covering::Residue,
        }
    }
}

/// A stretch of one language inside the case, as one of its lines sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegionClaim {
    /// Named as a counter names it, so `JavaScript` rather than `js`.
    pub language: String,
    /// The reading under which this stretch counts as a language of its own, and `None` where that
    /// is not in question. It names the question, `rust-doc-comment` rather than `Markdown`.
    pub reading: Option<String>,
}

/// The three marker characters of one kind of span, so that whoever writes a marker line and
/// whoever reads it take the alphabet from the same place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Marks {
    /// What to call this kind in a refusal, `string` or `comment`.
    pub name: &'static str,
    /// Marks the opening symbol, `S` or `C`.
    pub opener: char,
    /// Marks the bytes between the symbols, `s` or `c`.
    pub interior: char,
    /// Marks the closing symbol, `Z` or `U`.
    pub closer: char,
}

impl Marks {
    /// Whether this mark is one of the three.
    pub fn owns(&self, mark: char) -> bool {
        self.find_role(mark).is_some()
    }

    fn find_role(&self, mark: char) -> Option<Role> {
        match mark {
            _ if mark == self.opener => Some(Role::Opens),
            _ if mark == self.interior => Some(Role::Inside),
            _ if mark == self.closer => Some(Role::Closes),
            _ => None,
        }
    }
}

struct RawLine {
    source: String,
    marker: String,
    label: Option<RegionClaim>,
}

enum Role {
    Opens,
    Inside,
    Closes,
}

fn strip_byte_order_mark(text: &str) -> (&str, bool) {
    match text.strip_prefix(BYTE_ORDER_MARK) {
        Some(rest) => (rest, true),
        None => (text, false),
    }
}

fn split_marker(row: &str, source: &str) -> Result<(String, Option<RegionClaim>), String> {
    let width = source.chars().count();
    let marker: String = row.chars().take(width).collect();
    if marker.chars().count() < width {
        return Err(format!("the marker under [{source}] is not as long as it"));
    }
    if let Some(wrong) = marker.chars().find(|ch| !ALPHABET.contains(*ch)) {
        return Err(format!("'{wrong}' under [{source}] is not on the alphabet"));
    }
    let excess: String = row.chars().skip(width).collect();
    if excess.is_empty() {
        return Ok((marker, None));
    }
    if !excess.starts_with(' ') {
        return Err(format!("the marker under [{source}] runs past the end of the line"));
    }
    // Trailing whitespace is the one thing that lands past the columns without anybody typing it,
    // and it is invisible in the file, so it is named rather than reported as an empty label.
    if excess.trim().is_empty() {
        return Err(format!("the marker under [{source}] ends in trailing whitespace"));
    }
    let opens_a_span = marker.chars().any(|ch| find_marks_of_opener(ch).is_some());
    if !marker.contains(TAG_OPENS) && !opens_a_span {
        return Err(format!("[{}] labels a line that opens no tag and no span", excess.trim()));
    }
    let named = excess.trim();
    let (language, reading) = split_reading_off(named)?;
    if language.is_empty() || !language.chars().next().is_some_and(char::is_alphanumeric) {
        return Err(format!("[{named}] does not name a language"));
    }
    Ok((marker, Some(RegionClaim { language: language.to_string(), reading })))
}

// A line comment has no closing symbol, so a span can also end simply by running out of its own
// marks. That leaves one mistake worth refusing: the bytes or the closer of a span nothing opened.
fn check_span_structure(lines: &[RawLine], faults: &mut Vec<String>) {
    let mut open: Option<Marks> = None;
    for line in lines {
        if let Some(marks) = open
            && !line.marker.starts_with([marks.interior, marks.closer])
        {
            open = None;
        }
        let source = &line.source;
        let mut marker = line.marker.chars().peekable();
        while let Some(mark) = marker.next() {
            while marker.peek() == Some(&mark) {
                marker.next();
            }
            let found =
                KINDS.into_iter().find_map(|marks| marks.find_role(mark).map(|role| (marks, role)));
            let Some((marks, role)) = found else {
                open = None;
                continue;
            };
            match (role, open) {
                (Role::Opens, _) => open = Some(marks),
                (Role::Closes, Some(already)) if already == marks => open = None,
                (Role::Closes, _) => {
                    faults.push(format!("[{source}] closes a {} where none is open", marks.name))
                }
                (Role::Inside, Some(already)) if already == marks => {}
                (Role::Inside, _) => faults.push(format!(
                    "[{source}] holds the bytes of a {} where none is open",
                    marks.name
                )),
            }
        }
    }
}

// A line of a tag left without its `>` row would otherwise be read as the first line of the region.
fn check_element_tags_reach_their_end(lines: &[RawLine], faults: &mut Vec<String>) {
    let mut unfinished: Option<&RawLine> = None;
    for line in lines {
        let opens = line.marker.contains(TAG_OPENS);
        match unfinished {
            Some(opened) if !opens => {
                faults.push(format!(
                    "[{}] has no > row and the tag that begins at [{}] has not reached its >",
                    line.source, opened.source
                ));
                unfinished = None;
                continue;
            }
            Some(opened) => {
                if let (Some(claim), Some(named)) = (&line.label, &opened.label)
                    && claim.language != named.language
                {
                    faults.push(format!(
                        "[{}] names {} inside the tag that begins at [{}] and names {}",
                        line.source, claim.language, opened.source, named.language
                    ));
                }
            }
            None if opens && begins_an_element_tag(line) => unfinished = Some(line),
            None => {}
        }
        if opens && reaches_the_end_of_a_tag(line) {
            unfinished = None;
        }
    }
}

fn begins_an_element_tag(line: &RawLine) -> bool {
    let mut bytes = read_tag_bytes(line);
    bytes.next() == Some('<') && bytes.next().is_some_and(|byte| byte.is_ascii_alphabetic())
}

fn reaches_the_end_of_a_tag(line: &RawLine) -> bool {
    read_tag_bytes(line).any(|byte| byte == '>')
}

fn read_tag_bytes(line: &RawLine) -> impl Iterator<Item = char> {
    line.source
        .chars()
        .zip(line.marker.chars())
        .filter(|(_, mark)| *mark == TAG_OPENS)
        .map(|(byte, _)| byte)
}

// A label is `HTML`, or `HTML (optional vue-template)` where the language is in question. The
// reading has to be named: a bare `(optional)` would have every dialect answering one question
// for two different ones.
fn split_reading_off(named: &str) -> Result<(&str, Option<String>), String> {
    let Some((language, bracketed)) = named.split_once('(') else { return Ok((named, None)) };
    let Some(inside) = bracketed.strip_suffix(')') else {
        return Err(format!("[{named}] leaves its bracket unclosed"));
    };
    let Some(reading) = inside.trim().strip_prefix(OPTIONAL_WORD) else {
        return Err(format!("[{named}] says something other than {OPTIONAL_WORD} in its bracket"));
    };
    let reading = reading.trim();
    if reading.is_empty() {
        return Err(format!(
            "[{named}] does not name the reading it is optional under, such as \
             (optional vue-template)"
        ));
    }
    Ok((language.trim(), Some(reading.to_string())))
}

// Regions nest, a php page holding markup holding a script, and a line belongs to the innermost
// one. The tags are a stack, and a tag's own lines belong to whatever encloses the tag.
//
// Every line of an opening tag names its language.
// Nothing is worked out from where a line sits: the same language again is the tag above carrying
// on, a different one opens a region inside it, and no language at all is refused.
fn assign_regions(lines: &[RawLine]) -> Result<Vec<Vec<RegionClaim>>, Vec<String>> {
    let mut faults = Vec::new();
    let mut regions: Vec<Vec<RegionClaim>> = lines.iter().map(|_| Vec::new()).collect();

    let mut stack: Vec<RegionClaim> = Vec::new();
    let mut opened_at: Vec<&str> = Vec::new();
    let mut named_above: Option<&RegionClaim> = None;
    for (index, line) in lines.iter().enumerate() {
        let opens = line.marker.contains(TAG_OPENS);
        let closes = line.marker.contains(TAG_CLOSES);
        let mut named_here = None;
        if opens && closes {
            faults.push(format!(
                "[{}] both opens and closes a tag, which is not yet a shape",
                line.source
            ));
        } else if opens {
            match &line.label {
                Some(claim) => {
                    match named_above {
                        Some(above) if above == claim => {}
                        Some(above) if above.language == claim.language => faults.push(format!(
                            "[{}] is part of a tag that calls {} optional on one of its lines but \
                             plain on another",
                            line.source, claim.language
                        )),
                        _ => {
                            stack.push(claim.clone());
                            opened_at.push(&line.source);
                        }
                    }
                    named_here = Some(claim);
                }
                None => faults.push(format!("[{}] opens a tag and names no language", line.source)),
            }
            regions[index] = stack[..stack.len().saturating_sub(1)].to_vec();
        } else if closes {
            if stack.pop().is_none() {
                faults.push(format!("[{}] closes nothing", line.source));
            }
            opened_at.pop();
            regions[index] = stack.clone();
        } else {
            regions[index] = stack.clone();
        }
        named_above = named_here;
    }
    for source in opened_at {
        faults.push(format!("the tag at [{source}] is never closed"));
    }

    claim_labeled_spans(lines, &mut regions, &mut faults);
    if faults.is_empty() { Ok(regions) } else { Err(faults) }
}

// A label on a line that opens a span claims the lines below it that carry on the same span or
// open another with the same symbol, so a `///` block ends where a plain `//` begins.
fn claim_labeled_spans(
    lines: &[RawLine],
    regions: &mut [Vec<RegionClaim>],
    faults: &mut Vec<String>,
) {
    let mut labeled: Vec<bool> = lines.iter().map(|_| false).collect();
    for (index, line) in lines.iter().enumerate() {
        let Some(claim) = &line.label else { continue };
        if line.marker.contains(TAG_OPENS) {
            continue;
        }
        let Some((marks, signature)) = read_last_opener(line) else {
            continue;
        };
        for (at, this) in lines.iter().enumerate().skip(index) {
            let belongs = at == index
                || (is_wholly_covered(this, marks)
                    && (begins_inside(this, marks) || read_opening_bytes(this, marks) == signature));
            if !belongs {
                break;
            }
            if labeled[at] {
                faults.push(format!("the {} label runs into another labeled span", claim.language));
                break;
            }
            regions[at].push(claim.clone());
            labeled[at] = true;
        }
    }
}

fn find_marks_of_opener(mark: char) -> Option<Marks> {
    KINDS.into_iter().find(|marks| marks.opener == mark)
}

fn is_wholly_covered(line: &RawLine, marks: Marks) -> bool {
    !line.marker.is_empty() && line.marker.chars().all(|ch| marks.find_role(ch).is_some())
}

fn begins_inside(line: &RawLine, marks: Marks) -> bool {
    line.marker.starts_with([marks.interior, marks.closer])
}

// Only the last span a line opens can still be open on the next one, so that is the one whose
// label carries over.
fn read_last_opener(line: &RawLine) -> Option<(Marks, String)> {
    let mut last: Option<(Marks, String)> = None;
    let mut running = false;
    for (byte, mark) in line.source.chars().zip(line.marker.chars()) {
        match find_marks_of_opener(mark) {
            Some(marks) => {
                match &mut last {
                    Some((already, bytes)) if running && *already == marks => bytes.push(byte),
                    _ => last = Some((marks, byte.to_string())),
                }
                running = true;
            }
            None => running = false,
        }
    }
    last
}

// The bytes under the first run of opening marks, `///` under `CCC`. What tells a doc comment
// from the plain comment beside it.
fn read_opening_bytes(line: &RawLine, marks: Marks) -> String {
    line.source
        .chars()
        .zip(line.marker.chars())
        .skip_while(|(_, mark)| *mark != marks.opener)
        .take_while(|(_, mark)| *mark == marks.opener)
        .map(|(byte, _)| byte)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_cut_where_what_covers_it_changes_and_keeps_every_character() {
        let input = "a = \"one\"; // two\n";
        let truth = Truth::read("a = \"one\"; // two\n... SsssZ. CCcccc\n", input).unwrap();
        let cut = truth.lines[0].cut_into_stretches();
        let rebuilt: String = cut.iter().map(|(_, text)| text.as_str()).collect();
        assert_eq!(rebuilt, "a = \"one\"; // two");
        let covered: Vec<Covering> = cut.iter().map(|(covering, _)| *covering).collect();
        assert_eq!(
            covered,
            [Covering::Residue, Covering::String, Covering::Residue, Covering::Comment]
        );
    }

    #[test]
    fn a_byte_order_mark_is_kept_in_the_copy_and_left_out_of_the_line_it_opens() {
        let input = "\u{feff}// a\nint x;\n";
        let truth = Truth::read("\u{feff}// a\nCCcc\nint x;\n... ..\n", input).unwrap();
        assert_eq!(truth.lines[0].source, "// a");
        assert_eq!(truth.lines[0].marker, "CCcc");
        assert_eq!(truth.lines[1].source, "int x;");
    }

    #[test]
    fn a_byte_order_mark_on_one_side_only_is_refused_and_named() {
        let refuse = |marked: &str, input: &str| {
            let faults = Truth::read(marked, input).unwrap_err();
            faults.join("\n")
        };
        let lost = refuse("// a\nCCcc\n", "\u{feff}// a\n");
        assert!(lost.contains("the input starts with a byte order mark"), "{lost}");
        let gained = refuse("\u{feff}// a\nCCcc\n", "// a\n");
        let named = "the copy of the first line starts with a byte order mark";
        assert!(gained.contains(named), "{gained}");
    }

    #[test]
    fn a_byte_order_mark_after_the_start_is_refused_as_any_character_above_ascii() {
        let input = "int x;\n\u{feff}// a\n";
        let faults = Truth::read("int x;\n... ..\n\u{feff}// a\nCCcc\n", input).unwrap_err();
        let said = faults.join("\n");
        assert!(said.contains("holds a character above ASCII"), "{said}");
    }

    // A marker shorter than its line is refused when a case is read, so the only way to meet one
    // here is a line with no marker at all, which is every character outside every span.
    #[test]
    fn a_line_with_no_marks_under_it_is_one_stretch_of_residue() {
        let line = TruthLine {
            source: "int x = 1;".to_string(),
            marker: String::new(),
            regions: Vec::new(),
        };
        let cut = line.cut_into_stretches();
        assert_eq!(cut.len(), 1);
        assert_eq!(cut[0], (Covering::Residue, "int x = 1;".to_string()));
    }

    #[test]
    fn a_valid_truth_pairs_every_line_and_derives_its_tagged_region() {
        let input = "<script>\n// inside\n</script>\n<p>x</p>\n";
        let marked = "<script>\n>>>>>>>> JavaScript\n// inside\nCCccccccc\n</script>\n<<<<<<<<<\n\
                      <p>x</p>\n........\n";
        let truth = Truth::read(marked, input).unwrap();
        assert_eq!(truth.lines.len(), 4);
        assert_eq!(truth.lines[1].source, "// inside");
        let claim = &truth.lines[1].regions[0];
        assert_eq!(claim.language, "JavaScript");
        assert_eq!(claim.reading, None, "a tagged region is not in question");
        assert!(truth.lines[0].regions.is_empty(), "the tag line belongs to the parent");
        assert!(truth.lines[2].regions.is_empty());
        assert!(truth.lines[3].regions.is_empty());
    }

    #[test]
    fn a_pair_with_nothing_between_derives_a_region_that_owns_no_line() {
        let input = "<script>\n</script>\n<p>after</p>\n";
        let marked = "<script>\n>>>>>>>> JavaScript\n</script>\n<<<<<<<<<\n<p>after</p>\n............\n";
        let truth = Truth::read(marked, input).unwrap();
        assert!(truth.lines.iter().all(|line| line.regions.is_empty()));
    }

    #[test]
    fn a_labeled_doc_comment_covers_its_own_lines_and_stops_at_a_plain_one() {
        let input = "/// a\n///\n// plain\nfn x() {}\n";
        let marked = "/// a\nCCCcc Markdown (optional rust-doc-comment)\n///\nCCC\n\
                      // plain\nCCcccccc\nfn x() {}\n.. ... ..\n";
        let truth = Truth::read(marked, input).unwrap();
        let markdown = |at: usize| truth.lines[at].regions.last().map(|c| c.language.as_str());
        assert_eq!(markdown(0), Some("Markdown"));
        assert_eq!(markdown(1), Some("Markdown"));
        assert_eq!(markdown(2), None, "a plain // is not part of the /// block");
        assert_eq!(truth.lines[0].regions[0].reading.as_deref(), Some("rust-doc-comment"));
    }

    #[test]
    fn a_labeled_multiline_span_carries_its_interior_and_its_closing_line() {
        let input = "\"\"\"\nnotes\n\"\"\"\nx = 1\n";
        let marked = "\"\"\"\nSSS Markdown (optional rust-doc-comment)\nnotes\nsssss\n\
                      \"\"\"\nZZZ\nx = 1\n. . .\n";
        let truth = Truth::read(marked, input).unwrap();
        let markdown = |at: usize| truth.lines[at].regions.last().map(|c| c.language.as_str());
        assert_eq!(markdown(1), Some("Markdown"));
        assert_eq!(markdown(2), Some("Markdown"), "the closing quotes match the opening bytes");
        assert!(truth.lines[3].regions.is_empty());
    }

    #[test]
    fn a_label_belongs_to_the_last_span_its_line_opens_and_not_to_an_earlier_one() {
        let input = "x = \"a\" /** doc\n * more\n */\n";
        let marked = "x = \"a\" /** doc\n. . SsZ CCCcccc Markdown (optional rust-doc-comment)\n\
                      \x20* more\nccccccc\n\x20*/\ncUU\n";
        let truth = Truth::read(marked, input).unwrap();
        let markdown = |at: usize| truth.lines[at].regions.last().map(|c| c.language.as_str());
        assert_eq!(markdown(0), Some("Markdown"));
        assert_eq!(markdown(1), Some("Markdown"), "the comment carries the region, not the string");
        assert_eq!(markdown(2), Some("Markdown"), "and its closing line with it");

        let input = "/* plain */ /// doc\n/// more\n";
        let marked = "/* plain */ /// doc\nCCcccccccUU CCCcccc Markdown\n/// more\nCCCccccc\n";
        let truth = Truth::read(marked, input).unwrap();
        let markdown = |at: usize| truth.lines[at].regions.last().map(|c| c.language.as_str());
        assert_eq!(markdown(0), Some("Markdown"));
        assert_eq!(markdown(1), Some("Markdown"), "the block is signed by /// and not by /*");
    }

    // The `?>` opens the markup region and the `<?php` closes it, which is the way round it looks.
    #[test]
    fn tags_that_touch_open_and_close_a_region_each() {
        let input = "?>\n<script>\nvar x = 1;\n</script>\n<?php\n";
        let marked = "?>\n>> HTML\n<script>\n>>>>>>>> JavaScript\nvar x = 1;\n... . . ..\n\
                      </script>\n<<<<<<<<<\n<?php\n<<<<<\n";
        let truth = Truth::read(marked, input).unwrap();
        let stack = |at: usize| {
            truth.lines[at].regions.iter().map(|c| c.language.as_str()).collect::<Vec<&str>>()
        };
        assert_eq!(stack(0), [] as [&str; 0]);
        assert_eq!(stack(1), ["HTML"], "the script tag belongs to the page around it");
        assert_eq!(stack(2), ["HTML", "JavaScript"]);
        assert_eq!(stack(3), ["HTML"], "the first of the two closers gives its line back");
        assert_eq!(stack(4), [] as [&str; 0]);
    }

    #[test]
    fn a_tag_written_over_two_lines_names_its_language_on_both_and_opens_one_region() {
        let input = "<script\n  type=\"text/javascript\">\nvar x = 1;\n</script>\n";
        let marked = "<script\n>>>>>>> JavaScript\n  type=\"text/javascript\">\n  \
                      >>>>>SsssssssssssssssZ> JavaScript\nvar x = 1;\n... . . ..\n</script>\n\
                      <<<<<<<<<\n";
        let truth = Truth::read(marked, input).unwrap();
        assert!(truth.lines[0].regions.is_empty());
        assert!(truth.lines[1].regions.is_empty(), "both lines of the tag belong to the file");
        assert_eq!(truth.lines[2].regions.len(), 1, "and one region was opened, not two");
        assert_eq!(truth.lines[2].regions[0].language, "JavaScript");

        let unnamed = marked.replace("Z> JavaScript", "Z>");
        let refused = Truth::read(&unnamed, input).unwrap_err();
        assert!(refused[0].contains("names no language"), "{refused:?}");

        let disagreeing = marked.replace("Z> JavaScript", "Z> JavaScript (optional vue-template)");
        let refused = Truth::read(&disagreeing, input).unwrap_err();
        assert!(refused[0].contains("optional on one of its lines"), "{refused:?}");
    }

    #[test]
    fn a_tag_written_over_four_lines_keeps_all_of_them_in_the_file_and_opens_one_region() {
        let input = "<style\n  lang=\"scss\"\n  scoped\n>\n.a { }\n</style>\n";
        let marked = "<style\n>>>>>> SCSS\n  lang=\"scss\"\n  >>>>>SssssZ SCSS\n  scoped\n  \
                      >>>>>> SCSS\n>\n> SCSS\n.a { }\n.. . .\n</style>\n<<<<<<<<\n";
        let truth = Truth::read(marked, input).unwrap();
        for line in &truth.lines[..4] {
            assert!(line.regions.is_empty(), "every line of the tag belongs to the file");
        }
        assert_eq!(truth.lines[4].regions.len(), 1, "and one region was opened, not four");
        assert_eq!(truth.lines[4].regions[0].language, "SCSS");
    }

    #[test]
    fn a_line_of_a_tag_left_without_its_row_is_refused_and_the_tag_is_named() {
        let input = "<style\n  lang=\"scss\"\n  scoped\n>\n.a { }\n</style>\n";
        let marked = "<style\n>>>>>> SCSS\n  lang=\"scss\"\n  >>>>>SssssZ SCSS\n  scoped\n  \
                      >>>>>> SCSS\n>\n> SCSS\n.a { }\n.. . .\n</style>\n<<<<<<<<\n";
        let unfinished = "the tag that begins at [<style] has not reached its >";

        let middle = marked.replace("  >>>>>> SCSS", "  ......");
        let refused = Truth::read(&middle, input).unwrap_err();
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert_eq!(refused[0], format!("[  scoped] has no > row and {unfinished}"));

        let last = marked.replace("\n>\n> SCSS\n", "\n>\n.\n");
        let refused = Truth::read(&last, input).unwrap_err();
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert_eq!(refused[0], format!("[>] has no > row and {unfinished}"));

        let renamed = marked.replace("  >>>>>> SCSS", "  >>>>>> CSS");
        let refused = Truth::read(&renamed, input).unwrap_err();
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert_eq!(
            refused[0],
            "[  scoped] names CSS inside the tag that begins at [<style] and names SCSS"
        );

        // Only a tag written as < and a name runs over lines, and <?php ends where it stands.
        let php = Truth::read("<?php\n>>>>> PHP\necho 1;\n.... ..\n?>\n<<\n", "<?php\necho 1;\n?>\n");
        assert!(php.is_ok(), "{php:?}");
    }

    #[test]
    fn an_opening_tag_without_a_language_and_an_orphan_closer_are_refused() {
        let unnamed = "<script>\n>>>>>>>>\nx\n.\n</script>\n<<<<<<<<<\n";
        let refused = Truth::read(unnamed, "<script>\nx\n</script>\n").unwrap_err();
        assert!(refused[0].contains("names no language"), "{refused:?}");
        let orphan = Truth::read("</script>\n<<<<<<<<<\n", "</script>\n").unwrap_err();
        assert!(orphan[0].contains("closes nothing"), "{orphan:?}");
        let unclosed = Truth::read("<script>\n>>>>>>>> CSS\n", "<script>\n").unwrap_err();
        assert!(unclosed[0].contains("never closed"), "{unclosed:?}");
    }

    #[test]
    fn a_tag_pair_inside_a_tag_pair_nests_and_the_innermost_language_wins() {
        let input = "?>\n<div>\n<script>\nx\n</script>\n</div>\n<?php\n";
        let marked = "?>\n>> HTML\n<div>\n.....\n<script>\n>>>>>>>> JavaScript\nx\n.\n\
                      </script>\n<<<<<<<<<\n</div>\n......\n<?php\n<<<<<\n";
        let truth = Truth::read(marked, input).unwrap();
        let stack = |at: usize| {
            truth.lines[at].regions.iter().map(|c| c.language.as_str()).collect::<Vec<&str>>()
        };
        assert_eq!(stack(0), [] as [&str; 0], "the outer tag belongs to the file");
        assert_eq!(stack(1), ["HTML"]);
        assert_eq!(stack(2), ["HTML"], "the inner tag belongs to what encloses it");
        assert_eq!(stack(3), ["HTML", "JavaScript"]);
        assert_eq!(stack(4), ["HTML"]);
        assert_eq!(stack(5), ["HTML"]);
        assert_eq!(stack(6), [] as [&str; 0]);
    }

    #[test]
    fn a_dialect_that_declines_an_optional_region_is_given_the_one_around_it() {
        let input = "<script>\n/** doc */\n</script>\n";
        let marked = "<script>\n>>>>>>>> TypeScript\n/** doc */\n\
                      CCCcccccUU Markdown (optional rust-doc-comment)\n</script>\n<<<<<<<<<\n";
        let truth = Truth::read(marked, input).unwrap();
        let claims: Vec<&str> =
            truth.lines[1].regions.iter().map(|c| c.language.as_str()).collect();
        assert_eq!(claims, ["TypeScript", "Markdown"]);
        let charged = |at: usize, counted: &[&str]| {
            truth.lines[at].find_region(counted).map(|claim| claim.language.as_str())
        };
        assert_eq!(charged(1, &["rust-doc-comment"]), Some("Markdown"));
        assert_eq!(charged(1, &[]), Some("TypeScript"));
        assert_eq!(charged(1, &["vue-template"]), Some("TypeScript"), "another reading is not it");
        assert_eq!(charged(0, &["rust-doc-comment"]), None, "the tag line is the file's anyway");
        assert_eq!(charged(0, &[]), None);
    }

    #[test]
    fn two_labeled_spans_running_into_each_other_are_refused() {
        let input = "/// one\n/// two\n";
        let marked = "/// one\nCCCcccc Markdown\n/// two\nCCCcccc Textile\n";
        let refused = Truth::read(marked, input).unwrap_err();
        assert!(refused[0].contains("runs into another labeled span"), "{refused:?}");
    }

    #[test]
    fn a_label_on_a_line_that_opens_nothing_is_refused() {
        let refused = Truth::read("int x = 1;\n... . . .. CSS\n", "int x = 1;\n").unwrap_err();
        assert!(refused[0].contains("opens no tag and no span"), "{refused:?}");
    }

    #[test]
    fn a_marker_row_ending_in_whitespace_is_blamed_on_the_whitespace_and_not_on_a_label() {
        let refused = Truth::read("int x = 1;\n... . . .. \n", "int x = 1;\n").unwrap_err();
        assert!(refused[0].contains("ends in trailing whitespace"), "{refused:?}");

        let on_an_opener = Truth::read("// a comment\nCCcccccccccc  \n", "// a comment\n");
        let refused = on_an_opener.unwrap_err();
        assert!(refused[0].contains("ends in trailing whitespace"), "{refused:?}");
    }

    #[test]
    fn an_input_holding_a_character_above_ascii_is_refused_and_says_so() {
        let input = "let x = 1; // καλά\n";
        let refused = Truth::read("let x = 1; // καλά\n... . . .. CCcccccc\n", input).unwrap_err();
        assert!(refused[0].contains("above ASCII"), "{refused:?}");
    }

    #[test]
    fn a_copy_that_differs_from_the_input_is_the_loud_failure_the_copies_exist_for() {
        let refused = Truth::read("int y = 1;\n... . . ..\n", "int x = 1;\n").unwrap_err();
        assert!(refused[0].contains("differs from the input"), "{refused:?}");
    }

    #[test]
    fn a_short_marker_and_a_character_off_the_alphabet_are_both_named() {
        let refused = Truth::read("let x = 1;\n... . .\n", "let x = 1;\n").unwrap_err();
        assert!(refused[0].contains("not as long"), "{refused:?}");
        let refused = Truth::read("let x = 1;\n... . . .X\n", "let x = 1;\n").unwrap_err();
        assert!(refused[0].contains("'X'"), "{refused:?}");
    }

    #[test]
    fn a_truth_longer_or_shorter_than_its_input_is_refused() {
        let refused = Truth::read("a = 1\n. . .\nb = 2\n. . .\n", "a = 1\n").unwrap_err();
        assert!(refused[0].contains("past the end"), "{refused:?}");
        let refused = Truth::read("a = 1\n. . .\n", "a = 1\nb = 2\n").unwrap_err();
        assert!(refused[0].contains("ends before"), "{refused:?}");
    }

    #[test]
    fn an_enclosed_blank_line_takes_a_lone_marker_and_an_outside_one_takes_none() {
        let input = "a = \"\"\"\n\nb\n\"\"\"\n\nx = 1\n";
        let marked = "a = \"\"\"\n. . SSS\n\ns\nb\ns\n\"\"\"\nZZZ\n\nx = 1\n. . .\n";
        let truth = Truth::read(marked, input).unwrap();
        assert_eq!(truth.lines[1].marker, "s");
        assert_eq!(truth.lines[4].marker, "");
    }

    #[test]
    fn every_mark_of_every_kind_is_on_the_alphabet() {
        for marks in KINDS {
            for mark in [marks.opener, marks.interior, marks.closer] {
                assert!(ALPHABET.contains(mark), "{} of a {}", mark, marks.name);
            }
        }
        for mark in [RESIDUE, TAG_OPENS, TAG_CLOSES] {
            assert!(ALPHABET.contains(mark), "{mark}");
            assert!(KINDS.iter().all(|marks| !marks.owns(mark)), "{mark} belongs to no span");
        }
    }

    #[test]
    fn a_span_that_closes_where_none_is_open_is_refused() {
        let refused = Truth::read("x = 1 */\n. . . UU\n", "x = 1 */\n").unwrap_err();
        assert!(refused[0].contains("closes a comment where none is open"), "{refused:?}");
        let refused = Truth::read("x = 1 \"\n. . . Z\n", "x = 1 \"\n").unwrap_err();
        assert!(refused[0].contains("closes a string where none is open"), "{refused:?}");
    }

    #[test]
    fn bytes_that_belong_to_no_open_span_are_refused() {
        let refused = Truth::read("int x = 1;\ncc. . . ..\n", "int x = 1;\n").unwrap_err();
        assert!(refused[0].contains("bytes of a comment where none is open"), "{refused:?}");
        let refused = Truth::read("/* a . b */\nCCccc.cccUU\n", "/* a . b */\n").unwrap_err();
        assert!(refused[0].contains("bytes of a comment where none is open"), "{refused:?}");
        let read = Truth::read("/* a */ x\nCCcccUU .\n", "/* a */ x\n").unwrap();
        assert_eq!(read.lines.len(), 1, "the same line with nothing left over is read");
    }

    // Marking the inner pair as a comment of its own closes the outer one too early, and the lines
    // under it are then bytes belonging to nothing.
    #[test]
    fn a_comment_pair_inside_an_open_comment_is_that_comment_s_bytes() {
        let input = "/* outer\n   /* inner */\n   still inside\n*/\n";
        let marked = "/* outer\nCCcccccc\n   /* inner */\ncccCCcccccccUU\n   still inside\n\
                      ccccccccccccccc\n*/\nUU\n";
        let refused = Truth::read(marked, input).unwrap_err();
        assert!(refused[0].contains("bytes of a comment where none is open"), "{refused:?}");
        let owned = "/* outer\nCCcccccc\n   /* inner */\ncccccccccccccc\n   still inside\n\
                     ccccccccccccccc\n*/\nUU\n";
        assert!(Truth::read(owned, input).is_ok());
    }

    // Clojure writes a character as `\"`, one symbol and one byte, so a span can end where its
    // bytes do and never carry a closing symbol at all.
    #[test]
    fn a_span_with_no_closing_symbol_ends_where_its_bytes_do() {
        let read = Truth::read("(def q \\\")\n.... . Ss.\n", "(def q \\\")\n").unwrap();
        assert_eq!(read.lines.len(), 1);
        let input = "s = \"never closed\n";
        let read = Truth::read("s = \"never closed\n. . Sssssssssssss\n", input).unwrap();
        assert_eq!(read.lines.len(), 1, "and a file may end before its string does");
    }
}
