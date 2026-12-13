//! Collects the application model ([`crate::model`]) during the analysis:
//! a class declaration hook records each class of the checked files as
//! Mago's codex has it (attributes, constructor, `__invoke`, interfaces),
//! and [`Collector::finish`] turns that into the model once the analysis
//! is over, with the source at hand to tell a literal argument from
//! anything else, as [`super::rules::resolve`] does for `#[Allow]`.
//!
//! The analysis reads every file once; the model costs one hook per class
//! declaration, not a second pass.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use mago_analyzer::plugin::{
    ClassDeclarationHook, HookContext, HookResult, PluginRegistry, Provider, ProviderMeta,
};
use mago_codex::metadata::CodebaseMetadata;
use mago_codex::metadata::attribute::AttributeMetadata;
use mago_codex::metadata::class_like::ClassLikeMetadata;
use mago_codex::metadata::function_like::FunctionLikeMetadata;
use mago_codex::metadata::parameter::FunctionLikeParameterMetadata;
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
use mago_span::Span;
use mago_syntax::cst::Class as ClassDeclaration;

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

/// The classes the hook saw. The analyzer runs files on several threads,
/// hence the mutex.
#[derive(Debug, Clone, Default)]
pub struct Collector(Arc<Mutex<Vec<Raw>>>);

impl Collector {
    /// Registers the hook that collects into this collector.
    pub fn register(&self, registry: &mut PluginRegistry) {
        registry.register_class_hook(Hook(self.clone()));
    }

    /// The model of every class collected, by name; `files` holds the
    /// analyzed files and `workspace` is what places are relative to.
    pub fn finish(&self, files: &impl DatabaseReader, workspace: &Path) -> Vec<Class> {
        let mut raws = std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner));
        raws.sort_by(|a, b| a.name.cmp(&b.name));
        raws.dedup_by(|a, b| a.name == b.name);
        let source = Source { files, workspace };
        raws.into_iter().map(|raw| source.class(raw)).collect()
    }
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
        let raw = Raw {
            name: text(name),
            span: metadata.name_span.unwrap_or(metadata.span),
            is_final: metadata.flags.is_final(),
            is_readonly: metadata.flags.is_readonly(),
            is_abstract: metadata.flags.is_abstract(),
            interfaces,
            attributes: metadata.attributes.clone(),
            constructor: method(codebase, name, b"__construct"),
            invoke: method(codebase, name, b"__invoke"),
        };
        self.0
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(raw);
        Ok(())
    }
}

/// `class`'s method `name`, declared or inherited.
fn method(codebase: &CodebaseMetadata, class: &[u8], name: &[u8]) -> Option<RawMethod> {
    let declaring = codebase.get_declaring_method_class(class, name)?;
    let function: &FunctionLikeMetadata = codebase.get_method(declaring.as_bytes(), name)?;
    let method = function.method_metadata.as_ref();
    Some(RawMethod {
        declared_in: declared_name(codebase, declaring.as_bytes()),
        is_public: method.is_none_or(|method| method.visibility == Visibility::Public),
        is_static: method.is_some_and(|method| method.is_static),
        is_abstract: method.is_some_and(|method| method.is_abstract),
        span: function.name_span.unwrap_or(function.span),
        parameters: function
            .parameters
            .iter()
            .map(|parameter| raw_parameter(codebase, parameter))
            .collect(),
    })
}

fn raw_parameter(
    codebase: &CodebaseMetadata,
    parameter: &FunctionLikeParameterMetadata,
) -> RawParameter {
    let name = text(parameter.get_name().0.as_bytes());
    RawParameter {
        name: name.strip_prefix('$').unwrap_or(&name).to_owned(),
        ty: parameter
            .get_type_declaration_metadata()
            .map_or(RawType::None, |declared| {
                let union = &declared.type_union;
                // A declared class is a named object; one the analysis
                // found no declaration of stays a reference to its name.
                let named = match union.is_single().then(|| union.get_single()) {
                    Some(TAtomic::Object(TObject::Named(object))) if !object.is_static => {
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
            }),
        attributes: parameter.attributes.clone(),
        has_default: parameter.flags.has_default(),
        is_variadic: parameter.flags.is_variadic(),
        is_by_reference: parameter.flags.is_by_reference(),
        span: parameter.get_span(),
    }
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
        }
    }

    fn parameter(&self, raw: RawParameter) -> Parameter {
        Parameter {
            name: raw.name,
            ty: match raw.ty {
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
            },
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
                Literal::Class if is_class_constant(&written) => value
                    .get_single_class_string_value()
                    .map(|class| text(class.as_bytes())),
                Literal::String | Literal::Class => None,
            });
        match value {
            Some(value) => Argument::Value {
                value: value
                    .strip_prefix('\\')
                    .map_or(value.clone(), str::to_owned),
                place,
            },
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
