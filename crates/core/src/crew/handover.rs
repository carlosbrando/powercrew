//! What a new conversation is told about the one before. No agent writes it, so it costs nothing and is never missing.

use super::Change;

/// In characters.
pub const LONGEST: usize = 12_000;

#[derive(Clone, Debug, Default)]
pub struct Handover {
    /// What the agent before said it understood.
    pub understood: Option<String>,
    /// The words of the owner that were heard already, in their order, those of answers included.
    pub words: Vec<String>,
    /// The last three texts of the agent before.
    pub said: Vec<String>,
    /// What is in the folder by now.
    pub changed: Vec<Change>,
    /// What has to be mended.
    pub trouble: Option<String>,
}

const BEGIN: &str = "Another agent worked on this before you, in this folder. This is where it stopped.";
const END: &str = "Before you go on, look at the difference between what is in the folder and where the work began.";
/// What these two may take, so that there is room for the words of the owner.
const UNDERSTOOD: usize = 1_000;
const TROUBLE: usize = 3_000;
/// Stands where something was left out.
const GAP: &str = "\n[...]\n";

/// It goes after the brief and before the unheard words. Never longer than `LONGEST`: first the list of files gets shorter,
/// then the texts of the agent, and the words of the owner last. It ends with the order to look at the difference before
/// going on.
pub fn handover(handover: &Handover) -> String {
    let mut left = LONGEST - count(BEGIN) - count(END) - count("\n\n");
    let mut part = |title: &str, text: &str, most: usize| {
        let title = format!("\n\n{title}:\n");
        let most = most.min(left.saturating_sub(count(&title)));
        if text.is_empty() || most <= count(GAP) {
            return String::new();
        }
        let part = title + &shorten(text, most);
        left -= count(&part);
        part
    };
    let understood = part("What it understood", handover.understood.as_deref().unwrap_or_default(), UNDERSTOOD);
    let trouble = part("What has to be mended", handover.trouble.as_deref().unwrap_or_default(), TROUBLE);
    let words = part("What the owner said so far", &handover.words.join("\n\n"), LONGEST);
    let said = part("What the agent said last", &handover.said.join("\n\n"), LONGEST);
    let files: Vec<String> = handover.changed.iter().map(line).collect();
    let files = part("What is changed so far, with the lines that came and went", &files.join("\n"), LONGEST);
    format!("{BEGIN}{understood}{words}{said}{files}{trouble}\n\n{END}")
}

fn count(text: &str) -> usize {
    text.chars().count()
}

/// Takes the middle out: the beginning says what it is about, and the end is the newest.
fn shorten(text: &str, most: usize) -> String {
    let length = count(text);
    if length <= most {
        return text.to_owned();
    }
    let kept = most - count(GAP);
    let begin: String = text.chars().take(kept - kept / 2).collect();
    let end: String = text.chars().skip(length - kept / 2).collect();
    begin + GAP + &end
}

fn line(change: &Change) -> String {
    match (&change.blob, change.added, change.removed) {
        (None, ..) => format!("{} is gone", change.path),
        (_, Some(added), Some(removed)) => format!("{} +{added} -{removed}", change.path),
        _ => change.path.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(path: &str, blob: Option<&str>, added: Option<u32>) -> Change {
        Change { path: path.to_owned(), blob: blob.map(str::to_owned), added, removed: added }
    }

    #[test]
    fn a_short_one_holds_everything() {
        let text = handover(&Handover {
            understood: Some("The boats turn too slowly.".into()),
            words: vec!["Make the boats turn faster.".into(), "Only the small ones.".into()],
            said: vec!["The small boats turn faster now.".into()],
            changed: vec![
                change("Assets/Boat.cs", Some("1"), Some(4)),
                change("Assets/Boat.png", Some("2"), None),
                change("Assets/Old.cs", None, Some(9)),
            ],
            trouble: Some("Boats.Turn failed.".into()),
        });
        let expected = format!(
            "{BEGIN}\n\nWhat it understood:\nThe boats turn too slowly.\n\nWhat the owner said so far:\nMake the boats turn \
             faster.\n\nOnly the small ones.\n\nWhat the agent said last:\nThe small boats turn faster now.\n\nWhat is \
             changed so far, with the lines that came and went:\nAssets/Boat.cs +4 -4\nAssets/Boat.png\nAssets/Old.cs is \
             gone\n\nWhat has to be mended:\nBoats.Turn failed.\n\n{END}"
        );
        assert_eq!(text, expected);
        assert_eq!(handover(&Handover::default()), format!("{BEGIN}\n\n{END}"));
    }

    #[test]
    fn files_go_first_then_the_agent_and_the_owner_last() {
        let file = change("Assets/água.cs", Some("1"), Some(1));
        let make = |words: usize, said: usize, files: usize| {
            handover(&Handover {
                words: vec!["á".repeat(words)],
                said: vec!["ç".repeat(said)],
                changed: vec![file.clone(); files],
                trouble: Some("t".repeat(9_000)),
                ..Handover::default()
            })
        };
        let letters = |text: &str, letter: char| text.chars().filter(|&one| one == letter).count();
        for (words, said, files) in [(100, 100, 2_000), (100, 30_000, 2_000), (30_000, 30_000, 2_000), (8_500, 90, 5)] {
            let text = make(words, said, files);
            assert!(count(&text) <= LONGEST && text.ends_with(END), "{words} {said} {files}: {}", count(&text));
            assert!(words > 9_000 || letters(&text, 'á') >= words, "{words}");
            assert!(files < 2_000 || said > 100 || letters(&text, 'ç') == said);
        }
        assert!(make(100, 100, 2_000).contains("Assets/água.cs"));
        assert!(!make(100, 30_000, 2_000).contains("Assets/água.cs"));
        assert!(!make(30_000, 30_000, 5).contains('ç'));
        assert!(letters(&make(30_000, 30_000, 5), 'á') > 8_000);
    }

    #[test]
    fn of_long_words_the_first_and_the_newest_stay() {
        let words = vec!["Make the boats faster.".to_owned(), "and ".repeat(5_000), "Only the small ones.".to_owned()];
        let text = handover(&Handover { words, ..Handover::default() });
        assert!(text.contains("Make the boats faster.") && text.contains("Only the small ones."));
    }
}
