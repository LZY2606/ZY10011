//! Public-behavior tests for atomic `TemplatePackage` updates.
//!
//! These tests observe the registry only through its public API (rendering,
//! `has_template` and the error report); they never inspect its internal
//! template maps.

use handlebars::{Handlebars, TemplateMemberError, TemplatePackage};
use serde_json::json;
use std::fs;
use std::fs::File;
use std::io::Write;
use tempfile::tempdir;

#[test]
fn test_package_members_reference_each_other() {
    let mut hbs = Handlebars::new();
    let package = TemplatePackage::from([
        ("page", "<html>{{> header}}{{> footer}}</html>"),
        ("header", "<head>{{title}}</head>"),
        ("footer", "<foot>{{company}}</foot>"),
    ]);

    hbs.update_templates(package).unwrap();

    assert_eq!(
        hbs.render("page", &json!({"title": "T", "company": "C"}))
            .unwrap(),
        "<html><head>T</head><foot>C</foot></html>"
    );
}

#[test]
fn test_package_uses_existing_registry_members() {
    let mut hbs = Handlebars::new();
    hbs.register_template_string("shared", "shared:{{value}}")
        .unwrap();

    let package = TemplatePackage::from([("page", "page[{{> shared}}]")]);
    hbs.update_templates(package).unwrap();

    assert_eq!(
        hbs.render("page", &json!({"value": 7})).unwrap(),
        "page[shared:7]"
    );
}

#[test]
fn test_compile_failure_rolls_back_everything() {
    let mut hbs = Handlebars::new();
    hbs.register_template_string("old", "old-v1").unwrap();

    let package = TemplatePackage::from([
        ("a", "{{#if ok}}a{{/if}}"),
        ("b", "{{#if ok}}b{{/unknown}}"),
        ("c", "{{#if ok}}c"),
    ]);

    let err = hbs.update_templates(package).unwrap_err();
    let failed: Vec<_> = err.member_names().collect();
    assert_eq!(failed, vec!["b", "c"]);
    assert!(matches!(
        err.error_for("b"),
        Some(TemplateMemberError::Compile(_))
    ));

    // None of the new members became visible.
    assert!(!hbs.has_template("a"));
    assert!(!hbs.has_template("b"));
    assert!(!hbs.has_template("c"));
    assert_eq!(hbs.render("old", &()).unwrap(), "old-v1");
}

#[test]
fn test_missing_dependency_reports_member_and_rolls_back() {
    let mut hbs = Handlebars::new();
    hbs.register_template_string("old", "old-v1").unwrap();

    let package = TemplatePackage::from([("page", "{{> missing_partial}}")]);
    let err = hbs.update_templates(package).unwrap_err();

    assert_eq!(err.member_names().collect::<Vec<_>>(), vec!["page"]);
    match err.error_for("page") {
        Some(TemplateMemberError::MissingDependency { dependency }) => {
            assert_eq!(dependency, "missing_partial");
        }
        other => panic!("unexpected: {other:?}"),
    }

    assert!(!hbs.has_template("page"));
    assert_eq!(hbs.render("old", &()).unwrap(), "old-v1");
}

#[test]
fn test_multiple_failures_are_listed_together() {
    let mut hbs = Handlebars::new();
    hbs.register_template_string("keeper", "keep").unwrap();

    let package = TemplatePackage::from([
        ("bad_syntax", "{{#if x}}"),
        ("dangling", "{{> nowhere}}"),
        ("ok_one", "fine"),
    ]);

    let err = hbs.update_templates(package).unwrap_err();
    let failed: Vec<_> = err.member_names().collect();
    assert_eq!(failed, vec!["bad_syntax", "dangling"]);
    assert!(!hbs.has_template("ok_one"));
    assert!(hbs.has_template("keeper"));

    // Error display lists every member.
    let text = err.to_string();
    assert!(text.contains("bad_syntax"));
    assert!(text.contains("dangling"));
}

#[test]
fn test_cycle_is_rejected() {
    let mut hbs = Handlebars::new();
    let package = TemplatePackage::from([("a", "{{> b}}"), ("b", "{{> a}}"), ("entry", "{{> a}}")]);

    let err = hbs.update_templates(package).unwrap_err();
    let failed: Vec<_> = err.member_names().collect();
    assert_eq!(failed, vec!["a", "b"]);
    for member in ["a", "b"] {
        match err.error_for(member) {
            Some(TemplateMemberError::DependencyCycle { members, path }) => {
                assert_eq!(members, &["a".to_string(), "b".to_string()]);
                assert!(path.first() == Some(&member.to_string()));
                assert!(path.last() == Some(&member.to_string()));
            }
            other => panic!("unexpected for {member}: {other:?}"),
        }
    }
    assert!(!hbs.has_template("a"));
    assert!(!hbs.has_template("b"));
    assert!(!hbs.has_template("entry"));
}

#[test]
fn test_self_reference_is_rejected() {
    let mut hbs = Handlebars::new();
    let err = hbs
        .update_templates(TemplatePackage::from([("loop", "{{> loop}}")]))
        .unwrap_err();
    assert!(err.contains_member("loop"));
    assert!(!hbs.has_template("loop"));
}

#[test]
fn test_replaying_the_same_package_is_idempotent() {
    let mut hbs = Handlebars::new();

    let build = || TemplatePackage::from([("page", "p-{{n}}-{{> p2}}"), ("p2", "p2-{{n}}")]);

    hbs.update_templates(build()).unwrap();
    let first = hbs.render("page", &json!({"n": 1})).unwrap();
    assert_eq!(first, "p-1-p2-1");

    // Re-submit identical content: succeeds and renders the same output.
    hbs.update_templates(build()).unwrap();
    let second = hbs.render("page", &json!({"n": 2})).unwrap();
    assert_eq!(second, "p-2-p2-2");
    assert!(hbs.has_template("page"));
    assert!(hbs.has_template("p2"));
}

#[test]
fn test_package_replaces_existing_members() {
    let mut hbs = Handlebars::new();
    hbs.register_template_string("page", "version-1").unwrap();
    assert_eq!(hbs.render("page", &()).unwrap(), "version-1");

    hbs.update_templates(TemplatePackage::from([("page", "version-2")]))
        .unwrap();
    assert_eq!(hbs.render("page", &()).unwrap(), "version-2");
}

#[test]
fn test_remove_deletes_unused_member_and_source() {
    let mut hbs = Handlebars::new();
    hbs.register_template_string("old", "old-content").unwrap();
    hbs.register_template_string("current", "current").unwrap();

    let package = TemplatePackage::new()
        .register("current", "current-v2")
        .remove("old");
    hbs.update_templates(package).unwrap();

    assert!(!hbs.has_template("old"));
    assert_eq!(hbs.render("current", &()).unwrap(), "current-v2");
}

#[test]
fn test_remove_of_referenced_member_is_rejected() {
    let mut hbs = Handlebars::new();
    hbs.register_template_string("layout", "{{> widget}}")
        .unwrap();
    hbs.register_template_string("widget", "w1").unwrap();

    let err = hbs
        .update_templates(TemplatePackage::new().remove("widget"))
        .unwrap_err();
    assert!(err.contains_member("widget"));
    match err.error_for("widget") {
        Some(TemplateMemberError::StillReferenced { referenced_by }) => {
            assert_eq!(referenced_by, &["layout".to_string()]);
        }
        other => panic!("unexpected: {other:?}"),
    }

    assert!(hbs.has_template("widget"));
    assert_eq!(hbs.render("layout", &()).unwrap(), "w1");
}

#[test]
fn test_insert_for_same_name_cancels_removal() {
    let mut hbs = Handlebars::new();
    hbs.register_template_string("t", "v1").unwrap();

    let mut package = TemplatePackage::new();
    package.unregister("t");
    package.add("t", "v2");
    hbs.update_templates(package).unwrap();

    assert_eq!(hbs.render("t", &()).unwrap(), "v2");
}

#[test]
fn test_soft_partial_block_needs_no_dependency() {
    let mut hbs = Handlebars::new();
    // {{#> missing}} has a fallback body and renders it when absent.
    hbs.update_templates(TemplatePackage::from([(
        "page",
        "[{{#> absent}}fallback{{/absent}}]",
    )]))
    .unwrap();
    assert_eq!(hbs.render("page", &()).unwrap(), "[fallback]");
}

#[test]
fn test_inline_partial_shadows_missing_registry_member() {
    let mut hbs = Handlebars::new();
    let package = TemplatePackage::from([(
        "page",
        "{{#*inline \"local\"}}local-body{{/inline}}{{> local}}",
    )]);
    hbs.update_templates(package).unwrap();
    assert_eq!(hbs.render("page", &()).unwrap(), "local-body");
}

#[test]
fn test_dev_mode_removed_member_is_not_reloaded_from_file() {
    let dir = tempdir().unwrap();
    let file_path = dir.path().join("t.hbs");
    {
        let mut file = File::create(&file_path).unwrap();
        writeln!(file, "from-file-{{{{name}}}}").unwrap();
    }

    let mut hbs = Handlebars::new();
    hbs.set_dev_mode(true);
    hbs.register_template_file("t", &file_path).unwrap();
    assert_eq!(
        hbs.render("t", &json!({"name": "x"})).unwrap().trim(),
        "from-file-x"
    );

    hbs.update_templates(
        TemplatePackage::new()
            .register("other", "other")
            .remove("t"),
    )
    .unwrap();

    assert!(!hbs.has_template("t"));
    assert!(
        hbs.render("t", &json!({"name": "x"}))
            .is_err_and(|e| e.to_string().contains("Template not found t"))
    );
    assert_eq!(hbs.render("other", &()).unwrap(), "other");

    dir.close().unwrap();
}

#[test]
fn test_dev_mode_package_member_shadows_file_source() {
    let dir = tempdir().unwrap();
    let file_path = dir.path().join("t.hbs");
    {
        let mut file = File::create(&file_path).unwrap();
        writeln!(file, "from-file").unwrap();
    }

    let mut hbs = Handlebars::new();
    hbs.set_dev_mode(true);
    hbs.register_template_file("t", &file_path).unwrap();
    assert_eq!(hbs.render("t", &()).unwrap().trim(), "from-file");

    // Change the file on disk; without the package update dev mode would
    // reload it. The packaged content wins and the source is detached.
    fs::write(&file_path, "CHANGED-ON-DISK").unwrap();
    hbs.update_templates(TemplatePackage::from([("t", "packaged")]))
        .unwrap();
    assert_eq!(hbs.render("t", &()).unwrap(), "packaged");

    dir.close().unwrap();
}

#[test]
fn test_package_update_keeps_registry_settings() {
    let mut hbs = Handlebars::new();
    hbs.set_strict_mode(true);
    hbs.register_escape_fn(handlebars::no_escape);

    hbs.update_templates(TemplatePackage::from([("page", "{{content}}")]))
        .unwrap();

    assert!(hbs.strict_mode());
    // Custom no-escape fn is still active: raw markup passes through.
    assert_eq!(
        hbs.render("page", &json!({"content": "<b>&"})).unwrap(),
        "<b>&"
    );
    // Strict mode still active: missing variable fails.
    assert!(hbs.render("page", &json!({})).is_err());
}

#[test]
fn test_empty_package_is_a_noop() {
    let mut hbs = Handlebars::new();
    hbs.register_template_string("old", "v1").unwrap();
    hbs.update_templates(TemplatePackage::new()).unwrap();
    assert_eq!(hbs.render("old", &()).unwrap(), "v1");
}

#[test]
fn test_partial_registered_explicitly_renders() {
    let mut hbs = Handlebars::new();
    let mut package = TemplatePackage::new().register_partial("p", "partial-{{value}}");
    package.add("page", "main:{{> p}}");
    hbs.update_templates(package).unwrap();
    assert_eq!(
        hbs.render("page", &json!({"value": 9})).unwrap(),
        "main:partial-9"
    );
}
