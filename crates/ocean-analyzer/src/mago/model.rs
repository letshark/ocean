//! Collects the application model ([`crate::model`]) during the analysis:
//! a class declaration hook records each class of the checked files as
//! Mago's codex has it (attributes, constructor, `__invoke`, interfaces),
//! and [`Collector::finish`] turns that into the model once the analysis
//! is over, with the source at hand to tell a literal argument from
//! anything else, as [`super::rules::resolve`] does for `#[Allow]`.
//!
//! The analysis reads every file once; the model costs one hook per class
//! declaration, not a second pass.
//!
//! Ocean's attributes where the build does not read them (`#[Route]` on an
//! enum, an interface, a trait or an anonymous class, `#[Env]` on a
//! parameter that is not a class constructor's) are reported as
//! `misplaced-attribute` errors: PHP accepts them there, and a route or a
//! binding would otherwise be lost without a word.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use mago_analyzer::plugin::{
    ClassDeclarationHook, EnumDeclarationHook, ExpressionHook, FunctionDeclarationHook,
    HookContext, HookResult, InterfaceDeclarationHook, PluginRegistry, Provider, ProviderMeta,
    TraitDeclarationHook,
};
use mago_codex::metadata::CodebaseMetadata;
use mago_codex::metadata::attribute::AttributeMetadata;
use mago_codex::metadata::class_like::ClassLikeMetadata;
use mago_codex::metadata::function_like::FunctionLikeMetadata;
use mago_codex::metadata::parameter::FunctionLikeParameterMetadata;
use mago_codex::metadata::ttype::TypeMetadata;
use mago_codex::symbol::SymbolKind;
use mago_codex::ttype::TType;
use mago_codex::ttype::atomic::TAtomic;
use mago_codex::ttype::atomic::object::TObject;
use mago_codex::ttype::atomic::object::r#enum::TEnum;
use mago_codex::ttype::atomic::reference::TReference;
use mago_codex::ttype::union::TUnion;
use mago_codex::visibility::Visibility;
use mago_database::DatabaseReader;
use mago_database::file::{FileId, FileType};
use mago_reporting::{Annotation, Issue};
use mago_span::{HasSpan, Span};
use mago_syntax::cst::{Class as ClassDeclaration, Enum, Expression, Function, Interface, Trait};

use super::{is_string_literal, locate, relative};
use crate::model::{
    Argument, BINDS_ATTRIBUTE, Class, ENV_ATTRIBUTE, Kind, Method, Parameter, Place,
    REQUEST_SCOPED_ATTRIBUTE, ROUTE_ATTRIBUTE, RouteAttribute, Type,
};

/// A class as the hook saw it, before the source is read.
#[derive(Debug, Clone)]
struct Raw {
    name: String,
    span: Span,
    is_final: bool,
    is_readonly: bool,
    is_abstract: bool,
    interfaces: Vec<String>,
    attributes: Vec<AttributeMetadata>,
    constructor: Option<RawMethod>,
    invoke: Option<RawMethod>,
}

#[derive(Debug, Clone)]
struct RawMethod {
    declared_in: String,
    is_public: bool,
    is_static: bool,
    is_abstract: bool,
    span: Span,
    parameters: Vec<RawParameter>,
    returns: RawType,
}

#[derive(Debug, Clone)]
struct RawParameter {
    name: String,
    ty: RawType,
    attributes: Vec<AttributeMetadata>,
    has_default: bool,
    is_variadic: bool,
    is_by_reference: bool,
    span: Span,
}

#[derive(Debug, Clone)]
enum RawType {
    None,
    Int,
    String,
    Named {
        name: String,
        kind: Kind,
        file: Option<FileId>,
    },
    /// The declaration's span, to quote it as written.
    Other(Span),
}

/// What the hooks saw. The analyzer runs files on several threads, hence
/// the mutexes.
#[derive(Debug, Clone, Default)]
pub struct Collector {
    classes: Arc<Mutex<Vec<Raw>>>,
    misplaced: Arc<Mutex<Vec<Issue>>>,
}

impl Collector {
    /// Registers the hooks that collect into this collector.
    pub fn register(&self, registry: &mut PluginRegistry) {
        registry.register_class_hook(Hook(self.clone()));
        registry.register_interface_hook(Hook(self.clone()));
        registry.register_trait_hook(Hook(self.clone()));
        registry.register_enum_hook(Hook(self.clone()));
        registry.register_function_decl_hook(Hook(self.clone()));
        registry.register_expression_hook(Hook(self.clone()));
    }

    /// The model of every class collected, by name; `files` holds the
    /// analyzed files and `workspace` is what places are relative to.
    pub fn finish(&self, files: &impl DatabaseReader, workspace: &Path) -> Vec<Class> {
        let mut raws =
            std::mem::take(&mut *self.classes.lock().unwrap_or_else(PoisonError::into_inner));
        raws.sort_by(|a, b| a.name.cmp(&b.name));
        raws.dedup_by(|a, b| a.name == b.name);
        let source = Source { files, workspace };
        raws.into_iter().map(|raw| source.class(raw)).collect()
    }

    /// A `misplaced-attribute` error for each of Ocean's attributes where
    /// the build does not read it, once per attribute.
    pub fn misplaced(&self) -> Vec<Issue> {
        let mut issues = std::mem::take(
            &mut *self
                .misplaced
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        let key = |issue: &Issue| {
            issue
                .annotations
                .first()
                .map(|annotation| (annotation.span.file_id, annotation.span.start.offset))
        };
        issues.sort_by_key(|issue| key(issue));
        issues.dedup_by(|a, b| key(a) == key(b));
        issues
    }

    fn push_class(&self, raw: Raw) {
        self.classes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(raw);
    }

    /// Reports Ocean's class attributes on `metadata`, which is `what` (an
    /// interface, an enum, ...), and `#[Env]` on its methods' parameters.
    fn class_like(&self, codebase: &CodebaseMetadata, metadata: &ClassLikeMetadata, what: &str) {
        for attribute in &metadata.attributes {
            if let Some(short) = CLASS_ATTRIBUTES
                .iter()
                .find(|name| is(attribute, name))
                .map(|name| short_name(name))
            {
                self.misplace(attribute.span, short, what);
            }
        }
        self.env_on_methods(codebase, metadata, false);
    }

    /// Reports `#[Env]` on the parameters of the methods `metadata`
    /// declares, the constructor's too unless `constructor_read`.
    fn env_on_methods(
        &self,
        codebase: &CodebaseMetadata,
        metadata: &ClassLikeMetadata,
        constructor_read: bool,
    ) {
        let mut methods: Vec<_> = metadata
            .declaring_method_ids
            .iter()
            .filter(|(_, id)| id.get_class_name() == metadata.name)
            .map(|(name, _)| *name)
            .collect();
        methods.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
        for name in methods {
            if constructor_read && name.as_bytes().eq_ignore_ascii_case(b"__construct") {
                continue;
            }
            if let Some(method) = codebase.get_method(metadata.name.as_bytes(), name.as_bytes()) {
                self.env_on_parameters(method, "a method parameter");
            }
        }
    }

    fn env_on_parameters(&self, function: &FunctionLikeMetadata, what: &str) {
        for parameter in &function.parameters {
            for attribute in &parameter.attributes {
                if is(attribute, ENV_ATTRIBUTE) {
                    self.misplace(attribute.span, "Env", what);
                }
            }
        }
    }

    /// Reports the anonymous class `metadata` (at `at`, its `new class`)
    /// when its constructor comes from a trait, by its own `use` and not
    /// through a named parent class, and has `#[Env]` parameters: an
    /// anonymous class is not built, so they get no value there. The
    /// attributes stay right for the named classes using the trait, so
    /// the error is the anonymous class's.
    fn trait_constructor(
        &self,
        codebase: &CodebaseMetadata,
        metadata: &ClassLikeMetadata,
        at: Span,
    ) {
        let Some(declaring) =
            codebase.get_declaring_method_class(metadata.name.as_bytes(), b"__construct")
        else {
            return;
        };
        let from_trait = codebase
            .get_class_like_by_name(declaring)
            .is_some_and(|class| matches!(class.kind, SymbolKind::Trait));
        let through_parent = metadata.direct_parent_class.is_some_and(|parent| {
            codebase.get_declaring_method_class(parent.as_bytes(), b"__construct")
                == Some(declaring)
        });
        if !from_trait || through_parent {
            return;
        }
        let Some(constructor) = codebase.get_method(declaring.as_bytes(), b"__construct") else {
            return;
        };
        let envs: Vec<Span> = constructor
            .parameters
            .iter()
            .flat_map(|parameter| &parameter.attributes)
            .filter(|attribute| is(attribute, ENV_ATTRIBUTE))
            .map(|attribute| attribute.span)
            .collect();
        if envs.is_empty() {
            return;
        }
        let trait_name = declared_name(codebase, declaring.as_bytes());
        let mut issue = Issue::error(format!(
            "An anonymous class takes its constructor from `{trait_name}`, whose `#[Env]` it does not get."
        ))
        .with_code(MISPLACED_ATTRIBUTE)
        .with_annotation(
            Annotation::primary(at)
                .with_message("sea build builds named classes only, so this gets no environment value."),
        )
        .with_help(
            "Give the anonymous class a constructor of its own, or use a named class: sea build reads the trait's #[Env] for a named class that uses it.",
        );
        for env in envs {
            issue = issue
                .with_annotation(Annotation::secondary(env).with_message("The trait's #[Env]."));
        }
        self.misplaced
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(issue);
    }

    fn misplace(&self, span: Span, short: &str, what: &str) {
        let read = match short {
            "Route" => "on a class, whose __invoke answers the route",
            "Binds" => "on a class that implements the interface",
            "RequestScoped" => "on a class",
            _ => "on a constructor parameter of a class",
        };
        let issue = Issue::error(format!("`#[{short}]` on {what} is not read."))
            .with_code(MISPLACED_ATTRIBUTE)
            .with_annotation(
                Annotation::primary(span)
                    .with_message(format!("sea build reads #[{short}] only {read}.")),
            )
            .with_help(format!("Move #[{short}] {read}, or remove it."));
        self.misplaced
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(issue);
    }
}

/// The code of one of Ocean's attributes where the build does not read
/// it: an error, as a route or a binding would be lost without a word.
pub const MISPLACED_ATTRIBUTE: &str = "misplaced-attribute";

/// Ocean's attributes the build reads on a class.
const CLASS_ATTRIBUTES: [&str; 3] = [ROUTE_ATTRIBUTE, BINDS_ATTRIBUTE, REQUEST_SCOPED_ATTRIBUTE];

/// `Ocean\Routing\Route` as `Route`.
fn short_name(name: &str) -> &str {
    name.rsplit('\\').next().unwrap_or(name)
}

#[derive(Debug)]
struct Hook(Collector);

static HOOK: ProviderMeta = ProviderMeta::new(
    "ocean-model",
    "Ocean's application model",
    "what sea build reads of each class",
);

impl Provider for Hook {
    fn meta() -> &'static ProviderMeta {
        &HOOK
    }
}

impl ClassDeclarationHook for Hook {
    fn on_enter_class(
        &self,
        _class: &ClassDeclaration<'_>,
        metadata: &ClassLikeMetadata,
        context: &mut HookContext<'_, '_>,
    ) -> HookResult<()> {
        let codebase = context.codebase();
        let name = metadata.original_name.as_bytes();
        let mut interfaces: Vec<String> = metadata
            .all_parent_interfaces
            .iter()
            .map(|interface| declared_name(codebase, interface.as_bytes()))
            .collect();
        interfaces.sort();
        self.0.push_class(Raw {
            name: text(name),
            span: metadata.name_span.unwrap_or(metadata.span),
            is_final: metadata.flags.is_final(),
            is_readonly: metadata.flags.is_readonly(),
            is_abstract: metadata.flags.is_abstract(),
            interfaces,
            attributes: metadata.attributes.clone(),
            constructor: method(codebase, name, b"__construct"),
            invoke: method(codebase, name, b"__invoke"),
        });
        self.0.env_on_methods(codebase, metadata, true);
        Ok(())
    }
}

impl InterfaceDeclarationHook for Hook {
    fn on_enter_interface(
        &self,
        _interface: &Interface<'_>,
        metadata: &ClassLikeMetadata,
        context: &mut HookContext<'_, '_>,
    ) -> HookResult<()> {
        self.0
            .class_like(context.codebase(), metadata, "an interface");
        Ok(())
    }
}

impl TraitDeclarationHook for Hook {
    fn on_enter_trait(
        &self,
        _trait_: &Trait<'_>,
        metadata: &ClassLikeMetadata,
        context: &mut HookContext<'_, '_>,
    ) -> HookResult<()> {
        // A trait's constructor is read where a class uses it.
        for attribute in &metadata.attributes {
            if let Some(name) = CLASS_ATTRIBUTES.iter().find(|name| is(attribute, name)) {
                self.0.misplace(attribute.span, short_name(name), "a trait");
            }
        }
        self.0.env_on_methods(context.codebase(), metadata, true);
        Ok(())
    }
}

impl EnumDeclarationHook for Hook {
    fn on_enter_enum(
        &self,
        _enum_: &Enum<'_>,
        metadata: &ClassLikeMetadata,
        context: &mut HookContext<'_, '_>,
    ) -> HookResult<()> {
        self.0.class_like(context.codebase(), metadata, "an enum");
        Ok(())
    }
}

impl FunctionDeclarationHook for Hook {
    fn on_enter_function(
        &self,
        _function: &Function<'_>,
        metadata: &FunctionLikeMetadata,
        _context: &mut HookContext<'_, '_>,
    ) -> HookResult<()> {
        self.0.env_on_parameters(metadata, "a function parameter");
        Ok(())
    }
}

impl ExpressionHook for Hook {
    fn after_expression(
        &self,
        expression: &Expression<'_>,
        context: &mut HookContext<'_, '_>,
    ) -> HookResult<()> {
        if matches!(
            expression,
            Expression::Closure(_) | Expression::ArrowFunction(_)
        ) {
            if let Some(closure) = context.get_closure_metadata(expression) {
                self.0.env_on_parameters(closure, "a closure parameter");
            }
            return Ok(());
        }
        let Expression::AnonymousClass(anonymous) = expression else {
            return Ok(());
        };
        let codebase = context.codebase();
        let span = expression.span();
        if let Some(metadata) = codebase
            .class_likes
            .values()
            .find(|class| class.span == span)
        {
            self.0.class_like(codebase, metadata, "an anonymous class");
            self.0.trait_constructor(
                codebase,
                metadata,
                anonymous.new.span.join(anonymous.class.span),
            );
        }
        Ok(())
    }
}

/// `class`'s method `name`, declared or inherited.
fn method(codebase: &CodebaseMetadata, class: &[u8], name: &[u8]) -> Option<RawMethod> {
    let declaring = codebase.get_declaring_method_class(class, name)?;
    let function: &FunctionLikeMetadata = codebase.get_method(declaring.as_bytes(), name)?;
    let method = function.method_metadata.as_ref();
    let declared_in = declared_name(codebase, declaring.as_bytes());
    Some(RawMethod {
        is_public: method.is_none_or(|method| method.visibility == Visibility::Public),
        is_static: method.is_some_and(|method| method.is_static),
        is_abstract: method.is_some_and(|method| method.is_abstract),
        span: function.name_span.unwrap_or(function.span),
        parameters: function
            .parameters
            .iter()
            .map(|parameter| raw_parameter(codebase, &declared_in, parameter))
            .collect(),
        returns: raw_type(
            codebase,
            &declared_in,
            function.return_type_declaration_metadata.as_ref(),
        ),
        declared_in,
    })
}

/// `parameter` of a method `declared_in` that class.
fn raw_parameter(
    codebase: &CodebaseMetadata,
    declared_in: &str,
    parameter: &FunctionLikeParameterMetadata,
) -> RawParameter {
    let name = text(parameter.get_name().0.as_bytes());
    RawParameter {
        name: name.strip_prefix('$').unwrap_or(&name).to_owned(),
        ty: raw_type(
            codebase,
            declared_in,
            parameter.get_type_declaration_metadata(),
        ),
        attributes: parameter.attributes.clone(),
        has_default: parameter.flags.has_default(),
        is_variadic: parameter.flags.is_variadic(),
        is_by_reference: parameter.flags.is_by_reference(),
        span: parameter.get_span(),
    }
}

/// A type `declared` in a method of `declared_in`: `parent` is that
/// class's parent, as PHP reads it there.
fn raw_type(
    codebase: &CodebaseMetadata,
    declared_in: &str,
    declared: Option<&TypeMetadata>,
) -> RawType {
    declared.map_or(RawType::None, |declared| {
        let union = &declared.type_union;
        // A declared class is a named object; one the analysis
        // found no declaration of stays a reference to its name.
        // `Foo&Bar` or `Foo<T>` is not one name: it stays as
        // written.
        let named = match union.is_single().then(|| union.get_single()) {
            Some(TAtomic::Object(TObject::Named(object)))
                if !object.is_static
                    && object.intersection_types.is_none()
                    && object.type_parameters.is_none() =>
            {
                Some(object.name)
            }
            Some(
                TAtomic::Object(TObject::Enum(TEnum { name, case: None }))
                | TAtomic::Reference(TReference::Symbol {
                    name,
                    parameters: None,
                    intersection_types: None,
                    ..
                }),
            ) => Some(*name),
            _ => None,
        };
        let named = match named {
            Some(name) if name.as_bytes().eq_ignore_ascii_case(b"parent") => codebase
                .get_class_like(declared_in.as_bytes())
                .and_then(|class| class.direct_parent_class),
            other => other,
        };
        if let Some(named) = named {
            let found = codebase.get_class_like_by_name(named);
            RawType::Named {
                name: declared_name(codebase, named.as_bytes()),
                kind: found.map_or(Kind::Unknown, |class| match class.kind {
                    SymbolKind::Class => Kind::Class,
                    SymbolKind::Interface => Kind::Interface,
                    SymbolKind::Enum => Kind::Enum,
                    SymbolKind::Trait => Kind::Trait,
                }),
                file: found.map(|class| class.span.file_id),
            }
        } else if declared_as(union, "int") {
            RawType::Int
        } else if declared_as(union, "string") {
            RawType::String
        } else {
            RawType::Other(declared.span)
        }
    })
}

/// Whether `union` is exactly the native type `id`: `int` alone, not
/// `?int` or `int|string`.
fn declared_as(union: &TUnion, id: &str) -> bool {
    union.is_single() && union.get_id().as_bytes() == id.as_bytes()
}

/// The name a class-like is declared with, or `name` as given when the
/// analysis read no declaration of it.
fn declared_name(codebase: &CodebaseMetadata, name: &[u8]) -> String {
    let name = name.strip_prefix(b"\\").unwrap_or(name);
    codebase
        .get_class_like(name)
        .map_or_else(|| text(name), |class| text(class.original_name.as_bytes()))
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// The source, to place spans and read arguments as written.
struct Source<'a, F> {
    files: &'a F,
    workspace: &'a Path,
}

impl<F: DatabaseReader> Source<'_, F> {
    fn place(&self, span: Span) -> Place {
        locate(self.files, span)
            .map(|(file, range)| Place {
                file: relative(&file, self.workspace),
                range,
            })
            .unwrap_or_default()
    }

    fn written(&self, span: Span) -> Option<Vec<u8>> {
        let file = self.files.get(&span.file_id).ok()?;
        file.contents
            .get(span.start.offset as usize..span.end.offset as usize)
            .map(<[u8]>::to_vec)
    }

    fn in_application(&self, file: FileId) -> bool {
        self.files
            .get(&file)
            .is_ok_and(|file| file.file_type == FileType::Host)
    }

    fn class(&self, raw: Raw) -> Class {
        let attributes = |name: &'static str| {
            raw.attributes
                .iter()
                .filter(move |attribute| is(attribute, name))
        };
        Class {
            name: raw.name.clone(),
            place: self.place(raw.span),
            is_final: raw.is_final,
            is_readonly: raw.is_readonly,
            is_abstract: raw.is_abstract,
            interfaces: raw.interfaces.clone(),
            routes: attributes(ROUTE_ATTRIBUTE)
                .map(|attribute| RouteAttribute {
                    method: self.argument(attribute, 0, b"method", Literal::String),
                    path: self.argument(attribute, 1, b"path", Literal::String),
                    place: self.place(attribute.span),
                })
                .collect(),
            binds: attributes(BINDS_ATTRIBUTE)
                .map(|attribute| self.argument(attribute, 0, b"interface", Literal::Class))
                .collect(),
            request_scoped: attributes(REQUEST_SCOPED_ATTRIBUTE)
                .next()
                .map(|attribute| self.place(attribute.span)),
            constructor: raw.constructor.map(|method| self.method(method)),
            invoke: raw.invoke.map(|method| self.method(method)),
        }
    }

    fn method(&self, raw: RawMethod) -> Method {
        Method {
            declared_in: raw.declared_in,
            is_public: raw.is_public,
            is_static: raw.is_static,
            is_abstract: raw.is_abstract,
            place: self.place(raw.span),
            parameters: raw
                .parameters
                .into_iter()
                .map(|parameter| self.parameter(parameter))
                .collect(),
            returns: self.ty(raw.returns),
        }
    }

    fn ty(&self, raw: RawType) -> Type {
        match raw {
            RawType::None => Type::None,
            RawType::Int => Type::Int,
            RawType::String => Type::String,
            RawType::Named { name, kind, file } => Type::Named {
                name,
                kind,
                in_application: file.is_some_and(|file| self.in_application(file)),
            },
            RawType::Other(span) => Type::Other(
                self.written(span)
                    .map(|written| text(&written))
                    .unwrap_or_default(),
            ),
        }
    }

    fn parameter(&self, raw: RawParameter) -> Parameter {
        Parameter {
            name: raw.name,
            ty: self.ty(raw.ty),
            env: raw
                .attributes
                .iter()
                .find(|attribute| is(attribute, ENV_ATTRIBUTE))
                .map(|attribute| self.argument(attribute, 0, b"name", Literal::String)),
            has_default: raw.has_default,
            is_variadic: raw.is_variadic,
            is_by_reference: raw.is_by_reference,
            place: self.place(raw.span),
        }
    }

    /// The argument at `position`, or named `name`, of `attribute`, read
    /// as a `literal`.
    fn argument(
        &self,
        attribute: &AttributeMetadata,
        position: usize,
        name: &[u8],
        literal: Literal,
    ) -> Argument {
        let found = attribute
            .arguments
            .iter()
            .enumerate()
            .find(|(index, argument)| match argument.name {
                Some(named) => named.as_bytes() == name,
                None => *index == position,
            })
            .map(|(_, argument)| argument);
        let Some(argument) = found else {
            return Argument::Missing {
                place: self.place(attribute.span),
            };
        };
        let span = argument.value_span.unwrap_or(argument.span);
        let place = self.place(span);
        let written = self.written(span).unwrap_or_default();
        let value = argument
            .value_type
            .as_ref()
            .and_then(|value| match literal {
                Literal::String if is_string_literal(&written) => {
                    value.get_single_literal_string_value().map(text)
                }
                // A class's name without the leading `\`; a string's is
                // its value as written, `\` included.
                Literal::Class if is_class_constant(&written) => {
                    value.get_single_class_string_value().map(|class| {
                        text(
                            class
                                .as_bytes()
                                .strip_prefix(b"\\")
                                .unwrap_or(class.as_bytes()),
                        )
                    })
                }
                Literal::String | Literal::Class => None,
            });
        match value {
            Some(value) => Argument::Value { value, place },
            None => Argument::NotLiteral { place },
        }
    }
}

/// What an attribute argument must be written as.
#[derive(Debug, Clone, Copy)]
enum Literal {
    /// A string literal without interpolation.
    String,
    /// `Name::class`.
    Class,
}

/// Whether `attribute` is `name`; Mago resolves names, so an alias or a
/// full name works.
fn is(attribute: &AttributeMetadata, name: &str) -> bool {
    attribute
        .name
        .as_bytes()
        .strip_prefix(b"\\")
        .unwrap_or(attribute.name.as_bytes())
        .eq_ignore_ascii_case(name.as_bytes())
}

/// Whether `text` is `Name::class`, a name without anything around it.
fn is_class_constant(text: &[u8]) -> bool {
    let Some(name) = text
        .len()
        .checked_sub(7)
        .and_then(|end| text.get(end..))
        .filter(|tail| tail.eq_ignore_ascii_case(b"::class"))
        .map(|_| &text[..text.len() - 7])
    else {
        return false;
    };
    !name.is_empty()
        && name.iter().all(|&byte| {
            byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'\\' || byte >= 0x80
        })
}
