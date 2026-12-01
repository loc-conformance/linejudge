use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use linejudge::adapter::{Adapter, Variation};
use linejudge::corpus::{Case, Corpus};
use linejudge::deriver::explain_every_line;
use linejudge::dialects::{Condition, Dialects, Predicate};
use linejudge::recorded::RecordedAnswers;
use linejudge::verdict::{Conformance, Judged, Outcome, measure_and_judge_every_case};

use crate::render::data::{self, Verdict};
use crate::style;

const GROUP_SIZE: u32 = 1000;
const SECONDS_PER_DAY: u64 = 86_400;

// Answers with what it found and never with an exit code: a failure is a finding the sweep
// carries, and only this suite's own data refusing to judge is an error. A counter with no binary
// is named on stderr and left out.
pub fn measure_every_counter(
    adapters: &[Adapter],
    corpus: &Corpus,
    dialects: &Dialects,
    recorded: &[PathBuf],
    find_binary: &dyn Fn(&str) -> Option<PathBuf>,
) -> Result<data::Sweep, String> {
    let mut counters = Vec::new();
    for adapter in adapters {
        let name = &adapter.name_of_counter;
        let Some(binary) = find_binary(name) else {
            eprintln!("{}", style::RECORDED.paint(&format!(
                    "{name}: no binary named for it, left out of the sweep")));
            continue;
        };
        let version = adapter.read_version_or_unknown(&binary);
        let record =
            RecordedAnswers::read(recorded, adapter).map_err(|faults| faults.join("\n"))?;
        let mut measured = Vec::new();
        // A minor's note is its major's, and majors sort first, so this is filled before it is read.
        let mut the_major_still_answers: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for variation in &adapter.variations {
            let judged = measure_and_judge_every_case(
                adapter,
                variation,
                dialects,
                &binary,
                corpus,
                record.as_ref(),
                &version,
            )
            .map_err(|faults| faults.join("\n"))?;
            let answers = {
                let held = the_major_still_answers.get(&variation.name_of_dialect);
                judged
                    .iter()
                    .map(|one| {
                        let command = format_the_command_for(adapter, variation, corpus, one.case);
                        let inherited_note_holds = variation.is_major
                            || held.is_some_and(|cases| cases.contains(&one.case.name));
                        build_one_answer(one, command, inherited_note_holds)
                    })
                    .collect()
            };
            if variation.is_major {
                the_major_still_answers.insert(
                    variation.name_of_dialect.clone(),
                    collect_the_cases_it_still_answers_alike(&judged),
                );
            }
            measured.push(data::Variation {
                name: variation.name.clone(),
                dialect: variation.name_of_dialect.clone(),
                major: variation.is_major,
                flags: variation.args.clone(),
                answers,
            });
        }
        counters.push(data::Counter { name: name.clone(), version, variations: measured });
    }
    if counters.is_empty() {
        return Err("no counter was run, so there is nothing to publish: name binaries in \
                    .linejudge/counters.toml beside the project"
            .to_string());
    }
    Ok(data::Sweep {
        linejudge: crate::VERSION.to_string(),
        measured_on: format_the_utc_date(),
        groups: collect_the_groups_of(corpus),
        counters,
    })
}

// Needs no binary. It builds the file, its marked spans, and how each dialect reads every line.
// The dialects are the ones the sweep measured, so a counter left out for want of a binary is left
// out here too.
pub fn read_every_case(
    sweep: &data::Sweep,
    corpus: &Corpus,
    dialects: &Dialects,
) -> Result<Vec<data::CaseDetail>, String> {
    // One entry per dialect, since the reading below is its rules and two variations sharing them
    // would put the same gutter on the page twice.
    let mut per_dialect = Vec::new();
    for counter in &sweep.counters {
        for variation in &counter.variations {
            let key = format!("{}.{}", counter.name, variation.dialect);
            if per_dialect.iter().any(|(seen, _)| *seen == key) {
                continue;
            }
            let Some(rules) = dialects.find(&counter.name, &variation.dialect) else {
                return Err(format!("{}.{} names no dialect file", counter.name, variation.dialect));
            };
            per_dialect.push((key, rules));
        }
    }

    let mut detailed = Vec::with_capacity(corpus.cases.len());
    for case in &corpus.cases {
        let mut read_by_dialect = Vec::with_capacity(per_dialect.len());
        for (key, rules) in &per_dialect {
            let explained = explain_every_line(&case.truth, rules, &corpus.readings)
                .map_err(|faults| format!("{}, {key}: {}", case.name, faults.join("; ")))?;
            read_by_dialect.push(explained);
        }
        let lines = case
            .truth
            .lines
            .iter()
            .enumerate()
            .map(|(at, line)| data::Line {
                pieces: line
                    .cut_into_stretches()
                    .into_iter()
                    .map(|(covering, text)| data::Piece { covering, text })
                    .collect(),
                counted: read_by_dialect
                    .iter()
                    .map(|explained| data::Counted {
                        bucket: explained[at].bucket.clone(),
                        rules: explained[at].rules.clone(),
                        region: explained[at].region.clone(),
                    })
                    .collect(),
            })
            .collect();
        detailed.push(data::CaseDetail {
            name: case.name.clone(),
            group: find_the_group_of(&case.name, &corpus.groups).unwrap_or_default().to_string(),
            trap: case.trap.clone(),
            file: case
                .input_file
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            dialects: per_dialect.iter().map(|(key, _)| key.clone()).collect(),
            lines,
        });
    }
    Ok(detailed)
}

pub fn read_every_tool(
    sweep: &data::Sweep,
    adapters: &[Adapter],
    dialects: &Dialects,
) -> Result<Vec<data::ToolDetail>, String> {
    let mut detailed = Vec::with_capacity(sweep.counters.len());
    for counter in &sweep.counters {
        let adapter = adapters.iter().find(|one| one.name_of_counter == counter.name);
        let mut detailed_dialects: Vec<data::DialectDetail> = Vec::new();
        for variation in &counter.variations {
            let asked = data::VariationDetail {
                name: variation.name.clone(),
                major: variation.major,
                flags: variation.flags.clone(),
            };
            if let Some(held) = detailed_dialects.iter_mut().find(|one| one.name == variation.dialect)
            {
                held.variations.push(asked);
                continue;
            }
            let Some(rules) = dialects.find(&counter.name, &variation.dialect) else {
                return Err(format!("{}.{} names no dialect file", counter.name, variation.dialect));
            };
            detailed_dialects.push(data::DialectDetail {
                name: variation.dialect.clone(),
                variations: vec![asked],
                rules: rules
                    .rules
                    .iter()
                    .map(|rule| data::RuleDetail {
                        name: rule.name.clone(),
                        bucket: rule.bucket.clone(),
                        when: rule.when.iter().map(say_what_a_condition_asks).collect(),
                    })
                    .collect(),
            });
        }
        detailed.push(data::ToolDetail {
            name: counter.name.clone(),
            version: counter.version.clone(),
            repository: adapter.and_then(|one| one.repository.clone()),
            channel: adapter
                .and_then(|one| one.acquisition.as_ref())
                .map(|how| format!("{} as {}", how.channel, how.name)),
            dialects: detailed_dialects,
        });
    }
    Ok(detailed)
}

// The dialect files write these as `in-comment` and `!in-string`, which say enough to whoever
// writes one and nothing to whoever opens the page.
fn say_what_a_condition_asks(condition: &Condition) -> String {
    let (predicate, holds) = match condition {
        Condition::Holds(predicate) => (predicate, true),
        Condition::Fails(predicate) => (predicate, false),
    };
    // These ask about the line as a whole and any one character answers them, so a line can be
    // inside a comment and inside a string at once.
    let (yes, no) = match predicate {
        Predicate::Blank => (
            "the line is nothing but spaces and tabs",
            "the line has more on it than spaces and tabs",
        ),
        Predicate::ContinuesCode => (
            "the line is inside a block that opened with three quotes at the start of a line, and \
             the last line of code before it ends in an open bracket, a comma, or a backslash, \
             comments left out",
            "the line is not inside a block that opened with three quotes after a line of code \
             ending in an open bracket, a comma, or a backslash",
        ),
        Predicate::HasResidue => (
            "take the strings and the comments away and something is still there",
            "take the strings and the comments away and nothing is left but spaces",
        ),
        Predicate::InComment => (
            "part of the line is inside a comment",
            "no part of the line is inside a comment",
        ),
        Predicate::InDocString => (
            "the line is inside a block that opened with three quotes at the start of a line",
            "the line is not inside a block that opened with three quotes at the start of a line",
        ),
        Predicate::InString => (
            "part of the line is inside a string",
            "no part of the line is inside a string",
        ),
        Predicate::WordInComment => (
            "a letter or a digit sits inside one of its comments",
            "no letter or digit sits inside its comments",
        ),
        Predicate::WordInResidue => (
            "take the strings and the comments away and a letter or a digit is still there",
            "take the strings and the comments away and no letter or digit is left",
        ),
    };
    match holds {
        true => yes.to_string(),
        false => no.to_string(),
    }
}

fn collect_the_cases_it_still_answers_alike(judged: &[Judged]) -> BTreeSet<String> {
    judged
        .iter()
        .filter_map(|one| match &one.outcome {
            Outcome::Measured(measured) => {
                let held = measured.record.is_some_and(|entry| entry.counted == measured.live);
                held.then(|| one.case.name.clone())
            }
            Outcome::Broke(_) => None,
        })
        .collect()
}

fn build_one_answer(
    judged: &Judged,
    command: String,
    inherited_note_holds: bool,
) -> data::Answer {
    let case = judged.case.name.clone();
    let measured = match &judged.outcome {
        Outcome::Broke(message) => {
            return data::Answer {
                case,
                verdict: Verdict::Broke,
                wants: None,
                answered: None,
                wants_regions: Vec::new(),
                answered_regions: Vec::new(),
                note: None,
                exception: None,
                broke: Some(message.clone()),
                command,
            };
        }
        Outcome::Measured(measured) => measured,
    };
    let verdict = match measured.conformance {
        Conformance::Agrees => Verdict::Agrees,
        Conformance::Fails => Verdict::Fails,
        Conformance::Unclaimed => Verdict::Unclaimed,
    };
    let note = measured.record.and_then(|entry| {
        let describes_this_run = entry.counted == measured.live
            && (!entry.note_is_inherited || inherited_note_holds);
        describes_this_run.then(|| entry.note.clone()).flatten()
    });
    data::Answer {
        case,
        verdict,
        wants: Some(data::Counts::of(&measured.real.counts)),
        answered: measured.live.as_ref().map(|live| data::Counts::of(&live.counts)),
        wants_regions: measured.real.regions.iter().map(data::Region::of).collect(),
        answered_regions: measured
            .live
            .as_ref()
            .map(|live| live.regions.iter().map(data::Region::of).collect())
            .unwrap_or_default(),
        note,
        exception: measured.exception.map(|exception| exception.note.clone()),
        broke: None,
        command,
    }
}

// The command as anybody can retype it: the counter by its bare name and the case by its path
// inside the corpus, never the local paths this run happened to resolve.
fn format_the_command_for(
    adapter: &Adapter,
    variation: &Variation,
    corpus: &Corpus,
    case: &Case,
) -> String {
    let input = case
        .input_file
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let file = match find_the_group_of(&case.name, &corpus.groups) {
        Some(group) => format!("cases/{group}/{}/{input}", case.name),
        None => format!("cases/{}/{input}", case.name),
    };
    adapter.format_command(variation, Path::new(&adapter.name_of_counter), Path::new(&file))
}

fn collect_the_groups_of(corpus: &Corpus) -> Vec<data::Group> {
    corpus
        .groups
        .iter()
        .map(|group| {
            let mut cases: Vec<data::Case> = corpus
                .cases
                .iter()
                .filter(|case| is_in_the_group(&case.name, group))
                .map(|case| data::Case {
                    name: case.name.clone(),
                    trap: case.trap.clone(),
                    disabled: false,
                })
                .collect();
            cases.extend(corpus.disabled.iter().filter(|name| is_in_the_group(name, group)).map(
                |name| data::Case { name: name.clone(), trap: String::new(), disabled: true },
            ));
            cases.sort_by_key(|case| (find_the_number_in(&case.name), case.name.clone()));
            data::Group { name: group.clone(), cases }
        })
        .collect()
}

fn find_the_group_of<'a>(name_of_case: &str, groups: &'a [String]) -> Option<&'a str> {
    groups.iter().find(|group| is_in_the_group(name_of_case, group)).map(String::as_str)
}

fn is_in_the_group(name_of_case: &str, group: &str) -> bool {
    match (find_the_number_in(name_of_case), find_the_number_in(group)) {
        (Some(number), Some(first)) => {
            (first..first.saturating_add(GROUP_SIZE)).contains(&number)
        }
        _ => false,
    }
}

fn find_the_number_in(name: &str) -> Option<u32> {
    name.split('-').next()?.parse().ok()
}

fn format_the_utc_date() -> String {
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs());
    format_the_day_of(seconds)
}

// Howard Hinnant's civil-from-days: whole days since 1970 to a Gregorian date, no local time
// anywhere in it.
fn format_the_day_of(seconds_since_epoch: u64) -> String {
    let z = seconds_since_epoch / SECONDS_PER_DAY + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::env;
    use std::fs;

    use linejudge::answer::{Answer, Counts};
    use linejudge::recorded::RecordedAnswer;
    use linejudge::truth::Truth;
    use linejudge::verdict::Measured;

    use super::*;

    #[test]
    fn whole_days_since_the_epoch_come_out_as_the_dates_they_are() {
        assert_eq!(format_the_day_of(0), "1970-01-01");
        assert_eq!(format_the_day_of(951_782_400), "2000-02-29");
        assert_eq!(format_the_day_of(1_787_184_000 + 3_600), "2026-08-20");
    }

    #[test]
    fn the_note_is_carried_exactly_while_the_answer_it_was_written_about_is_the_answer_given() {
        let same = build_one_answer(&judged(5, Some(5)), String::new(), true);
        assert_eq!(same.note.as_deref(), Some("a note"));
        assert_eq!(same.verdict, Verdict::Fails);

        let moved = build_one_answer(&judged(5, Some(4)), String::new(), true);
        assert_eq!(moved.note, None, "the answer moved, so the note describes nothing");

        let gone = build_one_answer(&judged(5, None), String::new(), true);
        assert_eq!(gone.note, None);
        assert_eq!(gone.verdict, Verdict::Unclaimed);
        assert_eq!(gone.answered, None);
    }

    #[test]
    fn a_note_read_through_a_pointer_goes_when_the_block_it_came_from_moves() {
        let mut borrowed = judged(5, Some(5));
        let Outcome::Measured(measured) = &mut borrowed.outcome else { panic!("not measured") };
        let mut entry = measured.record.unwrap().clone();
        entry.note_is_inherited = true;
        let held = Box::leak(Box::new(entry));
        measured.record = Some(held);

        let still = build_one_answer(&borrowed, String::new(), true);
        assert_eq!(still.note.as_deref(), Some("a note"), "the major answers as it did");

        let moved = build_one_answer(&borrowed, String::new(), false);
        assert_eq!(moved.note, None, "the major moved, so its sentence explains nothing here");
    }

    #[test]
    fn a_case_the_counter_broke_on_carries_the_message_and_no_numbers() {
        let case = a_case("0400-a_case_built_by_a_test");
        let broke = Judged { case: &case, outcome: Outcome::Broke("exit status 101".to_string()) };
        let answer = build_one_answer(&broke, "tokei cases/x".to_string(), true);
        assert_eq!(answer.verdict, Verdict::Broke);
        assert_eq!(answer.broke.as_deref(), Some("exit status 101"));
        assert_eq!(answer.wants, None);
        assert_eq!(answer.command, "tokei cases/x");
    }

    #[test]
    fn the_groups_of_a_sweep_hold_their_own_cases_and_their_own_disabled() {
        let root = env::temp_dir().join("linejudge-sweep_groups");
        let _ = fs::remove_dir_all(&root);
        for (group, case) in [
            ("0000-a_group_built_by_a_test", "0400-a_case_built_by_a_test"),
            ("1000-another_group", "1400-another_case"),
            ("1000-another_group", "disabled-1500-set_aside"),
        ] {
            let dir = root.join(group).join(case);
            fs::create_dir_all(&dir).unwrap();
            if case.starts_with("disabled-") {
                continue;
            }
            fs::write(dir.join("input.c"), "/* a block\n*/ int x = 1;\n").unwrap();
            fs::write(dir.join("truth.txt"), TRUTH).unwrap();
            fs::write(dir.join("case.toml"), "trap = \"\"\"\na block\"\"\"\n").unwrap();
        }
        let corpus = Corpus::read(&root).unwrap_or_else(|faults| panic!("{faults:?}"));
        let groups = collect_the_groups_of(&corpus);
        fs::remove_dir_all(&root).unwrap();

        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].name, "0000-a_group_built_by_a_test");
        assert_eq!(groups[0].cases.len(), 1);
        assert!(!groups[0].cases[0].trap.is_empty());
        let names: Vec<&str> = groups[1].cases.iter().map(|case| case.name.as_str()).collect();
        assert_eq!(names, ["1400-another_case", "1500-set_aside"]);
        assert!(groups[1].cases[1].disabled);
        assert!(groups[1].cases[1].trap.is_empty());
    }

    const TRUTH: &str = "/* a block\nCCcccccccc\n*/ int x = 1;\nUU ... . . ..\n";

    // The rules want 3 and the record holds 5, so an answer of 5 or 4 fails either way and what
    // decides whether the note survives is the live answer alone.
    fn judged(recorded_code: u32, live_code: Option<u32>) -> Judged<'static> {
        let live = live_code.map(answer_of);
        let record = RecordedAnswer {
            counted: Some(answer_of(recorded_code)),
            is_known_failure: true,
            note: Some("a note".to_string()),
            note_is_inherited: false,
        };
        let real = answer_of(3);
        let conformance = match &live {
            None => Conformance::Unclaimed,
            Some(counted) if *counted == real => Conformance::Agrees,
            Some(_) => Conformance::Fails,
        };
        Judged {
            case: Box::leak(Box::new(a_case("0400-a_case_built_by_a_test"))),
            outcome: Outcome::Measured(Measured {
                real,
                live,
                record: Some(Box::leak(Box::new(record))),
                exception: None,
                conformance,
                drift: None,
            }),
        }
    }

    fn answer_of(code: u32) -> Answer {
        Answer {
            counts: Counts {
                lines: 10,
                buckets: BTreeMap::from([("code".to_string(), code)]),
            },
            regions: Vec::new(),
        }
    }

    fn a_case(name: &str) -> Case {
        Case {
            name: name.to_string(),
            input_file: PathBuf::from("input.c"),
            trap: "a block".to_string(),
            truth: Truth::read(TRUTH, "/* a block\n*/ int x = 1;\n")
                .unwrap_or_else(|faults| panic!("{faults:?}")),
        }
    }
}
