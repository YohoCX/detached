//! Reads a script and runs it at once; what is not `live` is only read.

use std::mem::replace;
use std::rc::Rc;

use serde_json::Value;

use super::super::fill::Scope;
use super::lex::{Kind, Token, lex};
use super::value::{Function, Hash, Js, data, list, number, parse_int};
use super::{Around, Made, Notes};

/// All that Detached gives a script.
const HOST: &str = "client.global.set client.global.get client.global.clear client.global.isEmpty \
    client.test client.assert client.log response.status response.body response.headers.valueOf \
    response.contentType.mimeType request.variables.get request.variables.set \
    request.environment.get JSON.parse JSON.stringify parseInt String Number crypto.sha256 \
    crypto.sha1 crypto.md5 crypto.hmac.sha256";

const METHODS: &str = "split includes startsWith endsWith slice substring trim replace toLowerCase \
    toUpperCase map filter join withTextSecret updateWithText digest toHex toBase64";

/// From the weakest to the strongest.
const LEVELS: [&[&str]; 6] = [
    &["||", "??"],
    &["&&"],
    &["===", "!==", "==", "!="],
    &["<", "<=", ">", ">="],
    &["+", "-"],
    &["*", "/", "%"],
];

/// Stands in the texts of a script that is only read for what a run puts there.
pub const HOLE: &str = "…";

const MAX_STEPS: usize = 100_000;
const MAX_TEXT: usize = 1 << 20;
const MAX_NESTED: usize = 60;
const MAX_NAMES: usize = 500;

/// Why a script stopped, and its line from 0.
pub struct Stop {
    pub line: usize,
    pub why: String,
}

type Done<T> = Result<T, Stop>;

struct Run<'a> {
    text: &'a str,
    tokens: Vec<Token>,
    at: usize,
    live: bool,
    around: Around<'a>,
    made: &'a mut Made,
    notes: Notes,
    names: Rc<Vec<(String, Js)>>,
    returned: Js,
    steps: usize,
    new_text: usize,
    nested: usize,
    /// How many functions and how many `client.test` are around.
    functions: usize,
    tests: usize,
}

pub fn run(text: &str, around: Around, made: &mut Made, live: bool) -> Done<Notes> {
    let mut run = Run {
        text,
        tokens: lex(text),
        at: 0,
        live,
        around,
        made,
        notes: Notes::default(),
        names: Rc::default(),
        returned: Js::Undefined,
        steps: 0,
        new_text: 0,
        nested: 0,
        functions: 0,
        tests: 0,
    };
    run.tokens.retain(|token| token.kind != Kind::Comment);
    run.statements()?;
    if run.at < run.tokens.len() {
        return run.odd();
    }
    Ok(run.notes)
}

impl Run<'_> {
    fn stop<T>(&self, why: impl Into<String>) -> Done<T> {
        let why = why.into();
        let token = self.tokens.get(self.at.saturating_sub(1));
        let line = token.map_or(0, |token| token.line);
        Err(Stop { line, why })
    }

    /// The next word is not one that is understood.
    fn odd<T>(&mut self) -> Done<T> {
        let word = self
            .tokens
            .get(self.at)
            .map(|token| &self.text[token.span.clone()]);
        let word = word.map(|word| word.chars().take(40).collect::<String>());
        self.at += 1;
        self.stop(word.map_or("a script without its end".into(), |word| {
            format!("`{word}`")
        }))
    }

    fn step(&mut self, steps: usize) -> Done<()> {
        self.steps += 1 + steps;
        let is_much = self.steps > MAX_STEPS || self.new_text > MAX_TEXT;
        if is_much || self.nested > MAX_NESTED || self.names.len() > MAX_NAMES {
            return self.stop("a script this large");
        }
        Ok(())
    }

    /// Counts the text of a value just made.
    fn made(&mut self, made: Result<Js, String>) -> Done<Js> {
        let made = made.or_else(|why| self.stop(why))?;
        self.new_text += match &made {
            Js::Hash(hash) => hash.text.len(),
            made => made.value().as_str().map_or(0, str::len),
        };
        self.step(made.value().as_array().map_or(0, Vec::len) / 16)?;
        Ok(made)
    }

    fn nest<T>(&mut self, read: impl FnOnce(&mut Self) -> Done<T>) -> Done<T> {
        self.nested += 1;
        let read = self.step(0).and_then(|()| read(self));
        self.nested -= 1;
        read
    }

    /// Runs the next part when `is`, else only reads it.
    fn only_if<T>(&mut self, is: bool, read: impl FnOnce(&mut Self) -> Done<T>) -> Done<T> {
        let was = self.live;
        self.live &= is;
        let value = read(self);
        if !is {
            self.live = was;
        }
        value
    }

    fn is(&self, mark: &str) -> bool {
        let token = self.tokens.get(self.at);
        token.is_some_and(|token| matches!(token.kind, Kind::Mark(own) if own == mark))
    }

    fn eat(&mut self, mark: &str) -> bool {
        let is = self.is(mark);
        self.at += usize::from(is);
        is
    }

    fn expect(&mut self, mark: &str) -> Done<()> {
        if self.eat(mark) { Ok(()) } else { self.odd() }
    }

    /// The next word, empty when there is none.
    fn word(&self) -> String {
        let token = self.tokens.get(self.at);
        let word = token.filter(|token| token.kind == Kind::Name);
        word.map_or("", |token| &self.text[token.span.clone()])
            .to_owned()
    }

    fn name(&mut self) -> Done<String> {
        let word = self.word();
        if word.is_empty() {
            return self.odd();
        }
        self.at += 1;
        Ok(word)
    }

    fn statements(&mut self) -> Done<()> {
        let names = self.names.len();
        while self.at < self.tokens.len() && !self.is("}") {
            if !self.eat(";") {
                self.nest(Self::statement)?;
            }
        }
        Rc::make_mut(&mut self.names).truncate(names);
        Ok(())
    }

    fn block(&mut self) -> Done<()> {
        self.expect("{")?;
        self.statements()?;
        self.expect("}")
    }

    fn statement(&mut self) -> Done<()> {
        match self.word().as_str() {
            "const" | "let" | "var" => loop {
                self.at += 1;
                let name = self.name()?;
                let value = match self.eat("=") {
                    true => self.expression()?,
                    false => Js::Undefined,
                };
                Rc::make_mut(&mut self.names).push((name, value));
                if !self.is(",") {
                    break;
                }
            },
            "if" => {
                self.at += 1;
                self.expect("(")?;
                let is = self.expression()?.is_true();
                self.expect(")")?;
                self.only_if(is, Self::branch)?;
                if self.word() == "else" {
                    self.at += 1;
                    self.only_if(!is, Self::branch)?;
                }
                return Ok(());
            }
            "return" if self.functions > 0 => {
                self.at += 1;
                let value = match self.is_end() {
                    true => Js::Undefined,
                    false => self.expression()?,
                };
                if replace(&mut self.live, false) {
                    self.returned = value;
                }
            }
            _ if self.is("{") => return self.block(),
            _ => drop(self.expression()?),
        }
        if self.is_end() { Ok(()) } else { self.odd() }
    }

    fn branch(&mut self) -> Done<()> {
        self.nest(Self::statement)?;
        self.eat(";");
        Ok(())
    }

    /// A `;`, or a new line in its place.
    fn is_end(&self) -> bool {
        let last = self.tokens[self.at - 1].line;
        let next = self.tokens.get(self.at);
        self.is(";") || self.is("}") || next.is_none_or(|next| next.line > last)
    }

    fn expression(&mut self) -> Done<Js> {
        self.nest(|run| {
            let value = run.binary(0)?;
            if !run.eat("?") {
                return Ok(value);
            }
            let is = value.is_true();
            let yes = run.only_if(is, Self::expression)?;
            run.expect(":")?;
            let no = run.only_if(!is, Self::expression)?;
            Ok(if is { yes } else { no })
        })
    }

    fn binary(&mut self, level: usize) -> Done<Js> {
        let Some(marks) = LEVELS.get(level) else {
            return self.unary();
        };
        let mut left = self.binary(level + 1)?;
        while let Some(mark) = marks.iter().find(|mark| self.is(mark)) {
            self.at += 1;
            let goes_on = match *mark {
                "&&" => left.is_true(),
                "||" => !left.is_true(),
                "??" => left.is_nothing(),
                _ => true,
            };
            let right = self.only_if(goes_on, |run| run.binary(level + 1))?;
            left = match *mark {
                _ if !goes_on => left,
                "&&" | "||" | "??" => right,
                _ if self.live => self.made(left.binary(mark, &right))?,
                _ => Js::Undefined,
            };
        }
        Ok(left)
    }

    fn unary(&mut self) -> Done<Js> {
        if self.eat("!") {
            return Ok(data(!self.nest(Self::unary)?.is_true()));
        }
        if self.eat("-") {
            return Ok(number(-self.nest(Self::unary)?.number()));
        }
        let mut value = self.primary()?;
        let was = self.live;
        loop {
            let is_optional = self.eat("?.");
            self.live &= !(is_optional && value.is_nothing());
            value = if self.eat("[") {
                let index = self.expression()?.text();
                self.expect("]")?;
                self.member(&value, &index)?
            } else if is_optional || self.eat(".") {
                let name = self.name()?;
                if !self.is("(") {
                    self.member(&value, &name)?
                } else if METHODS.split(' ').any(|own| own == name) {
                    let args = self.arguments()?;
                    self.method(&value, &name, &args)?
                } else {
                    self.at -= 1;
                    return self.odd();
                }
            } else if self.is("(") {
                let is_test = usize::from(matches!(value, Js::Host("client.test")));
                self.tests += is_test;
                let args = self.arguments();
                self.tests -= is_test;
                self.call(&value, &args?)?
            } else {
                self.live = was;
                return Ok(value);
            };
        }
    }

    fn member(&mut self, value: &Js, name: &str) -> Done<Js> {
        match self.live {
            true => value.member(name).or_else(|why| self.stop(why)),
            false => Ok(Js::Undefined),
        }
    }

    fn method(&mut self, value: &Js, name: &str, args: &[Js]) -> Done<Js> {
        let (Value::Array(all), "map" | "filter", true) = (value.value(), name, self.live) else {
            let text = value.value().as_str().unwrap_or_default();
            self.step(text.len() / 1024)?;
            let made = self.live.then(|| value.method(name, args));
            return self.made(made.unwrap_or(Ok(Js::Undefined)));
        };
        let mut made = Vec::new();
        for (at, one) in all.iter().enumerate() {
            let one = data(one.clone());
            let test = args.first().unwrap_or(&Js::Undefined);
            let value = self.call(test, &[one.clone(), data(at)])?;
            if name == "map" {
                made.push(value);
            } else if value.is_true() {
                made.push(one);
            }
        }
        Ok(list(made))
    }

    fn call(&mut self, value: &Js, args: &[Js]) -> Done<Js> {
        match value {
            Js::Host(path) if !self.live => {
                self.notes.add(path, args, self.tests > 0);
                Ok(Js::Undefined)
            }
            _ if !self.live => Ok(Js::Undefined),
            Js::Host(path) => {
                let made = self.host(path, args);
                self.made(made)
            }
            Js::Function(function) => {
                let at = replace(&mut self.at, function.body);
                let value = self.body(function, args);
                (self.at, self.live) = (at, true);
                value
            }
            _ => self.stop("What is called here is not a function"),
        }
    }

    fn arguments(&mut self) -> Done<Vec<Js>> {
        self.expect("(")?;
        self.list(")")
    }

    fn list(&mut self, end: &str) -> Done<Vec<Js>> {
        let mut all = Vec::new();
        while !self.eat(end) {
            all.push(self.expression()?);
            if !self.is(end) {
                self.expect(",")?;
            }
        }
        Ok(all)
    }

    fn primary(&mut self) -> Done<Js> {
        let start = self.at;
        let params = match self.eat("(") {
            true => self.params(),
            false => self.name().map(|name| vec![name]),
        };
        if let Ok(params) = params
            && self.eat("=>")
        {
            return self.function(params, self.is("{"));
        }
        self.at = start + 1;
        match self.tokens.get(start).map(|token| token.kind.clone()) {
            Some(Kind::Name) => self.named(start),
            Some(Kind::Number(n)) => Ok(number(n)),
            Some(Kind::Text(text)) => Ok(data(text)),
            Some(Kind::Mark("[")) => Ok(list(self.list("]")?)),
            Some(Kind::Mark("{")) => self.object(),
            Some(Kind::Mark("`")) => self.template(),
            Some(Kind::Mark("(")) => {
                let value = self.expression()?;
                self.expect(")")?;
                Ok(value)
            }
            _ => {
                self.at = start;
                self.odd()
            }
        }
    }

    fn named(&mut self, at: usize) -> Done<Js> {
        let word = &self.text[self.tokens[at].span.clone()];
        if let Some((_, value)) = self.names.iter().rfind(|(name, _)| name == word) {
            return Ok(value.clone());
        }
        match word {
            "true" | "false" => Ok(data(word == "true")),
            "null" => Ok(data(Value::Null)),
            "undefined" => Ok(Js::Undefined),
            "function" => {
                self.expect("(")?;
                let params = self.params()?;
                self.function(params, true)
            }
            _ => self.host_value(word.to_owned()),
        }
    }

    fn host_value(&mut self, mut path: String) -> Done<Js> {
        let response = self.around.response;
        let known = |path: &&str| response.is_some() || !path.starts_with("response.");
        let path = loop {
            if let Some(path) = HOST.split(' ').filter(known).find(|host| *host == path) {
                break path;
            }
            let inside = format!("{path}.");
            let mut hosts = HOST.split(' ').filter(known);
            if !hosts.any(|host| host.starts_with(&inside)) || !self.eat(".") {
                return self.stop(format!("`{path}`"));
            }
            path = inside + &self.word();
            self.at += 1;
        };
        Ok(match (path, response.filter(|_| self.live)) {
            ("response.status", Some(response)) => data(response.status),
            ("response.body", Some(response)) => response.body.clone(),
            ("response.contentType.mimeType", Some(response)) => {
                let kind = response.header("content-type").unwrap_or_default();
                data(kind.split(';').next().unwrap_or_default().trim())
            }
            _ => Js::Host(path),
        })
    }

    /// Names up to a `)`.
    fn params(&mut self) -> Done<Vec<String>> {
        let mut params = Vec::new();
        while !self.eat(")") {
            params.push(self.name()?);
            if !self.is(")") {
                self.expect(",")?;
            }
        }
        Ok(params)
    }

    fn function(&mut self, params: Vec<String>, is_block: bool) -> Done<Js> {
        let function = Function {
            params,
            body: self.at,
            is_block,
            names: self.names.clone(),
        };
        self.only_if(false, |run| run.body(&function, &[]))?;
        Ok(Js::Function(Rc::new(function)))
    }

    fn body(&mut self, function: &Function, args: &[Js]) -> Done<Js> {
        let mut names = Vec::clone(&function.names);
        let arg = |at: usize| args.get(at).cloned().unwrap_or(Js::Undefined);
        names.extend(
            function
                .params
                .iter()
                .enumerate()
                .map(|(at, name)| (name.clone(), arg(at))),
        );
        self.step(names.len() / 16)?;
        let names = replace(&mut self.names, Rc::new(names));
        let returned = replace(&mut self.returned, Js::Undefined);
        self.functions += 1;
        let value = self.nest(|run| match function.is_block {
            true => run.block().map(|()| run.returned.clone()),
            false => run.expression(),
        });
        self.functions -= 1;
        (self.names, self.returned) = (names, returned);
        value
    }

    fn template(&mut self) -> Done<Js> {
        let mut all = String::new();
        while !self.eat("`") {
            if self.eat("${") {
                let value = self.expression()?;
                self.expect("}")?;
                all += &if self.live { value.text() } else { HOLE.into() };
            } else if let Some(Kind::Text(text)) = self.tokens.get(self.at).map(|t| &t.kind) {
                all += text;
                self.at += 1;
            } else {
                return self.odd();
            }
        }
        self.made(Ok(data(all)))
    }

    fn object(&mut self) -> Done<Js> {
        let mut members = serde_json::Map::new();
        while !self.eat("}") {
            let name = match self.tokens.get(self.at).map(|token| &token.kind) {
                Some(Kind::Text(text)) => text.clone(),
                _ => self.word(),
            };
            if name.is_empty() {
                return self.odd();
            }
            self.at += 1;
            self.expect(":")?;
            members.insert(name, self.expression()?.json());
            if !self.is("}") {
                self.expect(",")?;
            }
        }
        Ok(data(members))
    }

    fn host(&mut self, path: &'static str, args: &[Js]) -> Result<Js, String> {
        let arg = |at: usize| args.get(at).unwrap_or(&Js::Undefined);
        let (first, name) = (arg(0), arg(0).text());
        let or_null = |text: Option<String>| data(text.map_or(Value::Null, Value::from));
        let made = &mut *self.made;
        let values = match path {
            "request.variables.set" => &mut made.own,
            _ => &mut made.globals,
        };
        Ok(match path {
            "client.global.set" | "request.variables.set" => {
                match arg(1).is_nothing() {
                    true => made.missed.push(name),
                    false => drop(values.insert(name, arg(1).text())),
                }
                Js::Undefined
            }
            "client.global.get" => or_null(values.get(&name).cloned()),
            "client.global.clear" => {
                values.remove(&name);
                Js::Undefined
            }
            "client.global.isEmpty" => data(values.is_empty()),
            "client.test" => {
                self.tests += 1;
                let failed = self.call(arg(1), &[]).err().map(|stop| stop.why);
                self.tests -= 1;
                self.made.checks.push((name, failed));
                Js::Undefined
            }
            "client.assert" => {
                let message = args.get(1).map_or("The check".into(), Js::text);
                match first.is_true() {
                    false => return Err(message),
                    true if self.tests == 0 => made.checks.push((message, None)),
                    true => {}
                }
                Js::Undefined
            }
            "client.log" => {
                let words: Vec<_> = args.iter().map(Js::text).collect();
                self.new_text += words.iter().map(String::len).sum::<usize>();
                made.log.push(words.join(" "));
                Js::Undefined
            }
            "response.headers.valueOf" => or_null(
                self.around
                    .response
                    .and_then(|response| response.header(&name)),
            ),
            "request.variables.get" => {
                let scope = self.around.scope;
                let in_file = || scope.variables.contains_key(&name);
                let own = made.own.get(&name).cloned();
                or_null(own.or_else(|| in_file().then(|| scope.for_script(&name))?))
            }
            "request.environment.get" => {
                let envs = self.around.scope.envs;
                let scope = Scope {
                    envs,
                    ..Scope::default()
                };
                or_null(scope.for_script(&name))
            }
            "JSON.parse" => match serde_json::from_str::<Value>(&name) {
                Ok(json) => data(json),
                Err(why) => return Err(format!("This is not JSON: {why}")),
            },
            "JSON.stringify" if args.len() > 1 => {
                return Err("`JSON.stringify` takes one value here".into());
            }
            "JSON.stringify" => data(first.value().to_string()),
            "parseInt" | "Number" if first.is_secret() => {
                return Err("A secret cannot be read as a number".into());
            }
            "parseInt" => number(parse_int(&name, arg(1).number())),
            "Number" => number(first.number()),
            "String" => data(name),
            kind => Js::Hash(Rc::new(Hash {
                kind,
                key: None,
                text: String::new(),
                sum: None,
            })),
        })
    }
}
