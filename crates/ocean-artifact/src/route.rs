//! The route table: each route is an HTTP method, a path pattern and the
//! Action class that answers it. A route's id is its index in the table.
//!
//! A path pattern is `/` followed by segments separated by `/`. A segment
//! is either text matched exactly (letters, digits and `-._~!$&'()*+,;=:@`,
//! the characters a path segment holds without percent-encoding) or a
//! parameter: `{name}` or `{name:string}` matches any non-empty segment,
//! `{name:int}` a whole number that fits 64 bits. `/` alone is the root.

use std::collections::HashMap;

/// The methods a route may name.
pub const METHODS: [&str; 7] = ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"];

/// Paths the runtime answers itself; no route may name them.
pub const RESERVED_PATHS: [&str; 2] = ["/healthz", "/readyz"];

/// Characters a path segment holds as is (RFC 3986 `pchar` without
/// percent-encoding), besides ASCII letters and digits.
const SEGMENT_PUNCTUATION: &str = "-._~!$&'()*+,;=:@";

/// One route, checked when it is made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    method: String,
    path: String,
    action: String,
    segments: Vec<Segment>,
}

/// A part of a path pattern between two `/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Segment {
    /// Matches exactly this text.
    Static(String),
    /// Matches one non-empty segment, which the Action receives.
    Param {
        /// The parameter's name, as in the Action's signature.
        name: String,
        /// What the segment must hold.
        kind: ParamKind,
    },
}

/// What a parameter segment must hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ParamKind {
    /// A whole number, optionally negative, that fits in 64 bits.
    Int,
    /// Any non-empty text.
    String,
}

impl Route {
    /// A route for `method` on `path`, answered by the Action class
    /// `action` (its fully qualified name, without a leading `\`).
    ///
    /// # Errors
    ///
    /// A message naming what is wrong: an unknown method, a malformed or
    /// reserved path, or an action that is not a PHP class name.
    pub fn new(method: &str, path: &str, action: &str) -> Result<Self, String> {
        // Names are quoted as written, without escaping, so a PHP class
        // name reads with single backslashes.
        if !METHODS.contains(&method) {
            return Err(format!(
                "the method \"{method}\" is not one of {}",
                METHODS.join(", ")
            ));
        }
        if RESERVED_PATHS.contains(&path) {
            return Err(format!("the path \"{path}\" is answered by the runtime"));
        }
        let segments = parse_path(path)?;
        if let Some(rest) = action.strip_prefix('\\')
            && is_class_name(rest)
        {
            return Err(format!(
                "the action \"{action}\" starts with \\; write it as \"{rest}\""
            ));
        }
        if !is_class_name(action) {
            return Err(format!("the action \"{action}\" is not a PHP class name"));
        }
        Ok(Self {
            method: method.to_owned(),
            path: path.to_owned(),
            action: action.to_owned(),
            segments,
        })
    }

    /// The HTTP method, one of [`METHODS`].
    #[must_use]
    pub fn method(&self) -> &str {
        &self.method
    }

    /// The path pattern as written.
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The Action class.
    #[must_use]
    pub fn action(&self) -> &str {
        &self.action
    }

    /// The path pattern's segments; none for `/`.
    #[must_use]
    pub fn segments(&self) -> &[Segment] {
        &self.segments
    }
}

/// Refuses two routes that would answer the same requests: the same method
/// and the same pattern, apart from the parameters' names.
pub(crate) fn check_table(routes: &[Route]) -> Result<(), String> {
    #[derive(PartialEq, Eq, Hash)]
    enum Shape<'a> {
        Static(&'a str),
        Param(ParamKind),
    }
    let mut seen: HashMap<(&str, Vec<Shape<'_>>), usize> = HashMap::new();
    for (index, route) in routes.iter().enumerate() {
        let shape = route
            .segments
            .iter()
            .map(|segment| match segment {
                Segment::Static(text) => Shape::Static(text),
                Segment::Param { kind, .. } => Shape::Param(*kind),
            })
            .collect();
        if let Some(first) = seen.insert((&route.method, shape), index) {
            return Err(format!(
                "route {index} ({} {}) answers the same requests as route {first} ({} {})",
                route.method, route.path, routes[first].method, routes[first].path
            ));
        }
    }
    Ok(())
}

fn parse_path(path: &str) -> Result<Vec<Segment>, String> {
    let Some(rest) = path.strip_prefix('/') else {
        return Err(format!("the path \"{path}\" does not start with /"));
    };
    if rest.is_empty() {
        return Ok(Vec::new());
    }
    let mut segments = Vec::new();
    let mut names: Vec<&str> = Vec::new();
    for text in rest.split('/') {
        if text.is_empty() {
            return Err(format!("the path \"{path}\" has an empty segment"));
        }
        if let Some(inner) = text.strip_prefix('{') {
            let Some(inner) = inner.strip_suffix('}') else {
                return Err(format!(
                    "the path \"{path}\" has a parameter \"{text}\" that does not end \
                     the segment with }}"
                ));
            };
            let (name, kind) = match inner.split_once(':') {
                None => (inner, ParamKind::String),
                Some((name, "string")) => (name, ParamKind::String),
                Some((name, "int")) => (name, ParamKind::Int),
                Some((_, kind)) => {
                    return Err(format!(
                        "the path \"{path}\" has a parameter of unknown type \"{kind}\"; \
                         expected int or string"
                    ));
                }
            };
            if !is_identifier(name) {
                return Err(format!(
                    "the path \"{path}\" has a parameter whose name \"{name}\" is not a \
                     PHP variable name"
                ));
            }
            if names.contains(&name) {
                return Err(format!(
                    "the path \"{path}\" names the parameter \"{name}\" twice"
                ));
            }
            names.push(name);
            segments.push(Segment::Param {
                name: name.to_owned(),
                kind,
            });
        } else if text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || SEGMENT_PUNCTUATION.contains(c))
        {
            segments.push(Segment::Static(text.to_owned()));
        } else if text.contains(['{', '}']) {
            return Err(format!(
                "the path \"{path}\" has a segment \"{text}\" that mixes text and a \
                 parameter; a parameter is a whole segment"
            ));
        } else {
            return Err(format!(
                "the path \"{path}\" has a segment \"{text}\" with a character that needs \
                 percent-encoding"
            ));
        }
    }
    Ok(segments)
}

/// A PHP name: a letter, `_` or a byte above 0x7f, then also digits.
fn is_identifier(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == b'_' || first >= 0x80)
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80)
}

/// A fully qualified PHP class name, without a leading `\`.
fn is_class_name(name: &str) -> bool {
    name.split('\\').all(is_identifier)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segments(path: &str) -> Vec<Segment> {
        Route::new("GET", path, "App\\Action")
            .expect("a valid route")
            .segments
    }

    fn param(name: &str, kind: ParamKind) -> Segment {
        Segment::Param {
            name: name.to_owned(),
            kind,
        }
    }

    #[test]
    fn paths_parse_into_segments() {
        assert_eq!(segments("/"), []);
        assert_eq!(segments("/orders"), [Segment::Static("orders".to_owned())]);
        assert_eq!(
            segments("/orders/{id:int}/lines/{line}"),
            [
                Segment::Static("orders".to_owned()),
                param("id", ParamKind::Int),
                Segment::Static("lines".to_owned()),
                param("line", ParamKind::String),
            ]
        );
        assert_eq!(
            segments("/{slug:string}"),
            [param("slug", ParamKind::String)]
        );
        assert_eq!(
            segments("/a-b.c_d~e!$&'()*+,;=:@"),
            [Segment::Static("a-b.c_d~e!$&'()*+,;=:@".to_owned())]
        );

        let route = Route::new("POST", "/orders", "App\\Orders\\PlaceOrder").expect("valid");
        assert_eq!(
            (route.method(), route.path(), route.action()),
            ("POST", "/orders", "App\\Orders\\PlaceOrder")
        );
    }

    #[test]
    fn a_bad_route_names_what_is_wrong() {
        for (method, path, action, reason) in [
            (
                "get",
                "/",
                "A",
                "the method \"get\" is not one of GET, HEAD, POST",
            ),
            ("TRACE", "/", "A", "the method \"TRACE\""),
            ("GET", "", "A", "does not start with /"),
            ("GET", "orders", "A", "does not start with /"),
            ("GET", "/orders/", "A", "has an empty segment"),
            ("GET", "//", "A", "has an empty segment"),
            ("GET", "/a//b", "A", "has an empty segment"),
            (
                "GET",
                "/{id",
                "A",
                "the path \"/{id\" has a parameter \"{id\" that does not end the segment with }",
            ),
            (
                "GET",
                "/{id}x",
                "A",
                "has a parameter \"{id}x\" that does not end the segment",
            ),
            ("GET", "/{id:float}", "A", "unknown type \"float\""),
            ("GET", "/{}", "A", "name \"\" is not a PHP variable name"),
            ("GET", "/{1st}", "A", "name \"1st\""),
            (
                "GET",
                "/{a}/{a:int}",
                "A",
                "names the parameter \"a\" twice",
            ),
            ("GET", "/caf%C3%A9", "A", "needs percent-encoding"),
            ("GET", "/a b", "A", "needs percent-encoding"),
            ("GET", "/a?b", "A", "needs percent-encoding"),
            (
                "GET",
                "/a/pre{x}",
                "A",
                "the path \"/a/pre{x}\" has a segment \"pre{x}\" that mixes text and a \
                 parameter; a parameter is a whole segment",
            ),
            (
                "GET",
                "/healthz",
                "A",
                "the path \"/healthz\" is answered by the runtime",
            ),
            (
                "GET",
                "/readyz",
                "A",
                "the path \"/readyz\" is answered by the runtime",
            ),
            ("GET", "/", "", "the action \"\" is not a PHP class name"),
            // Names read as written: one backslash, not an escaped two.
            (
                "GET",
                "/",
                "App\\Hello-World",
                "the action \"App\\Hello-World\" is not a PHP class name",
            ),
            (
                "GET",
                "/",
                "\\App\\A",
                "the action \"\\App\\A\" starts with \\; write it as \"App\\A\"",
            ),
            (
                "GET",
                "/",
                "\\1",
                "the action \"\\1\" is not a PHP class name",
            ),
            ("GET", "/", "App\\", "is not a PHP class name"),
            ("GET", "/", "App\\1A", "is not a PHP class name"),
            ("GET", "/", "App::A", "is not a PHP class name"),
        ] {
            let error = Route::new(method, path, action).expect_err(path);
            assert!(error.contains(reason), "{method} {path} {action}: {error}");
        }
    }

    #[test]
    fn two_routes_for_the_same_requests_are_refused() {
        let route = |method, path| Route::new(method, path, "A").expect("valid");
        assert!(
            check_table(&[
                route("GET", "/orders/{id:int}"),
                route("POST", "/orders/{id:int}"),
                route("GET", "/orders/{slug}"),
                route("GET", "/orders/new"),
                route("HEAD", "/orders/new"),
                route("GET", "/"),
            ])
            .is_ok()
        );
        assert_eq!(
            check_table(&[
                route("GET", "/"),
                route("GET", "/orders/{id:int}"),
                route("GET", "/orders/{number:int}"),
            ]),
            Err(
                "route 2 (GET /orders/{number:int}) answers the same requests as route 1 \
                 (GET /orders/{id:int})"
                    .to_owned()
            )
        );
        assert!(check_table(&[route("GET", "/a/{x}"), route("GET", "/a/{y:string}")]).is_err());
    }
}
