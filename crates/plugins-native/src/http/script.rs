//! The one script that is understood: `client.global.set("name", <a part of the response>)`.

#[derive(Debug, PartialEq, Eq)]
pub enum Source {
    /// A JSON pointer; empty means the whole body.
    Body(String),
    Header(String),
    Status,
}

/// `None` when the script does anything else.
pub fn captures(script: &str) -> Option<Vec<(String, Source)>> {
    let mut script = Script(script);
    let mut found = Vec::new();
    loop {
        script.skip()?;
        if script.0.is_empty() {
            return (!found.is_empty()).then_some(found);
        }
        found.push(script.set()?);
    }
}

struct Script<'a>(&'a str);

impl<'a> Script<'a> {
    /// Skips spaces and comments; `None` for a comment without an end.
    fn skip(&mut self) -> Option<()> {
        loop {
            self.0 = self.0.trim_start();
            if self.0.starts_with("//") {
                self.0 = self.0.split_once('\n').map_or("", |(_, rest)| rest);
            } else if let Some(rest) = self.0.strip_prefix("/*") {
                self.0 = rest.split_once("*/")?.1;
            } else {
                return Some(());
            }
        }
    }

    fn eat(&mut self, token: &str) -> Option<()> {
        self.skip()?;
        self.0 = self.0.strip_prefix(token)?;
        Some(())
    }

    fn string(&mut self) -> Option<&'a str> {
        self.skip()?;
        let quote = self.0.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let (text, rest) = self.0[1..].split_once(quote)?;
        self.0 = rest;
        (!text.is_empty() && !text.contains(['\\', '\n'])).then_some(text)
    }

    fn word(&mut self) -> Option<&'a str> {
        let end = self
            .0
            .find(|c: char| !c.is_alphanumeric() && !matches!(c, '_' | '$'))
            .unwrap_or(self.0.len());
        let (word, rest) = self.0.split_at(end);
        self.0 = rest;
        (!word.is_empty()).then_some(word)
    }

    fn set(&mut self) -> Option<(String, Source)> {
        self.eat("client.global.set")?;
        self.eat("(")?;
        let name = self.string()?.to_owned();
        self.eat(",")?;
        self.eat("response.")?;
        let source = match self.word()? {
            "status" => Source::Status,
            "headers" => {
                self.eat(".valueOf")?;
                self.eat("(")?;
                let header = self.string()?.to_owned();
                self.eat(")")?;
                Source::Header(header)
            }
            "body" => Source::Body(self.pointer()?),
            _ => return None,
        };
        self.eat(")")?;
        let _ = self.eat(";");
        Some((name, source))
    }

    fn pointer(&mut self) -> Option<String> {
        let mut pointer = String::new();
        loop {
            let step = if self.eat(".").is_some() {
                self.word()?
            } else if self.eat("[").is_some() {
                let step = match self.string() {
                    Some(key) => key,
                    None => self
                        .word()
                        .filter(|w| w.bytes().all(|b| b.is_ascii_digit()))?,
                };
                self.eat("]")?;
                step
            } else {
                return Some(pointer);
            };
            pointer.push('/');
            pointer.push_str(&step.replace('~', "~0").replace('/', "~1"));
        }
    }
}
