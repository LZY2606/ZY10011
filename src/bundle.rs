use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;

use crate::error::TemplateError;
use crate::template::{DecoratorTemplate, HelperTemplate, Parameter, Template, TemplateElement};

/// A named, self-contained set of templates and partials that is committed
/// to a [`Registry`](crate::Registry) as one atomic unit.
///
/// A bundle is the unit of versioning for a group of templates that
/// reference each other. Members of a bundle may include each other with
/// the partial syntax (`{{> name}}` or `{{#> name}}`). When the bundle is
/// committed via
/// [`Registry::register_template_bundle`](crate::Registry::register_template_bundle),
/// every member must compile and every static partial reference must
/// resolve to another member of the same bundle (or to an inline partial
/// defined within the referring template). If any member fails, the whole
/// bundle is rejected and the registry keeps its previous state.
///
/// ```rust
/// use handlebars::{Handlebars, TemplateBundle};
///
/// let mut hbs = Handlebars::new();
/// let bundle = TemplateBundle::new()
///     .template("page", "<html><body>{{> content}}</body></html>")
///     .partial("content", "Hello, {{name}}!");
///
/// hbs.register_template_bundle(&bundle).unwrap();
///
/// let output = hbs.render("page", &serde_json::json!({"name": "world"})).unwrap();
/// assert_eq!("<html><body>Hello, world!</body></html>", output);
/// ```
#[derive(Clone, Debug, Default)]
pub struct TemplateBundle {
    members: BTreeMap<String, BundleMember>,
}

#[derive(Clone, Debug)]
pub(crate) struct BundleMember {
    pub(crate) source: String,
    pub(crate) is_partial: bool,
}

impl TemplateBundle {
    /// Create an empty bundle.
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a template to the bundle, replacing any existing member with the
    /// same name.
    pub fn template(mut self, name: impl Into<String>, source: impl Into<String>) -> Self {
        self.members.insert(
            name.into(),
            BundleMember {
                source: source.into(),
                is_partial: false,
            },
        );
        self
    }

    /// Add a partial to the bundle, replacing any existing member with the
    /// same name.
    ///
    /// A partial is compiled the same way as a template, except that a
    /// trailing newline at the end of the source is preserved, matching the
    /// semantics of partials included from other templates.
    pub fn partial(mut self, name: impl Into<String>, source: impl Into<String>) -> Self {
        self.members.insert(
            name.into(),
            BundleMember {
                source: source.into(),
                is_partial: true,
            },
        );
        self
    }

    /// Return `true` if the bundle contains a member with the given name.
    pub fn contains(&self, name: &str) -> bool {
        self.members.contains_key(name)
    }

    /// Return the number of members in the bundle.
    pub fn len(&self) -> usize {
        self.members.len()
    }

    /// Return `true` if the bundle has no members.
    pub fn is_empty(&self) -> bool {
        self.members.is_empty()
    }

    /// Iterate over member names in deterministic (alphabetical) order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.members.keys().map(String::as_str)
    }

    pub(crate) fn members(&self) -> &BTreeMap<String, BundleMember> {
        &self.members
    }
}

/// Error returned when a [`TemplateBundle`] is rejected by
/// [`Registry::register_template_bundle`](crate::Registry::register_template_bundle).
///
/// The error reports *all* failed members, not just the first one
/// encountered. Both the compile failures and the unresolved dependency
/// reports are sorted by member name, so the output is stable across runs
/// and does not depend on hash map iteration order.
///
/// When this error is returned, the registry is guaranteed to be untouched:
/// every template that was visible before the call is still visible, and no
/// new member is observable.
#[derive(Debug)]
pub struct TemplateBundleError {
    /// Members that failed to compile, sorted by member name.
    compile_errors: Vec<(String, TemplateError)>,
    /// Members with static partial references that resolve to neither a
    /// bundle member nor an inline partial of the referring template,
    /// sorted by member name.
    unresolved_dependencies: Vec<(String, Vec<String>)>,
}

impl TemplateBundleError {
    pub(crate) fn new(
        compile_errors: Vec<(String, TemplateError)>,
        unresolved_dependencies: Vec<(String, Vec<String>)>,
    ) -> Self {
        TemplateBundleError {
            compile_errors,
            unresolved_dependencies,
        }
    }

    /// Members that failed to compile, with their errors, sorted by member
    /// name.
    pub fn compile_errors(&self) -> &[(String, TemplateError)] {
        &self.compile_errors
    }

    /// Members whose static partial references could not be resolved within
    /// the bundle, together with the missing names, sorted by member name.
    pub fn unresolved_dependencies(&self) -> &[(String, Vec<String>)] {
        &self.unresolved_dependencies
    }

    /// Names of all members that caused the bundle to be rejected, sorted
    /// alphabetically.
    pub fn failed_member_names(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self
            .compile_errors
            .iter()
            .map(|(name, _)| name.as_str())
            .chain(
                self.unresolved_dependencies
                    .iter()
                    .map(|(name, _)| name.as_str()),
            )
            .collect();
        names.sort_unstable();
        names.dedup();
        names
    }
}

impl fmt::Display for TemplateBundleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "template bundle rejected:")?;
        if !self.compile_errors.is_empty() {
            let names: Vec<String> = self
                .compile_errors
                .iter()
                .map(|(name, _)| format!("\"{name}\""))
                .collect();
            write!(
                f,
                " {} member(s) failed to compile: {}",
                self.compile_errors.len(),
                names.join(", ")
            )?;
        }
        if !self.unresolved_dependencies.is_empty() {
            if !self.compile_errors.is_empty() {
                write!(f, ";")?;
            }
            let details: Vec<String> = self
                .unresolved_dependencies
                .iter()
                .map(|(name, missing)| {
                    let missing: Vec<String> = missing.iter().map(|m| format!("\"{m}\"")).collect();
                    format!("\"{name}\" -> [{}]", missing.join(", "))
                })
                .collect();
            write!(
                f,
                " {} member(s) with unresolved dependencies: {}",
                self.unresolved_dependencies.len(),
                details.join(", ")
            )?;
        }
        Ok(())
    }
}

impl Error for TemplateBundleError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.compile_errors
            .first()
            .map(|(_, e)| e as &(dyn Error + 'static))
    }
}

/// Collect static partial references and inline partial definitions of a
/// compiled template.
///
/// Returns `(references, inline_definitions)`:
///
/// * `references` are the names used by `{{> name}}` and `{{#> name}}`
///   elements, excluding the special `@partial-block` name and dynamic
///   references such as `{{> (lookup . "which")}}`, which cannot be checked
///   statically.
/// * `inline_definitions` are the names defined via `{{#*inline "name"}}`
///   within the same template. Such references resolve against the render
///   context at render time, so they are treated as satisfied.
pub(crate) fn collect_partial_dependencies(
    template: &Template,
) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut references = BTreeSet::new();
    let mut inline_definitions = BTreeSet::new();
    walk_elements(&template.elements, &mut references, &mut inline_definitions);
    (references, inline_definitions)
}

fn walk_elements(
    elements: &[TemplateElement],
    references: &mut BTreeSet<String>,
    inline_definitions: &mut BTreeSet<String>,
) {
    for element in elements {
        match element {
            TemplateElement::PartialExpression(dt) | TemplateElement::PartialBlock(dt) => {
                if let Some(name) = dt.name.as_name() {
                    if name != crate::partial::PARTIAL_BLOCK {
                        references.insert(name.to_owned());
                    }
                }
                walk_decorator(dt, references, inline_definitions);
            }
            TemplateElement::DecoratorBlock(dt) | TemplateElement::DecoratorExpression(dt) => {
                if matches!(&dt.name, Parameter::Name(name) if name == "inline") {
                    if let Some(Parameter::Literal(value)) = dt.params.first() {
                        if let Some(name) = value.as_str() {
                            inline_definitions.insert(name.to_owned());
                        }
                    }
                }
                walk_decorator(dt, references, inline_definitions);
            }
            TemplateElement::HelperBlock(ht)
            | TemplateElement::Expression(ht)
            | TemplateElement::HtmlExpression(ht) => {
                walk_helper(ht, references, inline_definitions);
            }
            TemplateElement::RawString(_) | TemplateElement::Comment(_) => {}
        }
    }
}

fn walk_decorator(
    dt: &DecoratorTemplate,
    references: &mut BTreeSet<String>,
    inline_definitions: &mut BTreeSet<String>,
) {
    if let Some(template) = &dt.template {
        walk_elements(&template.elements, references, inline_definitions);
    }
}

fn walk_helper(
    ht: &HelperTemplate,
    references: &mut BTreeSet<String>,
    inline_definitions: &mut BTreeSet<String>,
) {
    if let Some(template) = &ht.template {
        walk_elements(&template.elements, references, inline_definitions);
    }
    if let Some(inverse) = &ht.inverse {
        walk_elements(&inverse.elements, references, inline_definitions);
    }
}
