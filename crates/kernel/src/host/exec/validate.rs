use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use super::super::gql::{
    Definition, Document, FieldDef, ObjectType, Operation, Pos, Schema, Selection, Type,
    Value as Gql, parse_schema,
};

pub(super) const SDL: &str = include_str!("../schema.graphql");
const DEPTH: usize = 8;

static SCHEMA: LazyLock<Schema<'static>> =
    LazyLock::new(|| parse_schema(SDL).expect("the SDL parses"));

pub(super) fn objects() -> &'static [ObjectType<'static>] {
    &SCHEMA.objects
}

pub(super) fn field(ty: &str, name: &str) -> Option<&'static FieldDef<'static>> {
    let o = objects().iter().find(|o| o.name == ty)?;
    o.fields.iter().find(|f| f.name == name)
}

fn values(ty: &str) -> Option<&'static [&'static str]> {
    SCHEMA
        .enums
        .iter()
        .find(|e| e.name == ty)
        .map(|e| e.values.as_slice())
}

pub(super) fn named<'t>(t: &Type<'t>) -> &'t str {
    match t {
        Type::Named(n) => n,
        Type::List(t) | Type::NonNull(t) => named(t),
    }
}

/// The query's selection, once it is in the subset and fits the SDL.
pub(super) fn check<'d, 'q>(
    doc: &'d Document<'q>,
    shadowed: &mut HashSet<Pos>,
) -> Result<&'d [Selection<'q>], String> {
    let no = |what: &str| Err(format!("{what} are not supported: queries only."));
    let set = match &doc.definitions[..] {
        _ if doc
            .definitions
            .iter()
            .any(|d| matches!(d, Definition::Fragment)) =>
        {
            return no("Fragments");
        }
        [Definition::Operation(op)] => match op {
            Operation::Query(q) if q.has_variables => return no("Variables"),
            Operation::Query(q) if q.has_directives => return no("Directives"),
            Operation::Query(q) => q.selection_set.as_slice(),
            Operation::Mutation => return no("Mutations"),
            Operation::Subscription => return no("Subscriptions"),
        },
        _ => return Err("One query at a time.".into()),
    };
    if depth(set) > DEPTH {
        return Err(format!("The query is deeper than {DEPTH}."));
    }
    check_set(set, "Query", shadowed)?;
    Ok(set)
}

fn depth(set: &[Selection<'_>]) -> usize {
    let inner = set.iter().map(|s| match s {
        Selection::Field(f) => depth(&f.selection_set),
        Selection::InlineFragment(set) => depth(set),
        Selection::FragmentSpread => 0,
    });
    inner.max().map_or(0, |d| d + 1)
}

fn check_set(set: &[Selection<'_>], ty: &str, shadowed: &mut HashSet<Pos>) -> Result<(), String> {
    let no = |what: &str| Err(format!("{what} are not supported: queries only."));
    let mut keys = HashMap::new();
    for s in set {
        let f = match s {
            Selection::Field(f) => f,
            _ => return no("Fragments"),
        };
        // An overwritten field must not acknowledge text missing from the response.
        if let Some(previous) = keys.insert(f.alias.unwrap_or(f.name), f.position) {
            shadowed.insert(previous);
        }
        if f.has_directives {
            return no("Directives");
        }
        if f.name.starts_with("__") {
            return Err("Introspection is not supported: `{ schema }` returns the SDL.".into());
        }
        let field = field(ty, f.name).ok_or_else(|| format!("{ty} has no field `{}`.", f.name))?;
        for (name, v) in &f.arguments {
            if matches!(v, Gql::Variable(_)) {
                return no("Variables");
            }
            let a = field.arguments.iter().find(|a| a.name == *name);
            let a = a.ok_or_else(|| format!("`{}` takes no argument `{name}`.", f.name))?;
            if !fits(v, &a.value_type) {
                return Err(format!("`{}`'s `{name}` is a {}.", f.name, a.value_type));
            }
        }
        for a in &field.arguments {
            let given = f.arguments.iter().any(|(n, _)| *n == a.name);
            if matches!(a.value_type, Type::NonNull(_)) && !given {
                return Err(format!("`{}` needs `{}`.", f.name, a.name));
            }
        }
        let inner = named(&field.field_type);
        match (
            objects().iter().any(|o| o.name == inner),
            f.selection_set.is_empty(),
        ) {
            (true, true) => {
                return Err(format!(
                    "`{}` needs a selection of {inner}'s fields.",
                    f.name
                ));
            }
            (true, false) => check_set(&f.selection_set, inner, shadowed)?,
            (false, false) => {
                return Err(format!("`{}` is a {inner}: it takes no selection.", f.name));
            }
            (false, true) => {}
        }
    }
    Ok(())
}

fn fits(v: &Gql<'_>, ty: &Type<'_>) -> bool {
    match (v, ty) {
        (Gql::Null, t) => !matches!(t, Type::NonNull(_)),
        (v, Type::NonNull(t)) => fits(v, t),
        (Gql::List(l), Type::List(t)) => l.iter().all(|v| fits(v, t)),
        (Gql::String(_), Type::Named("String" | "ID"))
        | (Gql::Int(_), Type::Named("Int"))
        | (Gql::Boolean(_), Type::Named("Boolean")) => true,
        (Gql::Enum(e), Type::Named(n)) => values(n).is_some_and(|v| v.contains(e)),
        _ => false,
    }
}
