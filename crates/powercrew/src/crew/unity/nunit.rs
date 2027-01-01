//! The report that Unity writes when it runs tests by itself: the XML of NUnit 3, of which little is needed.

use powercrew_core::crew::step::{Failure, Report};

/// `None` when it is not a whole report, such as one that was cut in the middle.
pub fn read(xml: &str) -> Option<Report> {
    let mut report = Report::default();
    // The names of the tests and classes around this place, and what each one that failed says.
    let mut open: Vec<(String, Option<String>)> = Vec::new();
    let mut inside = "";
    let mut rest = xml;
    loop {
        let (text, after) = if let Some(text) = rest.strip_prefix("<![CDATA[") {
            let (text, after) = text.split_once("]]>")?;
            (format!("{text}\n"), after)
        } else if let Some(tag) = rest.strip_prefix('<') {
            let (tag, after) = tag.split_once('>')?;
            rest = after;
            inside = tag.split(|letter: char| letter.is_whitespace() || letter == '/').next().unwrap_or_default();
            if inside == "test-case" || inside == "test-suite" {
                let result = attribute(tag, "result")?;
                let is_case = inside == "test-case";
                report.ran += u32::from(is_case && result != "Skipped");
                // A class fails with its tests. Only when it fails by itself does it have something to say.
                let fails = result == "Failed" && (is_case || attribute(tag, "site").as_deref() != Some("Child"));
                open.push((attribute(tag, "fullname")?, fails.then(String::new)));
            }
            let is_over = |name: &str| tag.strip_prefix('/') == Some(name) || inside == name && tag.ends_with('/');
            if (is_over("test-case") || is_over("test-suite"))
                && let (test, Some(says)) = open.pop()?
            {
                report.failed.push(Failure { test, says: says.trim().to_owned() });
            }
            if is_over("test-run") {
                return Some(report);
            }
            continue;
        } else {
            let start = rest.find('<')?;
            (plain(&rest[..start]), &rest[start..])
        };
        if let Some((_, Some(says))) = open.last_mut()
            && matches!(inside, "message" | "stack-trace")
        {
            says.push_str(&text);
        }
        rest = after;
    }
}

fn attribute(tag: &str, name: &str) -> Option<String> {
    let (_, value) = tag.split_once(&format!(" {name}=\""))?;
    Some(plain(value.split_once('"')?.0))
}

fn plain(text: &str) -> String {
    let marks = [("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&apos;", "'"), ("&#xD;", ""), ("&#xA;", "\n")];
    // The last one, because it can write the others.
    marks.iter().fold(text.to_owned(), |text, (mark, letter)| text.replace(mark, letter)).replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPORT: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<test-run id="2" testcasecount="4" result="Failed(Child)" total="4" passed="1" failed="2">
  <test-suite type="Assembly" name="Boats.dll" fullname="Boats.dll" result="Failed" site="Child">
    <failure><message><![CDATA[One or more child tests had errors]]></message></failure>
    <test-case name="Float" fullname="Boats.Float" result="Passed" duration="0.1" />
    <test-case name="Sink" fullname="Boats.Sink(&quot;a &amp;lt; b&quot;)" result="Failed">
      <properties><property name="_Order" value="1" /></properties>
      <failure>
        <message><![CDATA[Expected: <dry> but it was: "wet"]]></message>
        <stack-trace><![CDATA[at Boats.cs:12]]></stack-trace>
      </failure>
      <output><![CDATA[</test-run> is only text]]></output>
    </test-case>
    <test-case name="Later" fullname="Boats.Later" result="Skipped" label="Ignored">
      <reason><message><![CDATA[not yet]]></message></reason>
    </test-case>
    <test-suite type="TestFixture" name="Dock" fullname="Boats.Dock" result="Failed" site="SetUp">
      <failure><message>No water &amp; no dock</message></failure>
      <test-case name="Land" fullname="Boats.Dock.Land" result="Failed" site="Parent">
        <failure><message><![CDATA[OneTimeSetUp: no water]]></message></failure>
      </test-case>
    </test-suite>
  </test-suite>
</test-run>"#;

    #[test]
    fn a_report_says_which_tests_failed_and_why() {
        let report = read(REPORT).unwrap();
        assert_eq!((report.ran, report.of), (3, None));
        let failed: Vec<_> = report.failed.iter().map(|one| (one.test.as_str(), one.says.as_str())).collect();
        assert_eq!(
            failed,
            [
                ("Boats.Sink(\"a &lt; b\")", "Expected: <dry> but it was: \"wet\"\nat Boats.cs:12"),
                ("Boats.Dock.Land", "OneTimeSetUp: no water"),
                ("Boats.Dock", "No water & no dock"),
            ]
        );
    }

    #[test]
    fn a_report_without_an_end_is_none() {
        for end in [REPORT.len() - 12, REPORT.len() / 2, 0] {
            assert_eq!(read(&REPORT[..end]), None);
        }
        assert_eq!(read("<test-run total=\"0\" />"), Some(Report::default()));
    }
}
