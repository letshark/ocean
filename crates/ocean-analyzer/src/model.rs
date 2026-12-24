//! What `sea build` needs to know about an application's classes, read by
//! the analysis from the source, never by reflection at run time: Ocean's
//! attributes (`#[Route]`, `#[Binds]`, `#[RequestScoped]`, `#[Env]`), the
//! constructors and `__invoke` methods with their parameters, and the
//! interfaces each class implements.
//!
//! The model states what the source says, with where it says it; whether
//! that makes a valid application (a route per Action, a binding per
//! interface, ...) is the build's decision. An attribute argument is kept
//! only when it is written as a literal, as for `#[Allow]`: a constant
//! could mean anything at run time, and the build reads the source.
//! Ocean's attributes where the build does not read them are not in the
//! model: the analysis reports each as a `misplaced-attribute` error.
//!
//! The model is only as sound as the code: a class with a syntax error or
//! declared twice is still in it, so the build reads it only when the
//! analysis reports no error.

use crate::Range;

/// `#[Route('GET', '/orders/{id}')]` (`src/Routing/Route.php`).
pub const ROUTE_ATTRIBUTE: &str = "Ocean\\Routing\\Route";
/// `#[Binds(OrderRepository::class)]` (`src/Di/Binds.php`).
pub const BINDS_ATTRIBUTE: &str = "Ocean\\Di\\Binds";
/// `#[RequestScoped]` (`src/Di/RequestScoped.php`).
pub const REQUEST_SCOPED_ATTRIBUTE: &str = "Ocean\\Di\\RequestScoped";
/// `#[Env('DATABASE_URL')]` on a constructor parameter (`src/Di/Env.php`).
pub const ENV_ATTRIBUTE: &str = "Ocean\\Di\\Env";

/// A place in the source.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Place {
    /// The file, relative to the workspace, with `/` between names.
    pub file: String,
    pub range: Range,
}

/// One class of the application (the checked paths), not an interface,
/// an enum or a trait.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Class {
    /// The fully qualified name as declared, without a leading `\`.
    pub name: String,
    /// The class's name in its declaration.
    pub place: Place,
    pub is_final: bool,
    pub is_readonly: bool,
    pub is_abstract: bool,
    /// Every interface it implements, directly or through a parent, by
    /// declared name, sorted.
    pub interfaces: Vec<String>,
    /// Its `#[Route]` attributes, in order.
    pub routes: Vec<RouteAttribute>,
    /// The interface of each `#[Binds]`, in order.
    pub binds: Vec<Argument>,
    /// Where `#[RequestScoped]` is, when it is.
    pub request_scoped: Option<Place>,
    /// Its constructor, declared or inherited.
    pub constructor: Option<Method>,
    /// Its `__invoke`, declared or inherited.
    pub invoke: Option<Method>,
}

/// One `#[Route]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteAttribute {
    pub method: Argument,
    pub path: Argument,
    /// The attribute.
    pub place: Place,
}

/// An attribute argument the build reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Argument {
    /// Written as a literal: a string literal, or `Name::class` for a
    /// class name (resolved, without a leading `\`).
    Value { value: String, place: Place },
    /// Written as something else, such as a constant or a concatenation.
    NotLiteral { place: Place },
    /// Not given; the place is the attribute's.
    Missing { place: Place },
}

impl Argument {
    /// The literal value, when there is one.
    #[must_use]
    pub fn value(&self) -> Option<&str> {
        match self {
            Self::Value { value, .. } => Some(value),
            Self::NotLiteral { .. } | Self::Missing { .. } => None,
        }
    }

    /// Where the argument is, or the attribute when it is missing.
    #[must_use]
    pub fn place(&self) -> &Place {
        match self {
            Self::Value { place, .. } | Self::NotLiteral { place } | Self::Missing { place } => {
                place
            }
        }
    }
}

/// A constructor or an `__invoke` method.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Method {
    /// The class that declares it: the class itself or a parent.
    pub declared_in: String,
    pub is_public: bool,
    pub is_static: bool,
    pub is_abstract: bool,
    pub parameters: Vec<Parameter>,
    /// The declared return type.
    pub returns: Type,
    /// The method's name in its declaration.
    pub place: Place,
}

/// A parameter of a constructor or an `__invoke` method.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parameter {
    /// The name without `$`.
    pub name: String,
    /// The declared type.
    pub ty: Type,
    /// Its `#[Env]` variable name, when it has the attribute.
    pub env: Option<Argument>,
    pub has_default: bool,
    pub is_variadic: bool,
    pub is_by_reference: bool,
    /// The parameter.
    pub place: Place,
}

/// A parameter's declared type, as the build tells types apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Type {
    /// No type declared.
    None,
    /// Exactly `int`.
    Int,
    /// Exactly `string`.
    String,
    /// Exactly one class, interface or enum name.
    Named {
        /// Resolved, as declared where Mago found the declaration, without
        /// a leading `\`.
        name: String,
        kind: Kind,
        /// Whether it is declared in the checked paths, not in an include.
        in_application: bool,
    },
    /// Anything else (`?int`, `int|string`, `Foo&Bar`, `array`, ...), as
    /// written. `self` is its class and `parent` its declaring class's
    /// parent, as named types.
    Other(String),
}

/// What a name declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Class,
    Interface,
    Enum,
    Trait,
    /// Declared nowhere the analysis read. The analysis usually reports
    /// the name too, but not always, so the build refuses it itself.
    Unknown,
}
