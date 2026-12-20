//! Recursive-descent parser for the host's GraphQL query subset and SDL.

use std::fmt;

use lex::{Kind, Lexer};

mod lex;
#[cfg(test)]
mod tests;

const MAX_NESTING: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Pos {
    pub line: usize,
    pub column: usize,
}

impl fmt::Display for Pos {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.line, self.column)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub pos: Pos,
    pub message: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "at {}: {}", self.pos, self.message)
    }
}

impl std::error::Error for ParseError {}

fn err<T>(pos: Pos, message: impl Into<String>) -> Result<T, ParseError> {
    Err(ParseError {
        pos,
        message: message.into(),
    })
}

#[derive(Debug, PartialEq)]
pub struct Document<'a> {
    pub definitions: Vec<Definition<'a>>,
}

#[derive(Debug, PartialEq)]
pub enum Definition<'a> {
    Operation(Operation<'a>),
    Fragment,
}

#[derive(Debug, PartialEq)]
pub enum Operation<'a> {
    Query(Query<'a>),
    Mutation,
    Subscription,
}

#[derive(Debug, PartialEq)]
pub struct Query<'a> {
    pub has_variables: bool,
    pub has_directives: bool,
    pub selection_set: SelectionSet<'a>,
}

pub type SelectionSet<'a> = Vec<Selection<'a>>;
pub type Arguments<'a> = Vec<(&'a str, Value<'a>)>;
pub type ObjectFields<'a> = Vec<(&'a str, Value<'a>)>;

#[derive(Debug, PartialEq)]
pub enum Selection<'a> {
    Field(Field<'a>),
    InlineFragment(SelectionSet<'a>),
    FragmentSpread,
}

#[derive(Debug, PartialEq)]
pub struct Field<'a> {
    pub position: Pos,
    pub alias: Option<&'a str>,
    pub name: &'a str,
    pub arguments: Arguments<'a>,
    pub has_directives: bool,
    pub selection_set: SelectionSet<'a>,
}

#[derive(Debug, PartialEq)]
pub enum Value<'a> {
    Variable(&'a str),
    Int(i64),
    Float(f64),
    String(String),
    Boolean(bool),
    Null,
    Enum(&'a str),
    List(Vec<Value<'a>>),
    Object(ObjectFields<'a>),
}

impl fmt::Display for Value<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Variable(v) => write!(f, "${v}"),
            Self::Int(n) => write!(f, "{n}"),
            Self::Float(n) => write!(f, "{n}"),
            Self::String(s) => write!(f, "{s:?}"),
            Self::Boolean(b) => write!(f, "{b}"),
            Self::Null => f.write_str("null"),
            Self::Enum(e) => f.write_str(e),
            Self::List(items) => {
                f.write_str("[")?;
                for (i, v) in items.iter().enumerate() {
                    write!(f, "{}{v}", if i > 0 { ", " } else { "" })?;
                }
                f.write_str("]")
            }
            Self::Object(fields) => {
                f.write_str("{")?;
                for (i, (k, v)) in fields.iter().enumerate() {
                    write!(f, "{}{k}: {v}", if i > 0 { ", " } else { "" })?;
                }
                f.write_str("}")
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Schema<'a> {
    pub objects: Vec<ObjectType<'a>>,
    pub enums: Vec<EnumType<'a>>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ObjectType<'a> {
    pub name: &'a str,
    pub fields: Vec<FieldDef<'a>>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct FieldDef<'a> {
    pub name: &'a str,
    pub arguments: Vec<ArgDef<'a>>,
    pub field_type: Type<'a>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ArgDef<'a> {
    pub name: &'a str,
    pub value_type: Type<'a>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct EnumType<'a> {
    pub name: &'a str,
    pub values: Vec<&'a str>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Type<'a> {
    Named(&'a str),
    List(Box<Type<'a>>),
    NonNull(Box<Type<'a>>),
}

impl fmt::Display for Type<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Named(n) => f.write_str(n),
            Self::List(t) => write!(f, "[{t}]"),
            Self::NonNull(t) => write!(f, "{t}!"),
        }
    }
}

pub fn parse_query(src: &str) -> Result<Document<'_>, ParseError> {
    Parser::new(src)?.parse_document()
}

pub fn parse_schema(src: &str) -> Result<Schema<'_>, ParseError> {
    Parser::new(src)?.parse_schema()
}

struct Parser<'a> {
    lexer: Lexer<'a>,
    cur: Kind<'a>,
    pos: Pos,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn new(src: &'a str) -> Result<Self, ParseError> {
        let mut lexer = Lexer::new(src);
        let (cur, pos) = lexer.next_token()?;
        Ok(Self {
            lexer,
            cur,
            pos,
            depth: 0,
        })
    }

    fn enter(&mut self) -> Result<(), ParseError> {
        self.depth += 1;
        if self.depth > MAX_NESTING {
            return err(self.pos, "nesting limit exceeded");
        }
        Ok(())
    }

    fn bump(&mut self) -> Result<Kind<'a>, ParseError> {
        let (next, pos) = self.lexer.next_token()?;
        self.pos = pos;
        Ok(std::mem::replace(&mut self.cur, next))
    }

    fn at(&self, b: u8) -> bool {
        self.cur == Kind::Punct(b)
    }

    fn eat(&mut self, b: u8) -> Result<bool, ParseError> {
        if self.at(b) {
            self.bump()?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    fn expect(&mut self, b: u8) -> Result<(), ParseError> {
        if self.eat(b)? {
            Ok(())
        } else {
            err(
                self.pos,
                format!("expected `{}`, found {}", b as char, self.cur),
            )
        }
    }

    fn expect_name(&mut self) -> Result<&'a str, ParseError> {
        if let Kind::Name(name) = &self.cur {
            let name = *name;
            self.bump()?;
            Ok(name)
        } else {
            err(self.pos, format!("expected name, found {}", self.cur))
        }
    }

    fn many<T>(
        &mut self,
        open: u8,
        close: u8,
        mut f: impl FnMut(&mut Self) -> Result<T, ParseError>,
    ) -> Result<Vec<T>, ParseError> {
        self.expect(open)?;
        let mut out = Vec::new();
        while !self.at(close) {
            out.push(f(self)?);
        }
        self.bump()?;
        Ok(out)
    }

    fn many1<T>(
        &mut self,
        open: u8,
        close: u8,
        what: &str,
        f: impl FnMut(&mut Self) -> Result<T, ParseError>,
    ) -> Result<Vec<T>, ParseError> {
        let pos = self.pos;
        let out = self.many(open, close, f)?;
        if out.is_empty() {
            return err(pos, format!("empty {what}"));
        }
        Ok(out)
    }

    fn parse_document(&mut self) -> Result<Document<'a>, ParseError> {
        let mut definitions = Vec::new();
        while self.cur != Kind::Eof {
            definitions.push(self.parse_definition()?);
        }
        if definitions.is_empty() {
            return err(self.pos, "empty query");
        }
        Ok(Document { definitions })
    }

    fn parse_definition(&mut self) -> Result<Definition<'a>, ParseError> {
        if self.at(b'{') {
            return Ok(Definition::Operation(Operation::Query(Query {
                has_variables: false,
                has_directives: false,
                selection_set: self.parse_selection_set()?,
            })));
        }
        let pos = self.pos;
        match self.expect_name()? {
            kw @ ("query" | "mutation" | "subscription") => {
                if matches!(&self.cur, Kind::Name(_)) {
                    self.bump()?;
                }
                let has_variables = self.parse_variable_defs()?;
                let has_directives = self.parse_directives()?;
                let selection_set = self.parse_selection_set()?;
                let op = match kw {
                    "query" => Operation::Query(Query {
                        has_variables,
                        has_directives,
                        selection_set,
                    }),
                    "mutation" => Operation::Mutation,
                    _ => Operation::Subscription,
                };
                Ok(Definition::Operation(op))
            }
            "fragment" => {
                let name_pos = self.pos;
                if self.expect_name()? == "on" {
                    return err(name_pos, "fragment cannot be named `on`");
                }
                let on_pos = self.pos;
                if self.expect_name()? != "on" {
                    return err(on_pos, "expected `on`");
                }
                self.expect_name()?;
                self.parse_directives()?;
                self.parse_selection_set()?;
                Ok(Definition::Fragment)
            }
            kw => err(pos, format!("unexpected `{kw}`, expected query or `{{`")),
        }
    }

    fn parse_variable_defs(&mut self) -> Result<bool, ParseError> {
        if !self.at(b'(') {
            return Ok(false);
        }
        self.many1(b'(', b')', "variable definitions", |p| {
            p.expect(b'$')?;
            p.expect_name()?;
            p.expect(b':')?;
            p.parse_type()?;
            if p.eat(b'=')? {
                p.parse_value()?;
            }
            p.parse_directives()?;
            Ok(())
        })?;
        Ok(true)
    }

    fn parse_directives(&mut self) -> Result<bool, ParseError> {
        let mut any = false;
        while self.eat(b'@')? {
            any = true;
            self.expect_name()?;
            if self.at(b'(') {
                self.parse_arguments()?;
            }
        }
        Ok(any)
    }

    fn parse_selection_set(&mut self) -> Result<SelectionSet<'a>, ParseError> {
        self.enter()?;
        let items = self.many1(b'{', b'}', "selection set", Self::parse_selection)?;
        self.depth -= 1;
        Ok(items)
    }

    fn parse_selection(&mut self) -> Result<Selection<'a>, ParseError> {
        if self.cur == Kind::Spread {
            self.bump()?;
            if let Kind::Name(name) = &self.cur {
                let name = *name;
                self.bump()?;
                if name != "on" {
                    self.parse_directives()?;
                    return Ok(Selection::FragmentSpread);
                }
                self.expect_name()?;
            }
            self.parse_directives()?;
            return Ok(Selection::InlineFragment(self.parse_selection_set()?));
        }
        let position = self.pos;
        let first = self.expect_name()?;
        let (alias, name) = if self.eat(b':')? {
            (Some(first), self.expect_name()?)
        } else {
            (None, first)
        };
        let arguments = if self.at(b'(') {
            self.parse_arguments()?
        } else {
            Vec::new()
        };
        let has_directives = self.parse_directives()?;
        let selection_set = if self.at(b'{') {
            self.parse_selection_set()?
        } else {
            Vec::new()
        };
        Ok(Selection::Field(Field {
            position,
            alias,
            name,
            arguments,
            has_directives,
            selection_set,
        }))
    }

    fn parse_arguments(&mut self) -> Result<Arguments<'a>, ParseError> {
        self.many1(b'(', b')', "argument list", |p| {
            let name = p.expect_name()?;
            p.expect(b':')?;
            Ok((name, p.parse_value()?))
        })
    }

    fn parse_value(&mut self) -> Result<Value<'a>, ParseError> {
        match &self.cur {
            Kind::Punct(b'$') => {
                self.bump()?;
                Ok(Value::Variable(self.expect_name()?))
            }
            Kind::Int(n) => {
                let n = *n;
                self.bump()?;
                Ok(Value::Int(n))
            }
            Kind::Float(f) => {
                let f = *f;
                self.bump()?;
                Ok(Value::Float(f))
            }
            Kind::Str(_) => {
                let pos = self.pos;
                if let Kind::Str(s) = self.bump()? {
                    Ok(Value::String(s))
                } else {
                    err(pos, "expected string")
                }
            }
            Kind::Name(n) => {
                let n = *n;
                self.bump()?;
                Ok(match n {
                    "true" => Value::Boolean(true),
                    "false" => Value::Boolean(false),
                    "null" => Value::Null,
                    _ => Value::Enum(n),
                })
            }
            Kind::Punct(b'[') => {
                self.enter()?;
                let items = self.many(b'[', b']', Self::parse_value)?;
                self.depth -= 1;
                Ok(Value::List(items))
            }
            Kind::Punct(b'{') => {
                self.enter()?;
                let fields = self.many(b'{', b'}', |p| {
                    let name = p.expect_name()?;
                    p.expect(b':')?;
                    Ok((name, p.parse_value()?))
                })?;
                self.depth -= 1;
                Ok(Value::Object(fields))
            }
            _ => err(self.pos, format!("expected value, found {}", self.cur)),
        }
    }

    fn parse_type(&mut self) -> Result<Type<'a>, ParseError> {
        self.enter()?;
        let ty = if self.eat(b'[')? {
            let inner = self.parse_type()?;
            self.expect(b']')?;
            Type::List(Box::new(inner))
        } else {
            Type::Named(self.expect_name()?)
        };
        self.depth -= 1;
        Ok(if self.eat(b'!')? {
            Type::NonNull(Box::new(ty))
        } else {
            ty
        })
    }

    fn parse_schema(&mut self) -> Result<Schema<'a>, ParseError> {
        let mut objects = Vec::new();
        let mut enums = Vec::new();
        let mut saw_any = false;
        while self.cur != Kind::Eof {
            saw_any = true;
            let pos = self.pos;
            match self.expect_name()? {
                "schema" => {
                    self.many1(b'{', b'}', "schema definition", |p| {
                        let op_pos = p.pos;
                        let op = p.expect_name()?;
                        if !matches!(op, "query" | "mutation" | "subscription") {
                            return err(op_pos, format!("unexpected schema operation `{op}`"));
                        }
                        p.expect(b':')?;
                        p.expect_name()?;
                        Ok(())
                    })?;
                }
                "type" => {
                    let name = self.expect_name()?;
                    let fields = self.many(b'{', b'}', Self::parse_field_def)?;
                    objects.push(ObjectType { name, fields });
                }
                "enum" => {
                    let name = self.expect_name()?;
                    let values = self.many(b'{', b'}', |p| {
                        let vpos = p.pos;
                        let val = p.expect_name()?;
                        if matches!(val, "true" | "false" | "null") {
                            return err(vpos, format!("invalid enum value `{val}`"));
                        }
                        Ok(val)
                    })?;
                    enums.push(EnumType { name, values });
                }
                other => return err(pos, format!("unexpected SDL definition `{other}`")),
            }
        }
        if !saw_any {
            return err(self.pos, "empty schema");
        }
        Ok(Schema { objects, enums })
    }

    fn parse_field_def(&mut self) -> Result<FieldDef<'a>, ParseError> {
        let name = self.expect_name()?;
        let arguments = if self.at(b'(') {
            self.many1(b'(', b')', "argument definitions", |p| {
                let name = p.expect_name()?;
                p.expect(b':')?;
                let value_type = p.parse_type()?;
                if p.eat(b'=')? {
                    p.parse_value()?;
                }
                Ok(ArgDef { name, value_type })
            })?
        } else {
            Vec::new()
        };
        self.expect(b':')?;
        Ok(FieldDef {
            name,
            arguments,
            field_type: self.parse_type()?,
        })
    }
}
