//! What the service tells an agent between two rounds.

use super::step::{StepKey, StepResult, StepState};

#[derive(Clone, Debug, PartialEq)]
pub enum Note {
    /// The last round ended for a reason that has nothing to do with the work.
    GoOn,
    /// It ended its turn without `done`, `ask` or `step`.
    SayHowItEnds,
    /// It was silent for too long. The last command gave nothing.
    Silent,
    /// The round took too long.
    Overtime,
    /// The step that it called is over.
    StepOver { step: StepKey, result: StepResult },
    /// Its change is wrong. `failed` is empty when nobody knows which tests.
    Failed { step: String, failed: Vec<String>, note: String },
    /// The reviewer does not agree.
    Objections(Vec<String>),
    /// Main changed the same places. Main is already in the folder, with the marks of git where they meet.
    Clash(Vec<String>),
    /// Something newer uses what has to go. The rule says `Clash`, and the loop, which knows the names, says this instead
    /// when the request is an undo. `takes_out` and `keeps` are names of requests.
    Undo { takes_out: String, keeps: Vec<String>, files: Vec<String> },
    /// The snapshot could not take these.
    Unsaved(Vec<String>),
}

/// Every note ends with it, because a turn that ends in another way leaves the service without an answer.
const END: &str = "End your turn with `done` when all of it is finished, with `ask` when only the owner can decide, or \
                   with `step` when you need its result.";
/// A change that breaks everything must not fill the conversation with names.
const LISTED: usize = 30;

impl Note {
    /// The words for the agent, in English and short: what happened, what to do now, and what to call at the end.
    pub fn text(&self) -> String {
        let (what, more) = match self {
            Note::GoOn => (
                "You were interrupted, and not because of your work. Look at what is in the folder and go on from there."
                    .to_owned(),
                String::new(),
            ),
            Note::SayHowItEnds => (
                "You ended your turn without saying how it stands. If something is missing, do it now.".to_owned(),
                String::new(),
            ),
            Note::Silent => (
                "You were stopped because nothing came from you for a long time. Do not run the last command again in \
                 the same way. Look at what is in the folder and go on from there."
                    .to_owned(),
                String::new(),
            ),
            Note::Overtime => (
                "You were stopped because this took too long. Look at what is in the folder. Finish the smallest part \
                 that is useful by itself, or ask the owner what to leave out."
                    .to_owned(),
                String::new(),
            ),
            Note::StepOver { step, result } => {
                (step_over(step, result), list("These failed", &result.failed) + &output(&result.note))
            }
            Note::Failed { step, failed, note } => (
                format!(
                    "The step `{step}` failed because of your change. Find the reason and mend it. Do not weaken or \
                     remove a test to make it pass."
                ),
                list("These failed", failed) + &output(note),
            ),
            Note::Objections(problems) => (
                "Another agent read your change and does not agree with it. Mend what is right. Where it is mistaken, \
                 leave your work as it is and say why in `done`."
                    .to_owned(),
                list("What it says", problems),
            ),
            Note::Clash(files) => (
                "Other work went into the project and changed the same places. It is already in your folder, with the \
                 marks of git where both meet. Keep what both sides wanted, and leave no marks."
                    .to_owned(),
                list("Where they meet", files),
            ),
            Note::Undo { takes_out, keeps, files } => (
                format!(
                    "The owner wants \"{takes_out}\" taken out of the project, but newer work uses the same places. Take \
                     out what it brought and nothing else. What came later has to go on working."
                ),
                list("What came later", keeps) + &list("Where they meet", files),
            ),
            Note::Unsaved(files) => (
                "A part of your work cannot be saved and would be missing. Make it smaller, move it out of the folder, \
                 or do without it."
                    .to_owned(),
                list("What cannot be saved", files),
            ),
        };
        format!("{what}{more}\n\n{END}")
    }
}

fn step_over(step: &StepKey, result: &StepResult) -> String {
    let args: String = step.args.iter().map(|(name, value)| format!(" {name}={value}")).collect();
    let how = match (result.state, result.ran, result.of) {
        (StepState::Waived, ..) => "It could not run, and the owner says to go on without it.".to_owned(),
        (StepState::Ok, Some(ran), Some(of)) if ran < of => format!("All was fine. {ran} of {of} tests ran."),
        (StepState::Ok, ..) => "All was fine.".to_owned(),
        _ => "It failed.".to_owned(),
    };
    format!("The step `{}{args}` is over. It ran on your work as it was when you called it. {how}", step.name)
}

fn list(title: &str, items: &[String]) -> String {
    let shown: String = items.iter().take(LISTED).map(|item| format!("\n- {item}")).collect();
    match items.len().saturating_sub(LISTED) {
        _ if items.is_empty() => String::new(),
        0 => format!("\n\n{title}:{shown}"),
        more => format!("\n\n{title}:{shown}\n- and {more} more"),
    }
}

fn output(note: &str) -> String {
    if note.trim().is_empty() { String::new() } else { format!("\n\nWhat it said:\n{}", note.trim_end()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crew::Tree;

    fn result(state: StepState, failed: &[&str]) -> StepResult {
        let failed = failed.iter().map(|&name| name.to_owned()).collect();
        StepResult { state, failed, note: "expected 2 boats, found 3\n".into(), tries: 1, ran: Some(60), of: Some(208) }
    }

    #[test]
    fn every_note_says_how_to_end_the_turn() {
        let names = vec!["Assets/Code/Boat.cs".to_owned()];
        let step = StepKey::new("play-tests", &Tree("a tree".into()));
        let undo = Note::Undo { takes_out: "Faster boats".into(), keeps: names.clone(), files: names.clone() };
        for (note, holds) in [
            (Note::GoOn, "go on from there"),
            (Note::SayHowItEnds, "without saying how it stands"),
            (Note::Silent, "the last command"),
            (Note::Overtime, "took too long"),
            (Note::StepOver { step, result: result(StepState::Ok, &[]) }, "60 of 208 tests ran"),
            (
                Note::Failed { step: "rules".into(), failed: names.clone(), note: String::new() },
                "- Assets/Code/Boat.cs",
            ),
            (Note::Objections(names.clone()), "- Assets/Code/Boat.cs"),
            (Note::Clash(names.clone()), "- Assets/Code/Boat.cs"),
            (undo, "\"Faster boats\""),
            (Note::Unsaved(names), "- Assets/Code/Boat.cs"),
        ] {
            let text = note.text();
            assert!(text.contains(holds) && text.ends_with(END), "{text}");
            assert!(!text.contains("  ") && !text.contains("\n\n\n"), "{text}");
        }
    }

    #[test]
    fn the_result_of_a_step_says_what_failed_and_what_was_asked() {
        let mut step = StepKey::new("one-test", &Tree("a tree".into()));
        step.args.insert("only".into(), "Boats.Turn".into());
        let text = |state| Note::StepOver { step: step.clone(), result: result(state, &["Boats.Turn"]) }.text();
        let failed = text(StepState::Fix);
        assert!(failed.contains("`one-test only=Boats.Turn` is over") && failed.contains("It failed."), "{failed}");
        assert!(failed.contains("\n- Boats.Turn") && failed.contains("found 3\n\nEnd your turn"), "{failed}");
        assert!(text(StepState::Waived).contains("go on without it"));
    }

    #[test]
    fn a_long_list_is_cut() {
        let text = Note::Objections((1..=33).map(|n| format!("problem {n}")).collect()).text();
        assert!(text.contains("- problem 30\n- and 3 more\n") && !text.contains("problem 31"), "{text}");
    }
}
