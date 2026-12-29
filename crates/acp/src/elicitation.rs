use std::collections::{BTreeMap, HashSet};

use agent_client_protocol::v1::schema::{
    CreateElicitationRequest, CreateElicitationResponse, ElicitationAcceptAction,
    ElicitationAction, ElicitationContentValue, ElicitationMode, ElicitationPropertySchema,
    ElicitationScope, EnumOption, MultiSelectItems,
};
use detached_core::adapters::Provider;
use detached_core::backend::{self, Answer, AnswerKind, Ask, Choice, Question, Tool};

enum FieldKind {
    String(Vec<(String, String)>),
    Multi(Vec<(String, String)>),
    Bool,
    Int,
    Num,
}

struct FormField {
    key: String,
    question: String,
    kind: FieldKind,
}

pub(super) struct FormSpec {
    fields: Vec<FormField>,
}

/// Converts a session-scoped ACP form elicitation into Detached's `Ask` with structured
/// questions; returns `None` for URL, request-scoped, empty or unknown-type elicitations.
pub(super) fn parse(
    provider: &Provider,
    req: CreateElicitationRequest,
) -> Option<(String, Ask, FormSpec)> {
    let ElicitationMode::Form(form) = req.mode else {
        return None;
    };
    let ElicitationScope::Session(scope) = form.scope else {
        return None;
    };
    let props = form.requested_schema.properties;
    if props.is_empty() {
        return None;
    }
    let single = props.len() == 1;
    let mut seen = HashSet::new();
    let mut questions = Vec::with_capacity(props.len());
    let mut fields = Vec::with_capacity(props.len());
    for (key, schema) in props {
        let (title, description, multi, options, kind) = parse_property(schema)?;
        let (mut question, header) = prompt_text(
            &key,
            title.as_deref(),
            description.as_deref(),
            &req.message,
            single,
        );
        if !seen.insert(question.clone()) {
            let base = format!("{question} ({key})");
            question = base.clone();
            let mut n = 2;
            while !seen.insert(question.clone()) {
                question = format!("{base} #{n}");
                n += 1;
            }
        }
        let answer_kind = match &kind {
            FieldKind::Bool => AnswerKind::Bool,
            FieldKind::Int => AnswerKind::Int,
            FieldKind::Num => AnswerKind::Num,
            FieldKind::String(_) | FieldKind::Multi(_) => AnswerKind::Text,
        };
        questions.push(Question {
            question: question.clone(),
            header,
            multi,
            options,
            kind: answer_kind,
        });
        fields.push(FormField {
            key,
            question,
            kind,
        });
    }
    let id = scope
        .tool_call_id
        .map_or_else(backend::random, |id| id.to_string());
    let title = if req.message.trim().is_empty() {
        format!("{} asks", provider.short_name)
    } else {
        req.message
    };
    let ask = Ask {
        tool: Tool {
            id,
            title: Some(title),
            kind: Some("other".into()),
            ..Tool::default()
        },
        key: None,
        always: None,
        options: vec![],
        questions,
        danger: None,
    };
    Some((scope.session_id.to_string(), ask, FormSpec { fields }))
}

pub(super) fn respond(spec: &FormSpec, answer: Answer) -> CreateElicitationResponse {
    match answer {
        Answer::Answers(picked) => {
            let mut content = BTreeMap::new();
            for field in &spec.fields {
                let Some(raw) = picked.get(&field.question) else {
                    continue;
                };
                let Some(value) = encode(&field.kind, raw) else {
                    return CreateElicitationResponse::new(ElicitationAction::Decline);
                };
                content.insert(field.key.clone(), value);
            }
            CreateElicitationResponse::new(ElicitationAction::Accept(
                ElicitationAcceptAction::new().content(content),
            ))
        }
        Answer::Reject | Answer::Refuse(_) => {
            CreateElicitationResponse::new(ElicitationAction::Decline)
        }
        Answer::Cancel | Answer::Allow => CreateElicitationResponse::new(ElicitationAction::Cancel),
    }
}

type ParsedProperty = (Option<String>, Option<String>, bool, Vec<Choice>, FieldKind);

fn parse_property(schema: ElicitationPropertySchema) -> Option<ParsedProperty> {
    match schema {
        ElicitationPropertySchema::String(s) => {
            let (options, pairs) = if let Some(opts) = s.one_of.filter(|v| !v.is_empty()) {
                titled_choices(opts)
            } else if let Some(vals) = s.enum_values.filter(|v| !v.is_empty()) {
                (plain_choices(vals), vec![])
            } else {
                (vec![], vec![])
            };
            Some((
                s.title,
                s.description,
                false,
                options,
                FieldKind::String(pairs),
            ))
        }
        ElicitationPropertySchema::Array(a) => {
            let (options, pairs) = match a.items {
                MultiSelectItems::Titled(t) => titled_choices(t.options),
                MultiSelectItems::String(s) => {
                    let pairs = s.values.iter().map(|v| (v.clone(), v.clone())).collect();
                    (plain_choices(s.values), pairs)
                }
                _ => return None,
            };
            Some((
                a.title,
                a.description,
                true,
                options,
                FieldKind::Multi(pairs),
            ))
        }
        ElicitationPropertySchema::Boolean(b) => {
            let options = plain_choices(vec!["Yes".into(), "No".into()]);
            Some((b.title, b.description, false, options, FieldKind::Bool))
        }
        ElicitationPropertySchema::Integer(i) => {
            Some((i.title, i.description, false, vec![], FieldKind::Int))
        }
        ElicitationPropertySchema::Number(n) => {
            Some((n.title, n.description, false, vec![], FieldKind::Num))
        }
        _ => None,
    }
}

fn titled_choices(opts: Vec<EnumOption>) -> (Vec<Choice>, Vec<(String, String)>) {
    let mut choices = Vec::with_capacity(opts.len());
    let mut pairs = Vec::with_capacity(opts.len());
    for opt in opts {
        choices.push(Choice {
            label: opt.title.clone(),
            description: opt.description.unwrap_or_default(),
        });
        pairs.push((opt.title, opt.value));
    }
    (choices, pairs)
}

fn plain_choices(vals: Vec<String>) -> Vec<Choice> {
    vals.into_iter()
        .map(|label| Choice {
            label,
            description: String::new(),
        })
        .collect()
}

fn prompt_text(
    key: &str,
    title: Option<&str>,
    description: Option<&str>,
    message: &str,
    single: bool,
) -> (String, String) {
    let title = title.map(str::trim).filter(|s| !s.is_empty());
    let desc = description.map(str::trim).filter(|s| !s.is_empty());
    let msg = message.trim();
    let question = if let Some(d) = desc {
        d.to_string()
    } else if single && !msg.is_empty() {
        msg.to_string()
    } else if let Some(t) = title {
        t.to_string()
    } else {
        key.to_string()
    };
    let header = match title {
        Some(t) if t != question => t.to_string(),
        _ => String::new(),
    };
    (question, header)
}

fn encode(kind: &FieldKind, raw: &str) -> Option<ElicitationContentValue> {
    Some(match kind {
        FieldKind::String(pairs) => {
            let val = pairs
                .iter()
                .find(|(label, _)| label == raw)
                .map_or_else(|| raw.to_string(), |(_, value)| value.clone());
            ElicitationContentValue::String(val)
        }
        FieldKind::Multi(pairs) => ElicitationContentValue::StringArray(split_multi(raw, pairs)),
        FieldKind::Bool => {
            let yes = match raw.trim().to_ascii_lowercase().as_str() {
                "yes" | "true" | "1" => true,
                "no" | "false" | "0" => false,
                _ => return None,
            };
            ElicitationContentValue::Boolean(yes)
        }
        FieldKind::Int => ElicitationContentValue::Integer(raw.trim().parse::<i64>().ok()?),
        FieldKind::Num => {
            let n = raw.trim().parse::<f64>().ok()?;
            n.is_finite()
                .then_some(ElicitationContentValue::Number(n))?
        }
    })
}

fn split_multi(raw: &str, pairs: &[(String, String)]) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = raw;
    while !rest.is_empty() {
        if let Some((label, value)) = pairs
            .iter()
            .filter(|(label, _)| {
                !label.is_empty()
                    && rest
                        .strip_prefix(label.as_str())
                        .is_some_and(|after| after.is_empty() || after.starts_with(", "))
            })
            .max_by_key(|(label, _)| label.len())
        {
            out.push(value.clone());
            rest = rest
                .strip_prefix(label.as_str())
                .unwrap_or_default()
                .strip_prefix(", ")
                .unwrap_or_default();
        } else if let Some((head, tail)) = rest.split_once(", ") {
            let item = head.trim();
            if !item.is_empty() {
                out.push(item.to_string());
            }
            rest = tail;
        } else {
            let item = rest.trim();
            if !item.is_empty() {
                out.push(item.to_string());
            }
            break;
        }
    }
    out
}
