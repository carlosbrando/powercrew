//! The files of the page that the phone opens. They are inside of the program, so nothing has to be found on the disk.

/// A file of the page with its type, by the path that the phone asks for.
pub fn file(path: &str) -> Option<(&'static str, &'static [u8])> {
    const SCRIPT: &str = "text/javascript; charset=utf-8";
    Some(match path {
        "/" => ("text/html; charset=utf-8", include_bytes!("app/index.html")),
        "/app.css" => ("text/css; charset=utf-8", include_bytes!("app/app.css")),
        "/app.js" => (SCRIPT, include_bytes!("app/app.js")),
        "/link.js" => (SCRIPT, include_bytes!("app/link.js")),
        "/outbox.js" => (SCRIPT, include_bytes!("app/outbox.js")),
        "/parts.js" => (SCRIPT, include_bytes!("app/parts.js")),
        "/screens.js" => (SCRIPT, include_bytes!("app/screens.js")),
        "/words.js" => (SCRIPT, include_bytes!("app/words.js")),
        "/lib/hooks.js" => (SCRIPT, include_bytes!("app/lib/hooks.js")),
        "/lib/htm.js" => (SCRIPT, include_bytes!("app/lib/htm.js")),
        "/lib/preact.js" => (SCRIPT, include_bytes!("app/lib/preact.js")),
        "/sw.js" => (SCRIPT, include_bytes!("app/sw.js")),
        // The page compares it with `App::version`, and makes room for a newer one.
        "/version.js" => (SCRIPT, concat!("self.version = \"", env!("CARGO_PKG_VERSION"), "\";\n").as_bytes()),
        "/icon.png" => ("image/png", include_bytes!("app/icon.png")),
        "/manifest.json" => ("application/manifest+json", include_bytes!("app/manifest.json")),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::env;
    use std::process::Command;

    use super::*;
    use crate::crew::says::tests::FORBIDDEN;

    fn text(path: &str) -> &'static str {
        str::from_utf8(file(path).unwrap_or_else(|| panic!("there is no {path}")).1).unwrap()
    }

    /// Each `/name.ending` or `./name.js` between quotes.
    fn files_in(path: &str) -> BTreeSet<String> {
        let words = text(path).split('"').filter(|word| !word.contains(char::is_whitespace));
        let files = words.filter_map(|word| word.strip_prefix('.').or(Some(word)).filter(|word| word.starts_with('/')));
        files.filter(|word| word.contains('.')).map(str::to_owned).collect()
    }

    #[test]
    fn the_page_only_asks_for_files_that_are_there_and_keeps_all_of_them() {
        let kept = files_in("/sw.js");
        for path in &kept {
            assert!(file(path).is_some(), "{path}");
        }
        let scripts = ["/app.js", "/link.js", "/outbox.js", "/parts.js", "/screens.js", "/words.js"];
        for path in ["/", "/manifest.json"].into_iter().chain(scripts) {
            for asked in files_in(path).iter().filter(|asked| *asked != "/sw.js") {
                assert!(kept.contains(asked), "{path} needs {asked}, which the phone does not keep");
            }
        }
        assert!(scripts.iter().all(|script| kept.contains(*script)));
        assert!(file("/../crew.db").is_none() && file("/app/app.js").is_none());
        assert!(text("/version.js").contains(env!("CARGO_PKG_VERSION")));
    }

    #[test]
    fn the_page_has_no_words_of_programmers_outside_of_the_details() {
        let words = text("/words.js").lines().filter(|line| !line.trim_start().starts_with("details"));
        for line in words {
            let found = line.split(|letter: char| !letter.is_alphanumeric());
            let found: Vec<_> = found.filter(|word| FORBIDDEN.contains(&word.to_lowercase().as_str())).collect();
            assert!(found.is_empty(), "{line:?} has {found:?}");
        }
    }

    /// GitHub has node on each of its computers. Whoever only builds Powercrew does not need it.
    #[test]
    fn what_the_owner_says_arrives_once() {
        let test = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/app/outbox.mjs");
        match Command::new("node").args(["--test", test]).output() {
            Ok(out) => assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout)),
            Err(error) => assert!(env::var_os("CI").is_none(), "node is missing: {error}"),
        }
    }
}
