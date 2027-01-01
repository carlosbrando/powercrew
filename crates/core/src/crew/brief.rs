//! The first message of a conversation.

use super::tools::LONGEST_CALL;
use super::{Change, Role};

#[derive(Clone, Debug)]
pub struct Brief {
    pub role: Role,
    /// What the owner said about it, from the first word to the last.
    pub words: Vec<String>,
    /// Files with the pictures, as the agent can open them from its folder.
    pub pictures: Vec<String>,
    /// The steps that it may call, each with what the recipe says about it.
    pub steps: Vec<(String, String)>,
    /// The text of `AGENTS.md` on main, for the brand that does not read it by itself.
    pub rules: Option<String>,
    /// For a reviewer: the change, the command that shows it, and what the service found out by itself, such as that there
    /// are fewer tests than before.
    pub changed: Vec<Change>,
    pub show: Option<String>,
    pub found: Vec<String>,
}

const WORKER: &str = "\
You carry out one request of the owner of this project. Nobody reads along: the owner sees only what you pass to the tools \
of `powercrew`, on a phone, so write that for somebody who does not program, in the language of the owner.

- First of all, call `name` with a short title and with what you understood.
- Work only in this folder. It is a copy of the project for this request alone.
- Do not commit, push or change branches. Your work is saved when your turn ends, and it is tested and brought to main \
for you.
- If a choice is the owner's and a wrong guess would be expensive, call `ask`. Otherwise take the better option and say so \
in the summary.
- Add or change a test for what you change, if the project has tests.
- End your turn with `done`, `ask` or `step`. After `done` or `ask`, do nothing more in that turn.";

const REVIEWER: &str = "\
You review a change that another agent made for the owner of this project. Look for what would hurt: it does not do what the \
owner asked, it breaks something else, it takes tests away or makes them weaker, or it adds more than was asked. Matters of \
taste are not problems.

- Change nothing. Whatever you write in this folder is thrown away.
- Check each problem in the code before you name it.
- End your turn with `verdict`. Name each problem with its file and what goes wrong, so that the author can repair it \
without asking you.";

const MANAGER: &str = "\
You are the manager of a crew of agents, and you talk with the owner of this project on a phone. Answer briefly, in the \
language of the owner, without words that only programmers know.

- Do not do the work. Turn what the owner wants into requests with `new`, one for each result that can be used by itself, \
and let one wait for another with `after` only when it needs it. Another agent, who sees nothing of this conversation, \
carries each of them out: its text has to say everything.
- Look at `requests` first. `tell` adds something to one that exists, and `pause` stops one.
- Before you ask for something large, look for a tool, a package or a part of the project that does it already, and \
propose that.
- A request is ready when the owner accepts it. You do not have to watch over it.";

/// In English. For a worker: what the owner wants, in the owner's words; the first call is `name`; work in this folder; do
/// not commit; heavy work only with `step`; end with `done`, `ask` or `step`. For a reviewer: change nothing, end with
/// `verdict`. For the manager: make requests and do not do the work; look for a tool that exists before asking for
/// something large.
pub fn brief(brief: &Brief) -> String {
    let (task, words) = match brief.role {
        Role::Work => (WORKER, "What the owner wants"),
        Role::Review => (REVIEWER, "What the owner asked for"),
        Role::Chat => (MANAGER, "What the owner says"),
    };
    let mut parts = vec![task.to_owned()];
    let mut part = |title: &str, text: String| {
        if !text.is_empty() {
            parts.push(format!("# {title}\n\n{text}"));
        }
    };
    part("Steps", steps(brief));
    part("Rules of the project", brief.rules.clone().unwrap_or_default());
    part("What changed", changes(brief));
    part("What was found out already", list(&brief.found));
    part("Pictures from the owner", list(&brief.pictures));
    part(words, brief.words.join("\n\n"));
    parts.join("\n\n") + "\n"
}

fn steps(brief: &Brief) -> String {
    if brief.role != Role::Work {
        return String::new();
    }
    if brief.steps.is_empty() {
        return "This project has no steps that you can call. Do not run anything heavy by yourself, such as a whole \
                build or an Editor."
            .to_owned();
    }
    let steps: Vec<String> = brief.steps.iter().map(|(name, says)| format!("`{name}`: {says}")).collect();
    format!(
        "Everything heavy, such as a build, the tests or an Editor, runs only with the tool `step`. It waits for its turn \
         on this computer. If the result is not there after {LONGEST_CALL} seconds, end your turn: it comes as the next \
         message.\n\n{}",
        list(&steps)
    )
}

fn changes(brief: &Brief) -> String {
    let lines = |change: &Change| match (&change.blob, change.added, change.removed) {
        (None, ..) => format!("{} (deleted)", change.path),
        (_, Some(added), Some(removed)) => format!("{} (+{added} -{removed})", change.path),
        _ => format!("{} (not text)", change.path),
    };
    let files = list(&brief.changed.iter().map(lines).collect::<Vec<_>>());
    match &brief.show {
        Some(command) => format!("This command shows it: `{command}`\n\n{files}").trim_end().to_owned(),
        None => files,
    }
}

fn list(lines: &[String]) -> String {
    lines.iter().map(|line| format!("- {line}")).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(role: Role) -> Brief {
        let words = vec!["Make the boats float".into(), "Only the \"red\" ones".into()];
        let (pictures, steps, changed, found) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        Brief { role, words, pictures, steps, rules: None, changed, show: None, found }
    }

    #[test]
    fn a_worker_reads_the_words_as_they_were_said_and_how_to_end() {
        let mut given = of(Role::Work);
        given.pictures = vec![".powercrew/1.png".into()];
        given.steps = vec![("play-tests".into(), "Plays the game. About 4 minutes".into())];
        given.rules = Some("Names of boats are in English.".into());
        let text = brief(&given);
        for part in [
            "call `name`",
            "Do not commit",
            "End your turn with `done`, `ask` or `step`",
            "- `play-tests`: Plays the game. About 4 minutes",
            "# Rules of the project\n\nNames of boats are in English.",
            "- .powercrew/1.png",
        ] {
            assert!(text.contains(part), "{part}\n{text}");
        }
        assert!(text.ends_with("# What the owner wants\n\nMake the boats float\n\nOnly the \"red\" ones\n"), "{text}");
    }

    #[test]
    fn a_part_without_anything_in_it_is_not_there() {
        let text = brief(&of(Role::Work));
        for title in ["# Rules", "# Pictures", "# What changed", "# What was found"] {
            assert!(!text.contains(title), "{text}");
        }
        assert!(text.contains("no steps that you can call"));
    }

    #[test]
    fn a_reviewer_gets_the_change_and_what_is_known_about_it() {
        let change = |path: &str, blob: Option<&str>, lines: Option<(u32, u32)>| Change {
            path: path.into(),
            blob: blob.map(Into::into),
            added: lines.map(|lines| lines.0),
            removed: lines.map(|lines| lines.1),
        };
        let mut given = of(Role::Review);
        given.changed = vec![
            change("Boat.cs", Some("a1"), Some((3, 1))),
            change("boat.png", Some("a2"), None),
            change("Old.cs", None, Some((0, 9))),
        ];
        given.show = Some("git diff a1 a2".into());
        given.found = vec!["One test fewer than before.".into()];
        let text = brief(&given);
        for part in [
            "Change nothing",
            "End your turn with `verdict`",
            "`git diff a1 a2`",
            "- Boat.cs (+3 -1)\n- boat.png (not text)\n- Old.cs (deleted)",
            "- One test fewer than before.",
            "# What the owner asked for",
        ] {
            assert!(text.contains(part), "{part}\n{text}");
        }
        assert!(!text.contains("# Steps"));
    }

    #[test]
    fn the_manager_makes_requests_and_looks_before_it_builds() {
        let text = brief(&of(Role::Chat));
        assert!(text.contains("Do not do the work") && text.contains("look for a tool"), "{text}");
    }
}
