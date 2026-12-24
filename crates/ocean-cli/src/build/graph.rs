//! The container's graph: every class the Actions need, how each is
//! constructed, and in which scope.
//!
//! A constructor parameter is the Request, an `#[Env]` value (`int` or
//! `string`, without a default: the variable is always read), an
//! application class, or an interface the one class that `#[Binds]` it
//! implements; one with a default value and none of these (an interface no
//! class binds included) is left to its default. A class is request-scoped
//! when it has
//! `#[RequestScoped]` or needs the Request or a request-scoped class;
//! every other class is built once per worker and shared, so it must be
//! `readonly`.

use std::collections::HashMap;

use ocean_analyzer::model::{Argument, Class, Kind, Parameter, Place, Type};

use super::routes::{Entry, written};
use super::{Problem, REQUEST};

/// What a constructor argument is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    Request,
    /// The environment value at this index of [`Graph::envs`].
    Env(usize),
    /// The class at this index of [`Graph::nodes`].
    Service(usize),
}

/// A class the container builds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub class: String,
    /// The constructor's arguments, by parameter name, in declared order.
    pub arguments: Vec<(String, Need)>,
    pub request_scoped: bool,
}

/// An `#[Env]` variable and the type it is read as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvVar {
    pub name: String,
    pub int: bool,
}

/// The container's graph.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Graph {
    pub nodes: Vec<Node>,
    pub envs: Vec<EnvVar>,
    /// The Actions' nodes, in route order, once each.
    pub actions: Vec<usize>,
    /// The worker-scoped nodes `boot` builds, each after what it needs.
    pub boot: Vec<usize>,
    /// The worker-scoped nodes request-scoped ones need, kept as private
    /// properties.
    pub shared: Vec<usize>,
    /// The environment values request-scoped nodes need, kept as private
    /// properties.
    pub shared_envs: Vec<usize>,
}

impl Graph {
    /// The graph of the Actions of `table`; what cannot be built goes to
    /// `problems`.
    pub fn resolve(classes: &[Class], table: &[Entry], problems: &mut Vec<Problem>) -> Self {
        let mut resolver = Resolver {
            classes: classes
                .iter()
                .map(|class| (class.name.as_str(), class))
                .collect(),
            bindings: bindings(classes, problems),
            graph: Self::default(),
            index: HashMap::new(),
            stack: Vec::new(),
            envs: HashMap::new(),
            problems,
        };
        for entry in table {
            if let Some(node) = resolver.node(&entry.action, None, None)
                && !resolver.graph.actions.contains(&node)
            {
                resolver.graph.actions.push(node);
            }
        }
        let mut graph = resolver.graph;
        graph.order();
        graph
    }

    /// Fills [`Self::boot`], [`Self::shared`] and [`Self::shared_envs`].
    fn order(&mut self) {
        let mut built = vec![false; self.nodes.len()];
        let mut boot = Vec::new();
        let mut shared = Vec::new();
        let mut shared_envs = Vec::new();
        for &action in &self.actions.clone() {
            if self.nodes[action].request_scoped {
                self.request_needs(action, &mut built, &mut boot, &mut shared, &mut shared_envs);
            } else {
                self.build(action, &mut built, &mut boot);
            }
        }
        self.boot = boot;
        self.shared = shared;
        self.shared_envs = shared_envs;
    }

    fn build(&self, node: usize, built: &mut [bool], boot: &mut Vec<usize>) {
        if built[node] {
            return;
        }
        built[node] = true;
        for (_, need) in &self.nodes[node].arguments {
            if let Need::Service(dependency) = need {
                self.build(*dependency, built, boot);
            }
        }
        boot.push(node);
    }

    fn request_needs(
        &self,
        node: usize,
        built: &mut [bool],
        boot: &mut Vec<usize>,
        shared: &mut Vec<usize>,
        shared_envs: &mut Vec<usize>,
    ) {
        for (_, need) in &self.nodes[node].arguments {
            match *need {
                Need::Service(dependency) if self.nodes[dependency].request_scoped => {
                    self.request_needs(dependency, built, boot, shared, shared_envs);
                }
                Need::Service(dependency) => {
                    self.build(dependency, built, boot);
                    if !shared.contains(&dependency) {
                        shared.push(dependency);
                    }
                }
                Need::Env(env) => {
                    if !shared_envs.contains(&env) {
                        shared_envs.push(env);
                    }
                }
                Need::Request => {}
            }
        }
    }

    /// The request-scoped nodes `node` needs, each after what it needs,
    /// `node` last.
    pub fn request_chain(&self, node: usize) -> Vec<usize> {
        fn visit(graph: &Graph, node: usize, chain: &mut Vec<usize>) {
            if chain.contains(&node) {
                return;
            }
            for (_, need) in &graph.nodes[node].arguments {
                if let Need::Service(dependency) = *need
                    && graph.nodes[dependency].request_scoped
                {
                    visit(graph, dependency, chain);
                }
            }
            chain.push(node);
        }
        let mut chain = Vec::new();
        visit(self, node, &mut chain);
        chain
    }

    /// Whether building `chain` takes the Request.
    pub fn takes_request(&self, chain: &[usize]) -> bool {
        chain.iter().any(|&node| {
            self.nodes[node]
                .arguments
                .iter()
                .any(|(_, need)| *need == Need::Request)
        })
    }
}

/// Each interface and the class that binds it; refused bindings go to
/// `problems`.
fn bindings<'a>(classes: &'a [Class], problems: &mut Vec<Problem>) -> HashMap<String, &'a Class> {
    let mut bound: HashMap<String, (&'a Class, Place)> = HashMap::new();
    for class in classes {
        for binds in &class.binds {
            let interface = match binds {
                Argument::Value { value, .. } => value,
                Argument::NotLiteral { place } | Argument::Missing { place } => {
                    problems.push(
                        Problem::new(
                            "invalid-binding",
                            place,
                            "#[Binds] must name the interface as Interface::class.",
                        )
                        .help(
                            "Write #[Binds(OrderRepository::class)]: the build reads the source.",
                        ),
                    );
                    continue;
                }
            };
            let place = binds.place();
            if !class.interfaces.contains(interface) {
                problems.push(
                    Problem::new(
                        "invalid-binding",
                        place,
                        format!(
                            "`{}` binds `{interface}` but does not implement it.",
                            class.name
                        ),
                    )
                    .help(format!(
                        "Add `implements {interface}` or bind an interface it implements."
                    )),
                );
                continue;
            }
            if class.is_abstract {
                problems.push(Problem::new(
                    "invalid-binding",
                    place,
                    format!("`{}` binds `{interface}` but is abstract.", class.name),
                ));
                continue;
            }
            if let Some((first, first_place)) = bound.get(interface) {
                problems.push(
                    Problem::new(
                        "duplicate-binding",
                        place,
                        format!(
                            "`{interface}` is bound twice, by `{}` and `{}`.",
                            first.name, class.name
                        ),
                    )
                    .related(first_place, "The other binding.")
                    .help("Keep one #[Binds] per interface."),
                );
                continue;
            }
            bound.insert(interface.clone(), (class, place.clone()));
        }
    }
    bound
        .into_iter()
        .map(|(interface, (class, _))| (interface, class))
        .collect()
}

struct Resolver<'a, 'p> {
    classes: HashMap<&'a str, &'a Class>,
    bindings: HashMap<String, &'a Class>,
    graph: Graph,
    /// Each class resolved, or `None` when it cannot be built.
    index: HashMap<String, Option<usize>>,
    /// The classes being resolved, to find a cycle, each with the
    /// interface it was asked for as, if any.
    stack: Vec<(String, Option<String>)>,
    /// Each variable's index in `graph.envs` and where it was first read.
    envs: HashMap<String, (usize, Place)>,
    problems: &'p mut Vec<Problem>,
}

impl Resolver<'_, '_> {
    /// The node of the application class `name`, asked for at `from`, as
    /// the interface `via` when it binds the one asked for.
    fn node(&mut self, name: &str, from: Option<&Place>, via: Option<&str>) -> Option<usize> {
        let class = *self.classes.get(name)?;
        if class.is_abstract {
            // Told to each class that needs it, where it does: that is what
            // to change.
            let message = match self.stack.last() {
                Some((needer, _)) => {
                    format!("`{needer}` needs `{name}`, which is abstract and cannot be built.")
                }
                None => format!("`{name}` is abstract and cannot be built."),
            };
            let mut problem =
                Problem::new("unbuildable-class", from.unwrap_or(&class.place), message)
                    .help("Depend on an interface a class #[Binds], or on a concrete class.");
            if from.is_some() {
                problem = problem.related(&class.place, "The abstract class.");
            }
            self.problems.push(problem);
            return None;
        }
        if let Some(done) = self.index.get(name) {
            return *done;
        }
        if let Some(start) = self.stack.iter().position(|(on, _)| on == name) {
            // Each step as it was asked for: a class bound to an interface
            // names the interface too, which is what its needer wrote.
            let step = |class: &str, via: Option<&str>| match via {
                Some(interface) => format!("{class} (as {interface})"),
                None => class.to_owned(),
            };
            let cycle: Vec<String> = std::iter::once(name.to_owned())
                .chain(
                    self.stack[start + 1..]
                        .iter()
                        .map(|(class, via)| step(class, via.as_deref())),
                )
                .chain(std::iter::once(step(name, via)))
                .collect();
            let mut problem = Problem::new(
                "dependency-cycle",
                &class.place,
                format!("`{name}` needs itself: {}.", cycle.join(" -> ")),
            )
            .help("Break the cycle: a class cannot be built before what it needs.");
            if let Some(from) = from {
                problem = problem.related(from, "Where the cycle closes.");
            }
            self.problems.push(problem);
            return None;
        }
        self.stack.push((name.to_owned(), via.map(str::to_owned)));
        let node = self.build(class);
        self.stack.pop();
        self.index.insert(name.to_owned(), node);
        node
    }

    fn build(&mut self, class: &Class) -> Option<usize> {
        let mut fine = true;
        let mut arguments = Vec::new();
        if let Some(constructor) = &class.constructor {
            if !constructor.is_public {
                self.problems.push(Problem::new(
                    "unbuildable-class",
                    &constructor.place,
                    format!("`{}`'s constructor is not public.", class.name),
                ));
                return None;
            }
            for parameter in &constructor.parameters {
                match self.need(class, parameter) {
                    Ok(Some(need)) => arguments.push((parameter.name.clone(), need)),
                    Ok(None) => {}
                    Err(()) => fine = false,
                }
            }
        }
        if !fine {
            return None;
        }
        let request_scoped = class.request_scoped.is_some()
            || arguments.iter().any(|(_, need)| match *need {
                Need::Request => true,
                Need::Service(node) => self.graph.nodes[node].request_scoped,
                Need::Env(_) => false,
            });
        if !request_scoped && !class.is_readonly {
            self.problems.push(
                Problem::new(
                    "shared-state",
                    &class.place,
                    format!(
                        "`{}` is built once per worker and shared by every request, so it must be readonly.",
                        class.name
                    ),
                )
                .help("Declare it `final readonly class`, or mark it #[RequestScoped] when it holds a request's data."),
            );
            return None;
        }
        self.graph.nodes.push(Node {
            class: class.name.clone(),
            arguments,
            request_scoped,
        });
        Some(self.graph.nodes.len() - 1)
    }

    /// What `parameter` of `class`'s constructor is; `Ok(None)` leaves it
    /// to its default.
    fn need(&mut self, class: &Class, parameter: &Parameter) -> Result<Option<Need>, ()> {
        let place = &parameter.place;
        if parameter.is_variadic || parameter.is_by_reference {
            self.problems.push(Problem::new(
                "unbuildable-parameter",
                place,
                format!(
                    "`${}` of `{}`'s constructor is variadic or by reference; the build passes one value.",
                    parameter.name, class.name
                ),
            ));
            return Err(());
        }
        if let Some(env) = &parameter.env {
            return self.env(class, parameter, env).map(Some);
        }
        let refused = |message: String, help: &str| {
            Problem::new("unbuildable-parameter", place, message).help(help)
        };
        match &parameter.ty {
            Type::Named { name, .. } if name == REQUEST => Ok(Some(Need::Request)),
            Type::Named {
                name,
                kind: Kind::Interface,
                ..
            } => match self
                .bindings
                .get(name.as_str())
                .map(|class| class.name.clone())
            {
                Some(binder) => self
                    .node(&binder, Some(place), Some(name))
                    .map(|node| Some(Need::Service(node)))
                    .ok_or(()),
                None if parameter.has_default => Ok(None),
                None => {
                    self.problems.push(
                        Problem::new(
                            "unbound-interface",
                            place,
                            format!("No class binds `{name}`, which `{}` needs.", class.name),
                        )
                        .help(format!(
                            "Add #[Binds({}::class)] to the class that implements it.",
                            super::short(name)
                        )),
                    );
                    Err(())
                }
            },
            Type::Named {
                name,
                kind: Kind::Class,
                in_application: true,
            } => self
                .node(name, Some(place), None)
                .map(|node| Some(Need::Service(node)))
                .ok_or(()),
            _ if parameter.has_default => Ok(None),
            Type::Named {
                name,
                kind: Kind::Class,
                in_application: false,
            } => {
                self.problems.push(refused(
                    format!("`{name}` is not one of the application's classes; the build constructs those only."),
                    "Depend on an interface the application binds, or on an application class that wraps it.",
                ));
                Err(())
            }
            Type::Int | Type::String => {
                self.problems.push(refused(
                    format!(
                        "`${}` of `{}`'s constructor is `{}` without #[Env]: the build has no value for it.",
                        parameter.name,
                        class.name,
                        written(&parameter.ty)
                    ),
                    "Read it from the environment with #[Env('NAME')], or give it a default value.",
                ));
                Err(())
            }
            other => {
                self.problems.push(refused(
                    format!(
                        "`${}` of `{}`'s constructor is `{}`, which the build cannot provide.",
                        parameter.name,
                        class.name,
                        written(other)
                    ),
                    "A constructor takes application classes, bound interfaces, the Request, or #[Env] int and string values.",
                ));
                Err(())
            }
        }
    }

    /// The `#[Env]` value of `parameter`.
    fn env(&mut self, class: &Class, parameter: &Parameter, env: &Argument) -> Result<Need, ()> {
        let name = match env {
            Argument::Value { value, .. } if !value.is_empty() => value,
            other => {
                self.problems.push(
                    Problem::new(
                        "invalid-env",
                        other.place(),
                        "#[Env] must name the variable as a string literal.",
                    )
                    .help("Write #[Env('DATABASE_URL')]: the build reads the source."),
                );
                return Err(());
            }
        };
        if parameter.has_default {
            self.problems.push(
                Problem::new(
                    "invalid-env",
                    &parameter.place,
                    format!(
                        "`${}` of `{}` has a default, which #[Env] never uses: the build always reads {name}.",
                        parameter.name, class.name
                    ),
                )
                .help("Remove the default, or remove #[Env] to keep the default."),
            );
            return Err(());
        }
        let int = match parameter.ty {
            Type::Int => true,
            Type::String => false,
            _ => {
                self.problems.push(Problem::new(
                    "invalid-env",
                    &parameter.place,
                    format!(
                        "`${}` of `{}` reads {name} as `{}`; #[Env] reads string or int.",
                        parameter.name,
                        class.name,
                        written(&parameter.ty)
                    ),
                ));
                return Err(());
            }
        };
        if let Some((index, first)) = self.envs.get(name) {
            if self.graph.envs[*index].int != int {
                self.problems.push(
                    Problem::new(
                        "invalid-env",
                        &parameter.place,
                        format!("{name} is read as int in one place and as string in another."),
                    )
                    .related(first, "The other read."),
                );
                return Err(());
            }
            return Ok(Need::Env(*index));
        }
        self.graph.envs.push(EnvVar {
            name: name.clone(),
            int,
        });
        let index = self.graph.envs.len() - 1;
        self.envs
            .insert(name.clone(), (index, parameter.place.clone()));
        Ok(Need::Env(index))
    }
}
