//! The files of the page that the phone opens. They are inside of the program, so nothing has to be found on the disk.

/// A file of the page with its type, by the path that the phone asks for.
pub fn file(path: &str) -> Option<(&'static str, &'static [u8])> {
    Some(match path {
        "/" => ("text/html; charset=utf-8", include_bytes!("app/index.html")),
        "/app.js" => ("text/javascript; charset=utf-8", include_bytes!("app/app.js")),
        "/app.css" => ("text/css; charset=utf-8", include_bytes!("app/app.css")),
        "/sw.js" => ("text/javascript; charset=utf-8", include_bytes!("app/sw.js")),
        "/manifest.json" => ("application/manifest+json", include_bytes!("app/manifest.json")),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_only_asks_for_files_that_are_there() {
        let page = str::from_utf8(file("/").unwrap().1).unwrap();
        for path in ["/app.js", "/app.css", "/manifest.json"] {
            assert!(page.contains(path) && file(path).is_some(), "{path}");
        }
        assert!(file("/sw.js").is_some() && file("/../crew.db").is_none());
    }
}
