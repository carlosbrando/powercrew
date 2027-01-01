//! Reads a shell command line well enough to put words in front of a program without changing what the line means.
//!
//! It knows little on purpose. When it meets something it does not understand it says so, and the line is left alone.

/// Why a line is left alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unclear(pub &'static str);

/// What comes after a simple command, inside the same parentheses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// Nothing.
    End,
    /// `&&`
    And,
    /// `||`
    Or,
    /// `;` or a new line.
    Then,
    /// `|`
    Pipe,
    /// `&`
    Background,
}

/// One program with its arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Simple {
    /// The byte where the program word starts, after any `VAR=value`, `env`, `time`, `nohup`, `command` or `exec`.
    /// It means something only when there is a program.
    pub start: usize,
    /// The program without its quotes. `None` when only the shell can tell what it is, or when there is none.
    pub program: Option<String>,
    /// The arguments without their quotes. Those that the shell still has to expand stay as they were typed.
    pub args: Vec<String>,
    pub next: Next,
    /// How many parentheses are around it.
    pub depth: usize,
}

/// A line that was understood.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Line {
    pub commands: Vec<Simple>,
    /// The commands inside `$(...)` and backticks. Good to look at, not to change.
    pub inner: Vec<Simple>,
    /// Whether an `&` sends something to the background, be it a command or a whole part of the line.
    pub background: bool,
}

/// Splits a line into its simple commands.
pub fn read(line: &str) -> Result<Line, Unclear> {
    if line.contains(['\r', '\0']) {
        return Err(Unclear("a control character"));
    }
    let mut reader = Reader { text: line, at: 0, inner: Vec::new(), background: false };
    let commands = reader.list(0, false)?;
    Ok(Line { commands, inner: reader.inner, background: reader.background })
}

/// Puts the same text at each of these places, which come from `Simple::start`.
pub fn insert(line: &str, places: &[usize], text: &str) -> String {
    let mut places = places.to_vec();
    places.sort_unstable();
    let mut result = String::with_capacity(line.len() + places.len() * text.len());
    let mut copied = 0;
    for place in places {
        result.push_str(&line[copied..place]);
        result.push_str(text);
        copied = place;
    }
    result.push_str(&line[copied..]);
    result
}

/// The same text as one word of a shell line.
pub fn quote(text: &str) -> String {
    let plain = |letter: char| letter.is_ascii_alphanumeric() || "/._-+,:@%".contains(letter);
    if !text.is_empty() && text.chars().all(plain) {
        text.to_owned()
    } else {
        format!("'{}'", text.replace('\'', r"'\''"))
    }
}

/// Words that start or end a larger construction when they are where a command would be.
const RESERVED: &[&str] = &[
    "if", "then", "else", "elif", "fi", "for", "while", "until", "do", "done", "case", "esac", "select", "function",
    "coproc", "{", "}", "[[",
];
const SHELLS: &[&str] = &["sh", "bash", "zsh", "dash", "ksh", "fish"];
/// More parentheses than anybody writes.
const DEEPEST: usize = 20;

struct Word<'a> {
    start: usize,
    raw: &'a str,
    /// The word without its quotes, unless the shell still has to expand it.
    plain: Option<String>,
}

impl Word<'_> {
    /// Whether it is like `NAME=value`.
    fn is_assignment(&self) -> bool {
        let Some((name, _)) = self.raw.split_once('=') else { return false };
        let name = name.strip_suffix('+').unwrap_or(name);
        name.starts_with(|first: char| first.is_ascii_alphabetic() || first == '_')
            && name.chars().all(|letter| letter.is_ascii_alphanumeric() || letter == '_')
    }

    /// Whether it is, or could turn out to be, something like `-i`.
    fn may_be_option(&self) -> bool {
        self.raw.starts_with(['-', '\'', '"', '\\', '$', '`'])
    }
}

struct Reader<'a> {
    text: &'a str,
    at: usize,
    inner: Vec<Simple>,
    background: bool,
}

impl<'a> Reader<'a> {
    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn eat(&mut self, expected: &str) -> bool {
        let found = self.rest().starts_with(expected);
        if found {
            self.at += expected.len();
        }
        found
    }

    /// Goes past the next one of `wanted` and returns what was before it.
    fn until(&mut self, wanted: char) -> Result<&'a str, Unclear> {
        let (before, _) = self.rest().split_once(wanted).ok_or(Unclear("an open quote"))?;
        self.at += before.len() + wanted.len_utf8();
        Ok(before)
    }

    fn skip_blanks(&mut self) {
        while self.eat(" ") || self.eat("\t") || self.eat("\\\n") {}
        if self.peek() == Some('#') {
            self.at += self.rest().find('\n').unwrap_or(self.rest().len());
        }
    }

    /// In `2>file` the number belongs to the redirection.
    fn skip_number(&mut self) {
        let after = self.rest().trim_start_matches(|letter: char| letter.is_ascii_digit());
        if after.starts_with(['<', '>']) {
            self.at = self.text.len() - after.len();
        }
    }

    /// Commands up to the end, or up to the parenthesis that closes them.
    fn list(&mut self, depth: usize, closed: bool) -> Result<Vec<Simple>, Unclear> {
        if depth > DEEPEST {
            return Err(Unclear("too many parentheses"));
        }
        let mut commands = Vec::new();
        let mut owed = false;
        loop {
            self.skip_blanks();
            match self.peek() {
                Some('\n') => {
                    self.at += 1;
                    continue;
                }
                None if closed => return Err(Unclear("an open parenthesis")),
                None => break,
                Some(')') if closed => {
                    self.at += 1;
                    break;
                }
                Some('(') => {
                    self.group(depth, &mut commands)?;
                    owed = self.separator()?.1;
                }
                Some(_) => {
                    let mut command = self.simple(depth)?;
                    (command.next, owed) = self.separator()?;
                    commands.push(command);
                }
            }
        }
        if owed {
            return Err(Unclear("nothing after an operator"));
        }
        if closed && commands.is_empty() {
            return Err(Unclear("empty parentheses"));
        }
        Ok(commands)
    }

    fn group(&mut self, depth: usize, commands: &mut Vec<Simple>) -> Result<(), Unclear> {
        self.at += 1;
        if self.peek() == Some('(') {
            return Err(Unclear("arithmetic"));
        }
        commands.extend(self.list(depth + 1, true)?);
        loop {
            self.skip_blanks();
            self.skip_number();
            match self.peek() {
                Some('<' | '>') => self.redirection()?,
                Some('&') if self.rest().starts_with("&>") => self.redirection()?,
                None | Some('\n' | ';' | '&' | '|' | ')') => return Ok(()),
                Some(_) => return Err(Unclear("a word after a parenthesis")),
            }
        }
    }

    /// Goes past the operator between two commands. Also says whether another command has to follow.
    fn separator(&mut self) -> Result<(Next, bool), Unclear> {
        let found = if self.eat("&&") {
            (Next::And, true)
        } else if self.eat("||") {
            (Next::Or, true)
        } else if self.eat("|&") || self.eat("|") {
            (Next::Pipe, true)
        } else if self.eat("&") {
            self.background = true;
            (Next::Background, false)
        } else if self.eat(";") || self.eat("\n") {
            (Next::Then, false)
        } else {
            return Ok((Next::End, false));
        };
        // `;;`, `;&`, `&|` and `&!` belong to `case` and to zsh.
        let odd = matches!(self.peek(), Some(';' | '&' | '|')) || (found.0 == Next::Background && self.eat("!"));
        if odd { Err(Unclear("an unusual operator")) } else { Ok(found) }
    }

    fn simple(&mut self, depth: usize) -> Result<Simple, Unclear> {
        let mut words = Vec::new();
        let mut redirected = false;
        loop {
            self.skip_blanks();
            self.skip_number();
            match self.peek() {
                None | Some('\n' | ';' | '|' | ')') => break,
                Some('&') if !self.rest().starts_with("&>") => break,
                Some('<' | '>' | '&') => {
                    self.redirection()?;
                    redirected = true;
                }
                Some(_) => words.push(self.word()?),
            }
        }
        if words.is_empty() && !redirected {
            return Err(Unclear("nothing before an operator"));
        }
        resolve(&words, depth)
    }

    fn redirection(&mut self) -> Result<(), Unclear> {
        let here = self.rest();
        if here.starts_with("<(") || here.starts_with(">(") {
            return Err(Unclear("a process substitution"));
        }
        if here.starts_with("<<") && !here.starts_with("<<<") {
            return Err(Unclear("a text inside the command"));
        }
        const OPERATORS: &[&str] = &["&>>", "&>", "<<<", "<>", "<&", ">>", ">&", ">|", "<", ">"];
        if !OPERATORS.iter().any(|operator| self.eat(operator)) {
            return Err(Unclear("an unusual redirection"));
        }
        if matches!(self.peek(), Some('!' | '|')) {
            return Err(Unclear("an unusual redirection"));
        }
        self.skip_blanks();
        match self.peek() {
            None | Some('\n' | ';' | '&' | '|' | '<' | '>' | '(' | ')') => Err(Unclear("a redirection to nowhere")),
            Some(_) => self.word().map(drop),
        }
    }

    fn word(&mut self) -> Result<Word<'a>, Unclear> {
        let start = self.at;
        let mut text = String::new();
        let mut plain = self.peek() != Some('=');
        while let Some(letter) = self.peek() {
            match letter {
                ' ' | '\t' | '\n' | ';' | '&' | '|' | '<' | '>' | ')' => break,
                '(' => return Err(Unclear("a function, a list or a pattern")),
                '\'' => {
                    self.at += 1;
                    text.push_str(self.until('\'')?);
                }
                '"' => plain &= self.double_quotes(&mut text)?,
                '\\' => {
                    self.at += 1;
                    let escaped = self.peek().ok_or(Unclear("a backslash at the end"))?;
                    self.at += escaped.len_utf8();
                    if escaped != '\n' {
                        text.push(escaped);
                    }
                }
                '$' => plain &= self.dollar(&mut text, false)?,
                '`' => {
                    self.backticks(false)?;
                    plain = false;
                }
                _ => {
                    plain &= !matches!(letter, '*' | '?' | '[' | '{' | '}');
                    text.push(letter);
                    self.at += letter.len_utf8();
                }
            }
        }
        Ok(Word { start, raw: &self.text[start..self.at], plain: plain.then_some(text) })
    }

    /// Whether what is between the quotes stands for itself.
    fn double_quotes(&mut self, text: &mut String) -> Result<bool, Unclear> {
        self.at += 1;
        let mut plain = true;
        loop {
            match self.peek().ok_or(Unclear("an open quote"))? {
                '"' => {
                    self.at += 1;
                    return Ok(plain);
                }
                '\\' => {
                    self.at += 1;
                    let escaped = self.peek().ok_or(Unclear("an open quote"))?;
                    self.at += escaped.len_utf8();
                    if !matches!(escaped, '$' | '`' | '"' | '\\' | '\n') {
                        text.push('\\');
                    }
                    if escaped != '\n' {
                        text.push(escaped);
                    }
                }
                '$' => plain &= self.dollar(text, true)?,
                '`' => {
                    self.backticks(true)?;
                    plain = false;
                }
                letter => {
                    text.push(letter);
                    self.at += letter.len_utf8();
                }
            }
        }
    }

    /// Goes past a `$` and what belongs to it. Whether it stands for itself.
    fn dollar(&mut self, text: &mut String, quoted: bool) -> Result<bool, Unclear> {
        self.at += 1;
        match self.peek() {
            Some('(') if self.rest().starts_with("((") => self.arithmetic()?,
            Some('(') => {
                self.at += 1;
                let commands = self.list(1, true)?;
                self.inner.extend(commands);
            }
            Some('{') => self.braces()?,
            Some('\'') if !quoted => self.escaped_quotes()?,
            Some('"') if !quoted => return Err(Unclear("a translated text")),
            Some('[') => return Err(Unclear("arithmetic")),
            // The number of the last background process, which would be ours instead of the program's.
            Some('!') => return Err(Unclear("the number of a process")),
            Some(letter) if letter.is_alphanumeric() || "_@*#?-$".contains(letter) => self.at += letter.len_utf8(),
            _ => {
                text.push('$');
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn arithmetic(&mut self) -> Result<(), Unclear> {
        let mut open = 0_usize;
        for (index, letter) in self.rest().char_indices() {
            match letter {
                '(' => open += 1,
                ')' => open -= 1,
                '\'' | '"' | '`' | '\\' | '{' | '\n' | '#' => break,
                _ => {}
            }
            if open == 0 {
                let whole = self.rest()[..=index].ends_with("))");
                self.at += index + 1;
                return if whole { Ok(()) } else { Err(Unclear("arithmetic")) };
            }
        }
        Err(Unclear("arithmetic"))
    }

    /// `${name}` and its simpler variations.
    fn braces(&mut self) -> Result<(), Unclear> {
        let mut open = 0_usize;
        for (index, letter) in self.rest().char_indices() {
            match letter {
                '{' => open += 1,
                '}' => open -= 1,
                '\'' | '"' | '`' | '\\' | '(' | '\n' => break,
                _ => {}
            }
            if open == 0 {
                self.at += index + 1;
                return Ok(());
            }
        }
        Err(Unclear("an elaborate variable"))
    }

    /// `$'...'`, where a backslash can escape the quote.
    fn escaped_quotes(&mut self) -> Result<(), Unclear> {
        self.at += 1;
        loop {
            let letter = self.peek().ok_or(Unclear("an open quote"))?;
            self.at += letter.len_utf8();
            match letter {
                '\'' => return Ok(()),
                '\\' => self.at += self.peek().map_or(0, char::len_utf8),
                _ => {}
            }
        }
    }

    fn backticks(&mut self, quoted: bool) -> Result<(), Unclear> {
        self.at += 1;
        let inside = self.until('`')?;
        if inside.contains('\\') || (quoted && inside.contains('"')) {
            return Err(Unclear("quotes inside backticks"));
        }
        let line = read(inside)?;
        self.inner.extend(line.commands);
        self.inner.extend(line.inner);
        self.background |= line.background;
        Ok(())
    }
}

/// Finds the program behind the words that may come before it.
fn resolve(words: &[Word], depth: usize) -> Result<Simple, Unclear> {
    let mut index = 0;
    // Whether the shell still reads the next word as its own, and not as an argument of `nohup` and the like.
    let mut ours = true;
    loop {
        while ours && words.get(index).is_some_and(Word::is_assignment) {
            index += 1;
        }
        let Some(word) = words.get(index) else { break };
        if ours && RESERVED.contains(&word.raw) {
            return Err(Unclear("a larger construction"));
        }
        let Some(program) = word.plain.as_deref() else { break };
        let after = index + 1;
        let next = match program {
            "!" if ours && word.raw == "!" => Some(after),
            "time" => program_after(words, after),
            "nohup" | "command" | "exec" => {
                ours = false;
                program_after(words, after)
            }
            "env" => {
                ours = false;
                let sets = |word: &&Word| word.plain.is_some() && word.is_assignment();
                program_after(words, after + words[after..].iter().take_while(sets).count())
            }
            "eval" | "alias" => return Err(Unclear("a command that changes other commands")),
            _ => None,
        };
        match next {
            Some(next) => index = next,
            None => break,
        }
    }
    let program = words.get(index).and_then(|word| word.plain.clone());
    let arguments = words.get(index + 1..).unwrap_or_default();
    let name = program.as_deref().and_then(|program| program.rsplit('/').next());
    if name.is_some_and(|name| SHELLS.contains(&name)) && runs_a_text(arguments) {
        return Err(Unclear("a command inside a text"));
    }
    Ok(Simple {
        start: words.get(index).map_or(0, |word| word.start),
        program,
        args: arguments.iter().map(|word| word.plain.clone().unwrap_or_else(|| word.raw.to_owned())).collect(),
        next: Next::End,
        depth,
    })
}

/// The place of the program that `time` and the like start, unless they were given options.
fn program_after(words: &[Word], index: usize) -> Option<usize> {
    words.get(index).is_some_and(|word| !word.may_be_option()).then_some(index)
}

/// `bash -c '...'`, also as `-lc` and after other options.
fn runs_a_text(arguments: &[Word]) -> bool {
    arguments.iter().any(|word| word.raw.starts_with('-') && !word.raw.starts_with("--") && word.raw.contains('c'))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Puts `RUN` in front of each `dotnet`, or says why not.
    fn marked(line: &str) -> Result<String, &'static str> {
        let read = read(line).map_err(|unclear| unclear.0)?;
        let places: Vec<usize> = read
            .commands
            .iter()
            .filter(|command| command.program.as_deref().is_some_and(|program| program.ends_with("dotnet")))
            .map(|command| command.start)
            .collect();
        Ok(insert(line, &places, "RUN "))
    }

    #[test]
    fn the_place_is_right_before_the_program() {
        for (line, expected) in [
            ("dotnet test", "RUN dotnet test"),
            ("  dotnet\ttest  # dotnet", "  RUN dotnet\ttest  # dotnet"),
            ("cd src && dotnet test", "cd src && RUN dotnet test"),
            ("A=1 B=\"$C d\" dotnet test", "A=1 B=\"$C d\" RUN dotnet test"),
            ("env A=1 dotnet test", "env A=1 RUN dotnet test"),
            ("time env A=1 nohup command dotnet test", "time env A=1 nohup command RUN dotnet test"),
            ("time A=1 dotnet b; exec dotnet b", "time A=1 RUN dotnet b; exec RUN dotnet b"),
            ("! dotnet test", "! RUN dotnet test"),
            ("dotnet a||dotnet b;dotnet c|cat", "RUN dotnet a||RUN dotnet b;RUN dotnet c|cat"),
            ("dotnet a\ndotnet b & dotnet c", "RUN dotnet a\nRUN dotnet b & RUN dotnet c"),
            ("(cd x && dotnet test) > log 2>&1", "(cd x && RUN dotnet test) > log 2>&1"),
            (">log dotnet test 2>&1 | tail -5", ">log RUN dotnet test 2>&1 | tail -5"),
            ("dotnet test &> log; dotnet b", "RUN dotnet test &> log; RUN dotnet b"),
            ("'dotnet' test", "RUN 'dotnet' test"),
            ("\\dotnet test", "RUN \\dotnet test"),
            ("~/bin/dotnet test", "RUN ~/bin/dotnet test"),
            ("dotnet \\\n  test && \\\n  dotnet b", "RUN dotnet \\\n  test && \\\n  RUN dotnet b"),
            ("echo 'a && dotnet b' \"; dotnet c\" \\; dotnet d", "echo 'a && dotnet b' \"; dotnet c\" \\; dotnet d"),
            (
                "dotnet test --filter \"$(cat list)\" $((1 + 2)) ${x:-y}",
                "RUN dotnet test --filter \"$(cat list)\" $((1 + 2)) ${x:-y}",
            ),
            ("echo ção; dotnet test", "echo ção; RUN dotnet test"),
            ("out=$(dotnet test)", "out=$(dotnet test)"),
            ("echo dotnet test", "echo dotnet test"),
            ("command -v dotnet && dotnet test", "command -v dotnet && RUN dotnet test"),
            ("env -i dotnet test", "env -i dotnet test"),
            ("$tool dotnet; {a,dotnet} b; =dotnet c", "$tool dotnet; {a,dotnet} b; =dotnet c"),
            ("bash build.sh && dotnet test", "bash build.sh && RUN dotnet test"),
            ("exec 3>&1; dotnet test >&3", "exec 3>&1; RUN dotnet test >&3"),
            ("", ""),
        ] {
            assert_eq!(marked(line).as_deref(), Ok(expected), "{line}");
        }
    }

    #[test]
    fn what_is_not_understood_is_left_alone() {
        for line in [
            "dotnet test <<EOF\nx\nEOF",
            "dotnet 'test",
            "dotnet \"test",
            "dotnet test \\",
            "dotnet test &&",
            "&& dotnet test",
            "dotnet test ;; dotnet b",
            "(dotnet test",
            "dotnet test)",
            "()",
            "build() { dotnet test; }; build",
            "function build { dotnet test; }",
            "if dotnet build; then dotnet test; fi",
            "for x in a b; do dotnet test; done",
            "{ dotnet test; }",
            "[[ -f x ]] && dotnet test",
            "((x = 1)); dotnet test",
            "eval 'dotnet test'",
            "alias dotnet=true; dotnet test",
            "bash -c 'dotnet test'",
            "/bin/zsh -euo pipefail -lc 'dotnet test'",
            "diff <(dotnet a) <(dotnet b)",
            "list=(a b); dotnet test",
            "dotnet test & kill $!",
            "dotnet test &! echo",
            "dotnet test >! log",
            "dotnet \"`echo \"a\"`\"",
            "echo $(dotnet test",
            "dotnet ${x:-'a}'}",
            "dotnet test\r\n",
        ] {
            assert!(marked(line).is_err(), "{line}: {:?}", marked(line));
        }
        let deep = format!("{}dotnet{}", "( ".repeat(30), " )".repeat(30));
        assert!(marked(&deep).is_err());
    }

    #[test]
    fn arguments_come_without_quotes_when_they_are_plain() {
        let line = read("A=1 dotnet test 'a b' \"c \\\" d\" \"$x y\" *.cs $'q' 2>&1").unwrap();
        let [command] = line.commands.as_slice() else { panic!("{line:?}") };
        assert_eq!(command.program.as_deref(), Some("dotnet"));
        assert_eq!(command.args, ["test", "a b", "c \" d", "\"$x y\"", "*.cs", "$'q'"]);
    }

    #[test]
    fn a_quoted_text_is_one_word() {
        for text in ["/home/me/.powercrew/bin", "/my games/it's $5", "", "a*", "ção"] {
            let line = format!("dotnet {}", quote(text));
            assert_eq!(read(&line).unwrap().commands[0].args, [text]);
        }
        assert_eq!(quote("/plain/path"), "/plain/path");
    }

    #[test]
    fn what_follows_and_how_deep_it_is_are_told() {
        let line = read("cd a && (dotnet a; dotnet b) | tail & wait").unwrap();
        let shape: Vec<(Next, usize)> = line.commands.iter().map(|command| (command.next, command.depth)).collect();
        let expected = [(Next::And, 0), (Next::Then, 1), (Next::End, 1), (Next::Background, 0), (Next::End, 0)];
        assert_eq!(shape, expected);
    }

    #[test]
    fn a_part_sent_to_the_background_is_seen_wherever_it_is() {
        for (line, expected) in [
            ("dotnet run & sleep 5", true),
            ("(cd web && dotnet run) & sleep 5", true),
            ("(cd web && dotnet run) > log 2>&1 &", true),
            ("dotnet run 2>&1 | tee log &", true),
            ("dotnet build && echo ok &", true),
            ("echo `dotnet run & wait` $(dotnet run & wait)", true),
            ("echo $(dotnet run & wait)", true),
            ("dotnet build && dotnet test > log 2>&1 || echo '&' # &", false),
            ("dotnet test &> log", false),
        ] {
            assert_eq!(read(line).unwrap().background, expected, "{line}");
        }
    }

    #[test]
    fn commands_inside_a_substitution_are_seen_apart() {
        let line = read("echo $(cd x && dotnet a) \"$(dotnet b)\" `dotnet c`").unwrap();
        assert_eq!(line.commands.len(), 1);
        let inner: Vec<&str> = line.inner.iter().filter_map(|command| command.program.as_deref()).collect();
        assert_eq!(inner, ["cd", "dotnet", "dotnet", "dotnet"]);
    }
}
