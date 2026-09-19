//! Atomic template package updates for [`Registry`](crate::registry::Registry).
//!
//! A [`TemplatePackage`] describes a set of named templates (and partials) to
//! be applied to a registry as a single, indivisible change. The registry
//! compiles every member, verifies that all hard partial references can be
//! resolved and that the reference graph contains no new template cycles
//! *before* any visible state changes. When any member fails validation the
//! registry keeps serving the previous set of templates unchanged.
//!
//! See [`Registry::update_templates`](crate::registry::Registry::update_templates) for
//! usage and guarantees.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::error::TemplateError;
use crate::registry::Registry;
use crate::template::{
    DecoratorTemplate, HelperTemplate, Parameter, Template, TemplateElement, TemplateOptions,
};

/// A set of named templates and partials applied atomically to a
/// [`Registry`](crate::registry::Registry).
///
/// Every entry registered through [`register`](TemplatePackage::register) or
/// [`register_partial`](TemplatePackage::register_partial) becomes a member of
/// the new package. Members can reference each other freely as partials. The
/// package is committed only after the whole set compiles, every hard partial
/// reference resolves and no new template cycle is introduced. Names passed to
/// [`remove`](TemplatePackage::remove) are deleted together with their dev
/// mode file sources.
///
/// A package can also be built from a mapping or an array of `(name,
/// template)` pairs:
///
/// ```
/// use handlebars::TemplatePackage;
///
/// let package: TemplatePackage = [
///     ("index", "hello {{name}}"),
///     ("greeting", "hi"),
/// ]
/// .into_iter()
/// .collect();
/// assert_eq!(package.member_count(), 2);
/// ```
#[derive(Debug, Clone, Default)]
pub struct TemplatePackage<'a> {
    members: BTreeMap<String, Cow<'a, str>>,
    removed: BTreeSet<String>,
}

impl<'a> TemplatePackage<'a> {
    /// Create an empty package.
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a named template to the package.
    ///
    /// Adding the same name more than once replaces the previously provided
    /// source for that name in this package.
    pub fn register<S, T>(mut self, name: S, template: T) -> Self
    where
        S: Into<String>,
        T: Into<Cow<'a, str>>,
    {
        let name: String = name.into();
        self.removed.remove(&name);
        self.members.insert(name, template.into());
        self
    }

    /// Add a named template to the package in place.
    ///
    /// Useful when a package is built conditionally without consuming it.
    pub fn add<S, T>(&mut self, name: S, template: T) -> &mut Self
    where
        S: Into<String>,
        T: Into<Cow<'a, str>>,
    {
        let name: String = name.into();
        self.removed.remove(&name);
        self.members.insert(name, template.into());
        self
    }

    /// Add a named partial to the package.
    ///
    /// In handlebars-rust a registered partial is just a template, so this is
    /// equivalent to [`register`](TemplatePackage::register); the separate
    /// method exists to make the caller's intent explicit.
    pub fn register_partial<S, T>(self, name: S, partial: T) -> Self
    where
        S: Into<String>,
        T: Into<Cow<'a, str>>,
    {
        self.register(name, partial)
    }

    /// Remove a previously registered template or partial when the package is
    /// applied.
    ///
    /// The member's dev mode file source is removed as well, so it cannot be
    /// silently reloaded after the update. An insertion for the same name
    /// cancels a previous removal.
    pub fn remove<S: Into<String>>(mut self, name: S) -> Self {
        let name = name.into();
        self.members.remove(&name);
        self.removed.insert(name);
        self
    }

    /// Mark a name for removal in place.
    pub fn unregister<S: Into<String>>(&mut self, name: S) -> &mut Self {
        let name = name.into();
        self.members.remove(&name);
        self.removed.insert(name);
        self
    }

    /// Number of templates and partials that will be upserted.
    pub fn member_count(&self) -> usize {
        self.members.len()
    }

    /// Names that will be upserted.
    pub fn member_names(&self) -> impl Iterator<Item = &str> {
        self.members.keys().map(String::as_str)
    }

    /// Names that will be removed.
    pub fn removed_names(&self) -> impl Iterator<Item = &str> {
        self.removed.iter().map(String::as_str)
    }
}

impl<'a, const N: usize, S, T> From<[(S, T); N]> for TemplatePackage<'a>
where
    S: Into<String>,
    T: Into<Cow<'a, str>>,
{
    fn from(entries: [(S, T); N]) -> Self {
        entries
            .into_iter()
            .fold(TemplatePackage::new(), |mut package, (name, template)| {
                package.add(name, template);
                package
            })
    }
}

impl<'a, S, T> FromIterator<(S, T)> for TemplatePackage<'a>
where
    S: Into<String>,
    T: Into<Cow<'a, str>>,
{
    fn from_iter<I: IntoIterator<Item = (S, T)>>(iter: I) -> Self {
        iter.into_iter()
            .fold(TemplatePackage::new(), |mut package, (name, template)| {
                package.add(name, template);
                package
            })
    }
}

impl<'a> From<BTreeMap<String, Cow<'a, str>>> for TemplatePackage<'a> {
    fn from(members: BTreeMap<String, Cow<'a, str>>) -> Self {
        TemplatePackage {
            members,
            removed: BTreeSet::new(),
        }
    }
}

/// Why a particular package member (or a still-registered template) prevents a
/// package update from being committed.
///
/// Errors of this kind are grouped in a [`TemplatePackageError`], which lists
/// *all* failing members instead of aborting at the first one.
#[derive(Debug)]
#[non_exhaustive]
pub enum TemplateMemberError {
    /// The template source could not be parsed.
    Compile(TemplateError),
    /// A hard partial reference (`{{> partial}}`) cannot be resolved from the
    /// new package or the templates that remain registered.
    MissingDependency {
        /// Name of the unresolvable partial reference.
        dependency: String,
    },
    /// Following partial references from this member leads back to itself.
    DependencyCycle {
        /// Every member that participates in the strongly connected component.
        members: Vec<String>,
        /// One concrete path, from the failing member back to itself, that
        /// follows the cycle.
        path: Vec<String>,
    },
    /// The update asks for this registered template to be deleted, but a
    /// template that remains visible still includes it as a hard partial.
    StillReferenced {
        /// Names of the remaining templates that still include it.
        referenced_by: Vec<String>,
    },
}

impl std::fmt::Display for TemplateMemberError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TemplateMemberError::Compile(err) => write!(f, "compile error: {err}"),
            TemplateMemberError::MissingDependency { dependency } => {
                write!(f, "references missing partial {dependency:?}")
            }
            TemplateMemberError::DependencyCycle { members, path } => {
                write!(
                    f,
                    "partial dependency cycle among [{}]: {}",
                    members.join(", "),
                    path.join(" -> ")
                )
            }
            TemplateMemberError::StillReferenced { referenced_by } => {
                write!(
                    f,
                    "cannot be removed, still included by [{}]",
                    referenced_by.join(", ")
                )
            }
        }
    }
}

impl std::error::Error for TemplateMemberError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            TemplateMemberError::Compile(err) => Some(err),
            _ => None,
        }
    }
}

/// Error returned by [`Registry::update_templates`] when a package cannot be
/// committed.
///
/// The failure report lists every member that failed validation, sorted by
/// name, so the message is stable regardless of insertion order. When this
/// error is returned the registry is left completely untouched.
#[derive(Debug)]
pub struct TemplatePackageError {
    member_errors: BTreeMap<String, TemplateMemberError>,
}

impl TemplatePackageError {
    fn new(member_errors: BTreeMap<String, TemplateMemberError>) -> Self {
        Self { member_errors }
    }

    /// Names of all members the error report contains.
    pub fn member_names(&self) -> impl Iterator<Item = &str> {
        self.member_errors.keys().map(String::as_str)
    }

    /// Number of members listed in this error.
    pub fn member_count(&self) -> usize {
        self.member_errors.len()
    }

    /// Returns `true` when this report contains the given member.
    pub fn contains_member(&self, name: &str) -> bool {
        self.member_errors.contains_key(name)
    }

    /// Detailed error for a member, if present.
    pub fn error_for(&self, name: &str) -> Option<&TemplateMemberError> {
        self.member_errors.get(name)
    }

    /// Iterate over `(member name, error)` pairs in name order.
    pub fn members(&self) -> impl Iterator<Item = (&str, &TemplateMemberError)> {
        self.member_errors
            .iter()
            .map(|(name, err)| (name.as_str(), err))
    }
}

impl std::fmt::Display for TemplatePackageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(
            f,
            "Template package update rejected for {} member(s):",
            self.member_errors.len()
        )?;
        for (name, err) in &self.member_errors {
            writeln!(f, "  - {name}: {err}")?;
        }
        Ok(())
    }
}

impl std::error::Error for TemplatePackageError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        None
    }
}

fn literal_string_name(parameter: &Parameter) -> Option<String> {
    match parameter {
        Parameter::Literal(Value::String(name)) => Some(name.clone()),
        _ => None,
    }
}

fn static_partial_name(parameter: &Parameter) -> Option<&str> {
    match parameter {
        Parameter::Name(name) if !name.is_empty() && !name.starts_with('@') => Some(name.as_str()),
        _ => None,
    }
}

fn name_visible(scopes: &[BTreeSet<String>], name: &str) -> bool {
    scopes.iter().any(|scope| scope.contains(name))
}

fn walk_helper(
    helper: &HelperTemplate,
    scopes: &mut Vec<BTreeSet<String>>,
    edges: &mut BTreeSet<String>,
) {
    if let Some(template) = helper.template.as_ref() {
        walk_template(template, scopes, edges);
    }
    if let Some(inverse) = helper.inverse.as_ref() {
        walk_template(inverse, scopes, edges);
    }
}

fn walk_partial(
    decorator: &DecoratorTemplate,
    hard_dependency: bool,
    scopes: &mut Vec<BTreeSet<String>>,
    edges: &mut BTreeSet<String>,
) {
    if hard_dependency {
        if let Some(name) = static_partial_name(&decorator.name) {
            if !name_visible(scopes, name) {
                edges.insert(name.to_owned());
            }
        }
    }
    if let Some(template) = decorator.template.as_ref() {
        scopes.push(scopes.last().cloned().unwrap_or_default());
        walk_template(template, scopes, edges);
        scopes.pop();
    }
}

fn walk_template(
    template: &Template,
    scopes: &mut Vec<BTreeSet<String>>,
    edges: &mut BTreeSet<String>,
) {
    for element in &template.elements {
        match element {
            TemplateElement::RawString(_) | TemplateElement::Comment(_) => {}
            TemplateElement::Expression(helper)
            | TemplateElement::HtmlExpression(helper)
            | TemplateElement::HelperBlock(helper) => walk_helper(helper, scopes, edges),
            TemplateElement::DecoratorBlock(decorator) => {
                if decorator.name.as_name() == Some("inline") {
                    // The inline partial becomes available to everything that
                    // follows it in the enclosing scope, while its own body is
                    // compiled in a fresh scope.
                    if let Some(inline_template) = decorator.template.as_ref() {
                        scopes.push(scopes.last().cloned().unwrap_or_default());
                        walk_template(inline_template, scopes, edges);
                        scopes.pop();
                    }
                    if let Some(name) = decorator.params.first().and_then(literal_string_name) {
                        scopes.last_mut().expect("scope frame").insert(name);
                    }
                } else if let Some(template) = decorator.template.as_ref() {
                    scopes.push(scopes.last().cloned().unwrap_or_default());
                    walk_template(template, scopes, edges);
                    scopes.pop();
                }
            }
            TemplateElement::DecoratorExpression(_) => {}
            TemplateElement::PartialExpression(decorator) => {
                walk_partial(decorator, true, scopes, edges);
            }
            TemplateElement::PartialBlock(decorator) => {
                walk_partial(decorator, false, scopes, edges);
            }
        }
    }
}

/// Hard partial references of a template, excluding inline partials defined
/// within it and excluding soft `{{#> partial}}` block references, which are
/// allowed to fall back to their block body at render time.
fn hard_partial_dependencies(template: &Template) -> BTreeSet<String> {
    let mut edges = BTreeSet::new();
    walk_template(template, &mut vec![BTreeSet::new()], &mut edges);
    edges
}

struct Tarjan<'a> {
    graph: &'a BTreeMap<String, BTreeSet<String>>,
    index: usize,
    indices: BTreeMap<String, usize>,
    lowlinks: BTreeMap<String, usize>,
    stack: Vec<String>,
    on_stack: BTreeSet<String>,
    components: Vec<Vec<String>>,
}

impl<'a> Tarjan<'a> {
    fn run(graph: &'a BTreeMap<String, BTreeSet<String>>) -> Vec<Vec<String>> {
        let mut state = Tarjan {
            graph,
            index: 0,
            indices: BTreeMap::new(),
            lowlinks: BTreeMap::new(),
            stack: Vec::new(),
            on_stack: BTreeSet::new(),
            components: Vec::new(),
        };
        for node in graph.keys() {
            if !state.indices.contains_key(node) {
                state.strong_connect(node);
            }
        }
        state.components
    }

    fn strong_connect(&mut self, node: &str) {
        self.indices.insert(node.to_owned(), self.index);
        self.lowlinks.insert(node.to_owned(), self.index);
        self.index += 1;
        self.stack.push(node.to_owned());
        self.on_stack.insert(node.to_owned());

        if let Some(neighbours) = self.graph.get(node) {
            for neighbour in neighbours {
                if !self.indices.contains_key(neighbour) {
                    self.strong_connect(neighbour);
                    let child = self.lowlinks[neighbour];
                    let lowlink = self.lowlinks[node];
                    if child < lowlink {
                        self.lowlinks.insert(node.to_owned(), child);
                    }
                } else if self.on_stack.contains(neighbour) {
                    let neighbour_index = self.indices[neighbour];
                    let lowlink = self.lowlinks[node];
                    if neighbour_index < lowlink {
                        self.lowlinks.insert(node.to_owned(), neighbour_index);
                    }
                }
            }
        }

        if self.lowlinks[node] == self.indices[node] {
            let mut component = Vec::new();
            loop {
                let member = self.stack.pop().expect("tarjan stack");
                self.on_stack.remove(&member);
                component.push(member.clone());
                if member == node {
                    break;
                }
            }
            component.sort();
            self.components.push(component);
        }
    }
}

fn component_has_cycle(component: &[String], graph: &BTreeMap<String, BTreeSet<String>>) -> bool {
    if component.len() > 1 {
        return true;
    }
    let node = &component[0];
    graph.get(node).is_some_and(|edges| edges.contains(node))
}

/// Deterministic walk through one cycle inside a strongly connected
/// component, starting at its smallest member.
fn find_cycle_path(
    start: &str,
    component: &BTreeSet<String>,
    graph: &BTreeMap<String, BTreeSet<String>>,
) -> Vec<String> {
    let mut path = vec![start.to_owned()];
    let mut current = start.to_owned();
    loop {
        if current == start && path.len() > 1 {
            return path;
        }
        let next = graph
            .get(&current)
            .into_iter()
            .flatten()
            .filter(|candidate| component.contains(*candidate))
            .find(|candidate| **candidate == start || !path.iter().any(|node| node == *candidate));
        match next {
            Some(next) => {
                let next = next.clone();
                path.push(next.clone());
                current = next;
            }
            None => return path,
        }
    }
}

impl<'reg> Registry<'reg> {
    /// Apply a [`TemplatePackage`] atomically.
    ///
    /// The package lists templates (and partials) to insert or replace and,
    /// optionally, names to remove. Package members may reference each other
    /// or templates that stay registered.
    ///
    /// The update has a single commit point:
    ///
    /// 1. Every new member is compiled with the registry's current options.
    /// 2. Every hard partial reference (`{{> partial}}`) of the resulting
    ///    template set is resolved against the package plus the templates that
    ///    remain registered.
    /// 3. The resulting reference graph is checked for new template cycles,
    ///    which would otherwise recurse infinitely while rendering.
    ///
    /// Only when all three checks pass are the compiled templates and dev mode
    /// sources swapped in. If anything fails, none of the steps are visible:
    /// templates render exactly as before the call and the returned
    /// [`TemplatePackageError`] lists *all* failing members at once, in name
    /// order.
    ///
    /// Applying the same unchanged package repeatedly is idempotent. Removed
    /// names also lose their dev mode file sources, so a deleted member is not
    /// resurrected by an on-disk template while dev mode is enabled.
    ///
    /// ```
    /// use handlebars::{Handlebars, TemplatePackage};
    ///
    /// let mut hbs = Handlebars::new();
    /// let package = TemplatePackage::from([
    ///     ("page", "<h1>{{> heading}}</h1>"),
    ///     ("heading", "hello {{name}}"),
    /// ]);
    /// hbs.update_templates(package).unwrap();
    ///
    /// assert_eq!(
    ///     hbs.render("page", &serde_json::json!({"name": "Ada"})).unwrap(),
    ///     "<h1>hello Ada</h1>"
    /// );
    ///
    /// // Drop "heading": the package fails because "page" still references it,
    /// // and nothing visible changes.
    /// let broken = TemplatePackage::new()
    ///     .register("page", "<h1>{{> heading}}</h1>")
    ///     .remove("heading")
    ///     .clone();
    /// let err = hbs.update_templates(broken).unwrap_err();
    /// assert!(err.contains_member("heading"));
    /// assert!(hbs.has_template("heading"));
    /// assert_eq!(
    ///     hbs.render("page", &serde_json::json!({"name": "Ada"})).unwrap(),
    ///     "<h1>hello Ada</h1>"
    /// );
    /// ```
    pub fn update_templates<'a>(
        &mut self,
        package: TemplatePackage<'a>,
    ) -> Result<(), TemplatePackageError> {
        self.validate_and_commit(package)
    }

    fn validate_and_commit<'a>(
        &mut self,
        package: TemplatePackage<'a>,
    ) -> Result<(), TemplatePackageError> {
        if package.members.is_empty() && package.removed.is_empty() {
            return Ok(());
        }

        let mut member_errors: BTreeMap<String, TemplateMemberError> = BTreeMap::new();
        let mut compiled: BTreeMap<String, Template> = BTreeMap::new();

        for (name, source) in &package.members {
            match Template::compile2(
                source.as_ref(),
                TemplateOptions {
                    name: Some(name.clone()),
                    is_partial: false,
                    prevent_indent: self.prevent_indent,
                },
            ) {
                Ok(template) => {
                    compiled.insert(name.clone(), template);
                }
                Err(err) => {
                    member_errors.insert(name.clone(), TemplateMemberError::Compile(err));
                }
            }
        }
        let upsert_names: BTreeSet<String> = package.members.keys().cloned().collect();
        let removed_names: BTreeSet<String> = package
            .removed
            .iter()
            .filter(|name| !upsert_names.contains(*name))
            .cloned()
            .collect();

        let mut universe: BTreeSet<String> = self
            .templates
            .keys()
            .filter(|name| !removed_names.contains(*name))
            .cloned()
            .collect();
        universe.extend(upsert_names.iter().cloned());

        let resolve_template = |name: &str| -> Option<&Template> {
            compiled.get(name).or_else(|| self.templates.get(name))
        };

        let mut graph: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut missing_dependencies: BTreeMap<String, String> = BTreeMap::new();
        let mut referenced_by: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

        for referrer in &universe {
            let Some(template) = resolve_template(referrer) else {
                continue;
            };
            let dependencies = hard_partial_dependencies(template);
            let mut edges = BTreeSet::new();
            for dependency in dependencies {
                if universe.contains(&dependency) {
                    edges.insert(dependency);
                } else if removed_names.contains(&dependency) {
                    referenced_by
                        .entry(dependency)
                        .or_default()
                        .insert(referrer.to_owned());
                } else if upsert_names.contains(referrer) && !member_errors.contains_key(referrer) {
                    missing_dependencies
                        .entry(referrer.to_owned())
                        .or_insert(dependency);
                }
            }
            graph.insert(referrer.to_owned(), edges);
        }

        for (name, referrers) in referenced_by {
            member_errors
                .entry(name)
                .or_insert_with(|| TemplateMemberError::StillReferenced {
                    referenced_by: referrers.into_iter().collect(),
                });
        }

        for (member, dependency) in missing_dependencies {
            member_errors
                .entry(member)
                .or_insert_with(|| TemplateMemberError::MissingDependency { dependency });
        }

        for component in Tarjan::run(&graph) {
            if !component_has_cycle(&component, &graph) {
                continue;
            }
            let component_set: BTreeSet<String> = component.iter().cloned().collect();
            let touches_package = component.iter().any(|member| upsert_names.contains(member));
            if !touches_package {
                continue;
            }
            for member in &component {
                if upsert_names.contains(member) && !member_errors.contains_key(member) {
                    let path = find_cycle_path(member, &component_set, &graph);
                    member_errors.insert(
                        member.clone(),
                        TemplateMemberError::DependencyCycle {
                            members: component.clone(),
                            path,
                        },
                    );
                }
            }
        }

        if !member_errors.is_empty() {
            return Err(TemplatePackageError::new(member_errors));
        }

        for name in &removed_names {
            self.templates.remove(name);
            self.template_sources.remove(name);
        }
        for (name, template) in compiled {
            self.template_sources.remove(&name);
            self.templates.insert(name, template);
        }

        Ok(())
    }
}
