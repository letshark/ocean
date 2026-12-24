//! The route table: one entry per `#[Route]`, ordered by the Action's
//! name and then the attributes' order, so a route's id is stable for the
//! same source.
//!
//! A path parameter takes its type from the `__invoke` argument of the
//! same name (`{id}` with `int $id` becomes `{id:int}`); the Action is
//! called with it by name, so the order of its arguments does not matter.

use std::collections::HashMap;
use std::fmt::Write as _;

use ocean_analyzer::model::{Argument, Class, Method, Parameter, Place, Type};
use ocean_artifact::{ParamKind, Route, Segment};

use super::{Problem, REQUEST, RESPONSE};

/// One route and how its Action is called.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub route: Route,
    /// The Action class.
    pub action: String,
    /// The `__invoke` arguments, in its declared order.
    pub arguments: Vec<Invoke>,
}

/// An argument of `__invoke`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Invoke {
    /// The path parameter at `index` in path order.
    Path {
        name: String,
        index: usize,
        kind: ParamKind,
    },
    /// The Request.
    Request { name: String },
}

impl Entry {
    /// The kinds of the path parameters, in path order.
    pub fn kinds(&self) -> Vec<ParamKind> {
        self.route
            .segments()
            .iter()
            .filter_map(|segment| match segment {
                Segment::Param { kind, .. } => Some(*kind),
                Segment::Static(_) => None,
            })
            .collect()
    }
}

/// The table of every class with `#[Route]`, by class name; what cannot
/// be compiled goes to `problems`.
pub fn table(classes: &[Class], problems: &mut Vec<Problem>) -> Vec<Entry> {
    let before = problems.len();
    let mut entries: Vec<(Entry, Place)> = Vec::new();
    for class in classes.iter().filter(|class| !class.routes.is_empty()) {
        let Some(invoke) = action(class, problems) else {
            continue;
        };
        for attribute in &class.routes {
            if let Some(entry) = entry(class, invoke, attribute, problems) {
                entries.push((entry, attribute.place.clone()));
            }
        }
    }
    // No route at all, not routes that were refused.
    if entries.is_empty() && problems.len() == before {
        problems.push(
            Problem::new(
                "no-route",
                &Place::default(),
                "The application has no route: no class of the checked paths has #[Route].",
            )
            .help("Add #[Route('GET', '/')] to a final readonly class with __invoke(): Response."),
        );
    }
    duplicates(&entries, problems);
    entries.into_iter().map(|(entry, _)| entry).collect()
}

/// `class`'s `__invoke`, when it can answer a route.
fn action<'a>(class: &'a Class, problems: &mut Vec<Problem>) -> Option<&'a Method> {
    let first = &class.routes[0].place;
    if class.is_abstract {
        problems.push(
            Problem::new(
                "route-action",
                &class.place,
                format!("`{}` has #[Route] but is abstract.", class.name),
            )
            .related(first, "The route.")
            .help("Put #[Route] on a concrete class."),
        );
        return None;
    }
    let Some(invoke) = &class.invoke else {
        problems.push(
            Problem::new(
                "route-action",
                first,
                format!("`{}` has #[Route] but no __invoke method.", class.name),
            )
            .help("Add public function __invoke(...): Response; it answers the route."),
        );
        return None;
    };
    let mut fine = true;
    if !invoke.is_public || invoke.is_static || invoke.is_abstract {
        problems.push(
            Problem::new(
                "route-action",
                &invoke.place,
                format!(
                    "`{}::__invoke` must be public, not static and not abstract to answer a route.",
                    class.name
                ),
            )
            .related(first, "The route."),
        );
        fine = false;
    }
    if !matches!(&invoke.returns, Type::Named { name, .. } if name == RESPONSE) {
        problems.push(
            Problem::new(
                "route-action",
                &invoke.place,
                format!(
                    "`{}::__invoke` must declare the return type Response.",
                    class.name
                ),
            )
            .related(first, "The route.")
            .help("Declare `: Response` (Ocean\\Http\\Response): the runtime sends what the Action returns."),
        );
        fine = false;
    }
    fine.then_some(invoke)
}

/// The entry for one `#[Route]` of `class`.
fn entry(
    class: &Class,
    invoke: &Method,
    attribute: &ocean_analyzer::model::RouteAttribute,
    problems: &mut Vec<Problem>,
) -> Option<Entry> {
    let method = literal(&attribute.method, "method", "'GET'", problems);
    let path = literal(&attribute.path, "path", "'/orders/{id}'", problems);
    let (method, path) = (method?, path?);
    let place = attribute.path.place();
    if path.contains(':') && path.contains('{') {
        problems.push(
            Problem::new(
                "invalid-route",
                place,
                format!("The path \"{path}\" gives a parameter's type."),
            )
            .help("Write the parameter as {name}: its type is the __invoke argument's (int or string)."),
        );
        return None;
    }
    let untyped = match Route::new(method, path, &class.name) {
        Ok(route) => route,
        Err(reason) => {
            problems.push(Problem::new(
                "invalid-route",
                place,
                format!("{}.", capitalized(&reason)),
            ));
            return None;
        }
    };
    let mut fine = true;
    let mut typed = String::new();
    let mut arguments = Vec::new();
    let mut index = 0;
    for segment in untyped.segments() {
        typed.push('/');
        match segment {
            Segment::Static(text) => typed.push_str(text),
            Segment::Param { name, .. } => {
                match path_kind(class, invoke, name, place, problems) {
                    Some(kind) => {
                        let _ = match kind {
                            ParamKind::Int => write!(typed, "{{{name}:int}}"),
                            ParamKind::String => write!(typed, "{{{name}}}"),
                        };
                        arguments.push(Invoke::Path {
                            name: name.clone(),
                            index,
                            kind,
                        });
                    }
                    None => fine = false,
                }
                index += 1;
            }
        }
    }
    if typed.is_empty() {
        typed.push('/');
    }
    fine &= request_arguments(class, invoke, &untyped, place, &mut arguments, problems);
    if !fine {
        return None;
    }
    // In declared order, as __invoke lists them.
    arguments.sort_by_key(|argument| {
        let name = match argument {
            Invoke::Path { name, .. } | Invoke::Request { name } => name,
        };
        invoke
            .parameters
            .iter()
            .position(|parameter| &parameter.name == name)
    });
    let route = Route::new(method, &typed, &class.name).ok()?;
    Some(Entry {
        route,
        action: class.name.clone(),
        arguments,
    })
}

/// The kind of the path parameter `name`: the type of the `__invoke`
/// argument of that name.
fn path_kind(
    class: &Class,
    invoke: &Method,
    name: &str,
    place: &Place,
    problems: &mut Vec<Problem>,
) -> Option<ParamKind> {
    match invoke
        .parameters
        .iter()
        .find(|parameter| parameter.name == name)
    {
        Some(parameter) if parameter.ty == Type::Int => Some(ParamKind::Int),
        Some(parameter) if parameter.ty == Type::String => Some(ParamKind::String),
        Some(parameter) => {
            problems.push(
                Problem::new(
                    "route-parameter",
                    &parameter.place,
                    format!(
                        "The path parameter {{{name}}} is `{}` here; a path parameter is int or string.",
                        written(&parameter.ty)
                    ),
                )
                .related(place, "The path."),
            );
            None
        }
        None => {
            problems.push(
                Problem::new(
                    "route-parameter",
                    place,
                    format!(
                        "The path parameter {{{name}}} is not a parameter of `{}::__invoke`.",
                        class.name
                    ),
                )
                .related(&invoke.place, "__invoke.")
                .help(format!(
                    "Add `int ${name}` or `string ${name}` to __invoke."
                )),
            );
            None
        }
    }
}

/// Adds the Request to `arguments` when `__invoke` asks for it, and
/// refuses it twice and any other argument that is not in the path and
/// has no default; whether every argument is fine.
fn request_arguments(
    class: &Class,
    invoke: &Method,
    route: &Route,
    place: &Place,
    arguments: &mut Vec<Invoke>,
    problems: &mut Vec<Problem>,
) -> bool {
    let mut fine = true;
    let mut request: Option<&Parameter> = None;
    for parameter in &invoke.parameters {
        let in_path = route.segments().iter().any(
            |segment| matches!(segment, Segment::Param { name, .. } if name == &parameter.name),
        );
        if in_path {
            continue;
        }
        let is_request = matches!(&parameter.ty, Type::Named { name, .. } if name == REQUEST);
        if is_request && let Some(first) = request {
            problems.push(
                Problem::new(
                    "route-parameter",
                    &parameter.place,
                    format!(
                        "`{}::__invoke` takes the Request twice, as `${}` and `${}`.",
                        class.name, first.name, parameter.name
                    ),
                )
                .related(&first.place, "The first.")
                .help("Take the Request once: it is the same request."),
            );
            fine = false;
        } else if is_request {
            request = Some(parameter);
            arguments.push(Invoke::Request {
                name: parameter.name.clone(),
            });
        } else if !parameter.has_default {
            problems.push(
                Problem::new(
                    "route-parameter",
                    &parameter.place,
                    format!(
                        "`${}` of `{}::__invoke` is neither a path parameter of \"{}\" nor the Request.",
                        parameter.name,
                        class.name,
                        route.path()
                    ),
                )
                .related(place, "The path.")
                .help("An Action takes its path parameters and, at most once, Ocean\\Http\\Request."),
            );
            fine = false;
        }
    }
    fine
}

/// The value of a route attribute argument written as a literal.
fn literal<'a>(
    argument: &'a Argument,
    what: &str,
    example: &str,
    problems: &mut Vec<Problem>,
) -> Option<&'a str> {
    match argument {
        Argument::Value { value, .. } => Some(value),
        Argument::NotLiteral { place } => {
            problems.push(
                Problem::new(
                    "route-argument",
                    place,
                    format!("The route's {what} must be a string literal."),
                )
                .help(format!(
                    "Write it in quotes, as in {example}: the build reads the source, not a constant, a concatenation or a heredoc."
                )),
            );
            None
        }
        Argument::Missing { place } => {
            problems.push(
                Problem::new("route-argument", place, format!("The route has no {what}."))
                    .help("Write #[Route('GET', '/path')]."),
            );
            None
        }
    }
}

/// Refuses two routes for the same requests, as the manifest would.
fn duplicates(entries: &[(Entry, Place)], problems: &mut Vec<Problem>) {
    /// A route's method, its static segments (`None` for a parameter) and
    /// its parameters' kinds: two routes with one shape answer the same
    /// requests.
    type Shape = (String, Vec<Option<String>>, Vec<ParamKind>);
    let mut seen: HashMap<Shape, usize> = HashMap::new();
    for (index, (entry, place)) in entries.iter().enumerate() {
        let shape = entry
            .route
            .segments()
            .iter()
            .map(|segment| match segment {
                Segment::Static(text) => Some(text.clone()),
                Segment::Param { .. } => None,
            })
            .collect();
        let key = (entry.route.method().to_owned(), shape, entry.kinds());
        if let Some(&first) = seen.get(&key) {
            let (other, other_place) = &entries[first];
            problems.push(
                Problem::new(
                    "duplicate-route",
                    place,
                    format!(
                        "{} {} answers the same requests as {} {} of `{}`.",
                        entry.route.method(),
                        entry.route.path(),
                        other.route.method(),
                        other.route.path(),
                        other.action
                    ),
                )
                .related(other_place, "The other route."),
            );
        } else {
            seen.insert(key, index);
        }
    }
}

/// A type as the source writes it.
pub fn written(ty: &Type) -> String {
    match ty {
        Type::None => "no type".to_owned(),
        Type::Int => "int".to_owned(),
        Type::String => "string".to_owned(),
        Type::Named { name, .. } => name.clone(),
        Type::Other(text) => text.clone(),
    }
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}
