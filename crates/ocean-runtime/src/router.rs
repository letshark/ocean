//! Matches requests against the artifact's route table (plan step 10), so
//! the runtime answers 404 and 405 itself and PHP only sees requests a
//! route names.
//!
//! - A path matches a route when it has as many segments as the pattern,
//!   each text segment is equal byte for byte (not percent-decoded), and
//!   each parameter segment holds its kind once percent-decoded: `int`,
//!   digits, optionally after `-`, that fit 64 bits; `string`, UTF-8 text
//!   that is not empty and has no control character (C0, DEL or C1) nor
//!   U+2028 or U+2029. A
//!   malformed `%` escape matches no
//!   parameter. A trailing `/` is a segment of its own, empty, so
//!   `/orders/` does not match `/orders`.
//! - When several routes match, the most specific wins: comparing the
//!   segments from the left, text beats `int`, which beats `string`. The
//!   artifact has no two routes for the same requests, so there is no tie.
//! - `HEAD` falls back to the `GET` route when no `HEAD` route matches.
//! - A path some route matches, but not with the request's method, gets
//!   405 with the methods that would match.

use bytes::Bytes;
use hyper::Method;
use ocean_artifact::route::METHODS;
use ocean_artifact::{ParamKind, Route, Segment};

use crate::ipc::frame::Param;

/// The routes, in the artifact's order: a route's id is its index.
#[derive(Debug, Default)]
pub struct Router {
    routes: Vec<Compiled>,
}

#[derive(Debug)]
struct Compiled {
    method: Method,
    segments: Vec<Segment>,
    /// Lower is more specific: one entry per segment.
    rank: Vec<u8>,
}

/// A matching route: its rank, its id and its parameters' values.
type Candidate<'r> = (&'r [u8], u32, Vec<Param>);

/// What a request matched.
#[derive(Debug, PartialEq, Eq)]
pub enum Found {
    /// The route with this id, and its parameters in path order: an int
    /// parsed, a string percent-decoded.
    Route { id: u32, params: Vec<Param> },
    /// No route for this method; the value of the `allow` header.
    MethodNotAllowed(String),
    /// No route for this path.
    NotFound,
}

impl Router {
    /// Compiles the artifact's routes, which it has checked.
    ///
    /// # Panics
    ///
    /// Never for a route made by [`Route::new`]: its method is one of
    /// [`METHODS`], which are all valid.
    #[must_use]
    pub fn new(routes: &[Route]) -> Self {
        let routes = routes
            .iter()
            .map(|route| Compiled {
                method: Method::from_bytes(route.method().as_bytes())
                    .expect("the artifact checked the method"),
                segments: route.segments().to_vec(),
                rank: route
                    .segments()
                    .iter()
                    .map(|segment| match segment {
                        Segment::Static(_) => 0,
                        Segment::Param {
                            kind: ParamKind::Int,
                            ..
                        } => 1,
                        Segment::Param {
                            kind: ParamKind::String,
                            ..
                        } => 2,
                    })
                    .collect(),
            })
            .collect();
        Self { routes }
    }

    /// How many routes there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.routes.len()
    }

    /// Whether there are no routes.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.routes.is_empty()
    }

    /// The route for `method` on `path`, the request's path as sent
    /// (percent-encoded, without the query).
    #[must_use]
    pub fn find(&self, method: &Method, path: &str) -> Found {
        let Some(parts) = split(path) else {
            return Found::NotFound;
        };
        // The best match for the method itself, and for GET in place of
        // HEAD: (rank, id, params).
        let mut exact: Option<Candidate<'_>> = None;
        let mut get_for_head: Option<Candidate<'_>> = None;
        let mut allowed: Vec<&Method> = Vec::new();
        for (index, route) in self.routes.iter().enumerate() {
            // Route ids are u32 on the wire; no table comes near that.
            let Ok(id) = u32::try_from(index) else {
                break;
            };
            if route.segments.len() != parts.len() {
                continue;
            }
            let Some(params) = matches(&route.segments, &parts) else {
                continue;
            };
            allowed.push(&route.method);
            let slot = if route.method == method {
                &mut exact
            } else if method == Method::HEAD && route.method == Method::GET {
                &mut get_for_head
            } else {
                continue;
            };
            if slot
                .as_ref()
                .is_none_or(|(rank, _, _)| route.rank.as_slice() < *rank)
            {
                *slot = Some((route.rank.as_slice(), id, params));
            }
        }
        if let Some((_, id, params)) = exact.or(get_for_head) {
            return Found::Route { id, params };
        }
        if allowed.is_empty() {
            return Found::NotFound;
        }
        Found::MethodNotAllowed(allow(&allowed))
    }
}

/// The segments of `path`; `None` unless it starts with `/`.
fn split(path: &str) -> Option<Vec<&str>> {
    let rest = path.strip_prefix('/')?;
    Some(if rest.is_empty() {
        Vec::new()
    } else {
        rest.split('/').collect()
    })
}

/// The parameters' values when `parts` matches `segments`, which have the
/// same length.
fn matches(segments: &[Segment], parts: &[&str]) -> Option<Vec<Param>> {
    let mut params = Vec::new();
    for (segment, part) in segments.iter().zip(parts) {
        match segment {
            Segment::Static(text) => {
                if text != part {
                    return None;
                }
            }
            Segment::Param { kind, .. } => {
                let value = percent_decode(part)?;
                params.push(match kind {
                    ParamKind::String if is_text(&value) => Param::String(Bytes::from(value)),
                    ParamKind::Int => Param::Int(parse_int(&value)?),
                    ParamKind::String => return None,
                });
            }
        }
    }
    Some(params)
}

/// `%XX` sequences decoded; `None` for a `%` not followed by two hex
/// digits.
fn percent_decode(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            // Two hex digits exactly: from_str_radix alone would also take
            // a sign, as in `%+5`.
            let hex = bytes.get(index + 1..index + 3)?;
            if !hex.iter().all(u8::is_ascii_hexdigit) {
                return None;
            }
            let hex = std::str::from_utf8(hex).ok()?;
            decoded.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    Some(decoded)
}

/// What a `string` parameter may hold once decoded: UTF-8 text, not empty,
/// without control characters (C0, DEL and C1) or the line and paragraph
/// separators U+2028 and U+2029. PHP code puts parameters
/// in file names, SQL, HTML and log lines, where invalid UTF-8, NUL and
/// line breaks cause trouble; such a request matches no route. A decoded
/// `/` (`%2F`) is allowed: it is text.
fn is_text(value: &[u8]) -> bool {
    std::str::from_utf8(value).is_ok_and(|text| {
        !text.is_empty()
            && !text
                .chars()
                .any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}')
    })
}

/// Digits, optionally after `-`, that fit an `i64`; `+` and spaces are
/// refused, which `i64::from_str` alone would take or ignore.
fn parse_int(value: &[u8]) -> Option<i64> {
    let digits = value.strip_prefix(b"-").unwrap_or(value);
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(value).ok()?.parse().ok()
}

/// The `allow` header for these methods, with `HEAD` wherever `GET` is,
/// in the order of [`METHODS`].
fn allow(methods: &[&Method]) -> String {
    let has = |name: &str| {
        methods.iter().any(|method| method.as_str() == name)
            || (name == "HEAD" && methods.iter().any(|method| **method == Method::GET))
    };
    METHODS
        .iter()
        .copied()
        .filter(|name| has(name))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn router(routes: &[(&str, &str)]) -> Router {
        let routes: Vec<Route> = routes
            .iter()
            .map(|(method, path)| Route::new(method, path, "A").expect("valid"))
            .collect();
        Router::new(&routes)
    }

    fn route(id: u32, params: Vec<Param>) -> Found {
        Found::Route { id, params }
    }

    fn int(value: i64) -> Param {
        Param::Int(value)
    }

    fn text(value: &str) -> Param {
        Param::String(Bytes::copy_from_slice(value.as_bytes()))
    }

    #[test]
    fn paths_match_their_routes_and_nothing_else() {
        let router = router(&[
            ("GET", "/"),
            ("GET", "/orders"),
            ("GET", "/orders/{id:int}"),
            ("GET", "/orders/{id:int}/lines/{line}"),
        ]);
        let get = |path| router.find(&Method::GET, path);
        assert_eq!(get("/"), route(0, vec![]));
        assert_eq!(get("/orders"), route(1, vec![]));
        assert_eq!(get("/orders/42"), route(2, vec![int(42)]));
        assert_eq!(get("/orders/-7"), route(2, vec![int(-7)]));
        assert_eq!(
            get("/orders/42/lines/a%20b"),
            route(3, vec![int(42), text("a b")])
        );
        for path in [
            "",
            "*",
            "//",
            "/orders/",
            "/Orders",
            "/orders/x",
            "/orders/4x",
            "/orders/+4",
            "/orders/-",
            "/orders/9223372036854775808",
            "/orders/42/lines",
            "/orders/42/lines/",
            "/orders/42/lines/%",
            "/orders/42/lines/%4",
            "/orders/42/lines/%zz",
            "/orders/42/lines/x/y",
            "/orders%2F42",
            "/order%73",
        ] {
            assert_eq!(get(path), Found::NotFound, "{path:?}");
        }
        assert_eq!(
            get("/orders/9223372036854775807"),
            route(2, vec![int(i64::MAX)])
        );
        assert_eq!(
            get("/orders/-9223372036854775808"),
            route(2, vec![int(i64::MIN)])
        );
        // A string parameter is UTF-8 text without control characters; a
        // decoded `/` or space is text.
        assert_eq!(
            get("/orders/1/lines/a%2Fb%20%C3%A9"),
            route(3, vec![int(1), text("a/b é")])
        );
        for line in [
            "%00",
            "a%00b",
            "%01",
            "%0A",
            "a%0Db",
            "%1F",
            "%7F",
            "%C2%80",
            "%C2%85",
            "%C2%9F",
            "%E2%80%A8",
            "%E2%80%A9",
            "%FF",
            "%C3",
            "%+5",
            "%+F",
            "ab%+1cd",
            "%-5",
            "%2",
        ] {
            let path = format!("/orders/1/lines/{line}");
            assert_eq!(router.find(&Method::GET, &path), Found::NotFound, "{line}");
        }
    }

    #[test]
    fn the_most_specific_route_wins() {
        // In an order that a first-match rule would get wrong.
        let router = router(&[
            ("GET", "/{a}/{b}"),
            ("GET", "/{a}/edit"),
            ("GET", "/{a:int}/{b}"),
            ("GET", "/orders/{b}"),
            ("GET", "/orders/{b:int}"),
            ("GET", "/orders/new"),
        ]);
        let get = |path| router.find(&Method::GET, path);
        assert_eq!(get("/orders/new"), route(5, vec![]));
        assert_eq!(get("/orders/7"), route(4, vec![int(7)]));
        assert_eq!(get("/orders/x"), route(3, vec![text("x")]));
        assert_eq!(get("/7/edit"), route(2, vec![int(7), text("edit")]));
        assert_eq!(get("/x/edit"), route(1, vec![text("x")]));
        assert_eq!(get("/x/y"), route(0, vec![text("x"), text("y")]));
    }

    #[test]
    fn methods_head_and_405() {
        let router = router(&[
            ("GET", "/hello"),
            ("POST", "/orders"),
            ("PUT", "/orders/{id:int}"),
            ("DELETE", "/orders/{id:int}"),
            ("GET", "/page"),
            ("HEAD", "/page"),
        ]);
        assert_eq!(router.find(&Method::HEAD, "/hello"), route(0, vec![]));
        assert_eq!(router.find(&Method::HEAD, "/page"), route(5, vec![]));
        assert_eq!(router.find(&Method::GET, "/page"), route(4, vec![]));
        assert_eq!(
            router.find(&Method::POST, "/hello"),
            Found::MethodNotAllowed("GET, HEAD".to_owned())
        );
        assert_eq!(
            router.find(&Method::GET, "/orders"),
            Found::MethodNotAllowed("POST".to_owned())
        );
        assert_eq!(
            router.find(&Method::GET, "/orders/3"),
            Found::MethodNotAllowed("PUT, DELETE".to_owned())
        );
        // A method no route may name is still a 405 on a known path.
        let trace = Method::from_bytes(b"TRACE").expect("a method");
        assert_eq!(
            router.find(&trace, "/hello"),
            Found::MethodNotAllowed("GET, HEAD".to_owned())
        );
        // An unknown path is 404 whatever the method.
        assert_eq!(router.find(&Method::POST, "/nope"), Found::NotFound);
        // The 405 holds only for paths the route's pattern matches.
        assert_eq!(router.find(&Method::GET, "/orders/x"), Found::NotFound);
    }

    #[test]
    fn an_empty_table_finds_nothing() {
        let router = Router::default();
        assert!(router.is_empty());
        assert_eq!(router.find(&Method::GET, "/"), Found::NotFound);
    }
}
