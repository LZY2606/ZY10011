extern crate handlebars;
#[macro_use]
extern crate serde_json;

use handlebars::{Handlebars, TemplateBundle};

fn page_bundle() -> TemplateBundle {
    TemplateBundle::new()
        .template("page", "<html>{{> header}}|{{> footer}}</html>")
        .partial("header", "Hello {{name}}")
        .partial("footer", "(c) ACME")
}

#[test]
fn test_bundle_mutual_reference_render() {
    let mut hbs = Handlebars::new();
    hbs.register_template_bundle(&page_bundle()).unwrap();

    assert_eq!(
        "<html>Hello world|(c) ACME</html>",
        hbs.render("page", &json!({"name": "world"})).unwrap()
    );
    // partials are reachable as templates, too
    assert_eq!(
        "Hello you",
        hbs.render("header", &json!({"name": "you"})).unwrap()
    );
}

#[test]
fn test_bundle_partial_block_reference() {
    let mut hbs = Handlebars::new();
    let bundle = TemplateBundle::new()
        .template("page", "{{#> layout}}inner {{value}}{{/layout}}")
        .partial("layout", "[{{> @partial-block}}]");
    hbs.register_template_bundle(&bundle).unwrap();

    assert_eq!(
        "[inner 42]",
        hbs.render("page", &json!({"value": 42})).unwrap()
    );
}

#[test]
fn test_bundle_inline_partial_is_self_contained() {
    let mut hbs = Handlebars::new();
    let bundle = TemplateBundle::new().template(
        "page",
        "{{#*inline \"item\"}}<li>{{this}}</li>{{/inline}}{{#each items}}{{> item}}{{/each}}",
    );
    hbs.register_template_bundle(&bundle).unwrap();

    assert_eq!(
        "<li>a</li><li>b</li>",
        hbs.render("page", &json!({"items": ["a", "b"]})).unwrap()
    );
}

#[test]
fn test_bundle_compile_failure_rolls_back() {
    let mut hbs = Handlebars::new();
    hbs.register_template_bundle(&page_bundle()).unwrap();
    let before = hbs.render("page", &json!({"name": "world"})).unwrap();

    let broken = TemplateBundle::new()
        .template("page", "new: {{> header}}")
        .partial("header", "New {{name}}")
        .template("bad", "{{#if}}unclosed");
    let err = hbs.register_template_bundle(&broken).unwrap_err();

    // the failed member is reported by name
    assert_eq!(vec!["bad"], err.failed_member_names());
    assert_eq!(1, err.compile_errors().len());
    assert_eq!("bad", err.compile_errors()[0].0);
    assert!(err.to_string().contains("\"bad\""));

    // previous version is still fully visible, new members are not
    assert_eq!(
        before,
        hbs.render("page", &json!({"name": "world"})).unwrap()
    );
    assert!(hbs.has_template("footer"));
    assert!(!hbs.has_template("bad"));
}

#[test]
fn test_bundle_error_lists_all_failed_members_in_stable_order() {
    let mut hbs = Handlebars::new();
    let broken = TemplateBundle::new()
        // deliberately inserted out of alphabetical order
        .template("zeta", "{{#each}}")
        .template("alpha", "{{> missing-one}}")
        .template("mid", "{{#if}}")
        .template("beta", "{{> missing-two}}");
    let err = hbs.register_template_bundle(&broken).unwrap_err();

    assert_eq!(
        vec!["alpha", "beta", "mid", "zeta"],
        err.failed_member_names()
    );

    let compile_failed: Vec<&str> = err
        .compile_errors()
        .iter()
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(vec!["mid", "zeta"], compile_failed);

    let unresolved = err.unresolved_dependencies();
    assert_eq!(2, unresolved.len());
    assert_eq!("alpha", unresolved[0].0);
    assert_eq!(vec!["missing-one".to_string()], unresolved[0].1);
    assert_eq!("beta", unresolved[1].0);
    assert_eq!(vec!["missing-two".to_string()], unresolved[1].1);

    // display output is deterministic and mentions every failed member
    let text = err.to_string();
    for name in ["alpha", "beta", "mid", "zeta", "missing-one", "missing-two"] {
        assert!(text.contains(name), "expected {name} in: {text}");
    }
    assert_eq!(text, err.to_string());

    // nothing was committed
    assert!(!hbs.has_template("alpha"));
    assert!(!hbs.has_template("mid"));
}

#[test]
fn test_bundle_unclosed_dependency_rejected_without_side_effects() {
    let mut hbs = Handlebars::new();
    hbs.register_template_bundle(&page_bundle()).unwrap();

    let dangling = TemplateBundle::new().template("page", "{{> nowhere}}");
    let err = hbs.register_template_bundle(&dangling).unwrap_err();
    assert_eq!(vec!["page"], err.failed_member_names());
    assert_eq!(
        vec![vec!["nowhere".to_string()]],
        err.unresolved_dependencies()
            .iter()
            .map(|(_, missing)| missing.clone())
            .collect::<Vec<_>>()
    );

    // old bundle untouched
    assert_eq!(
        "<html>Hello world|(c) ACME</html>",
        hbs.render("page", &json!({"name": "world"})).unwrap()
    );
    assert!(hbs.has_template("header"));
}

#[test]
fn test_bundle_member_removal() {
    let mut hbs = Handlebars::new();
    hbs.register_template_bundle(&page_bundle()).unwrap();
    assert!(hbs.has_template("footer"));

    let v2 = TemplateBundle::new()
        .template("page", "<html>{{> header}}</html>")
        .partial("header", "Hi {{name}}");
    hbs.register_template_bundle(&v2).unwrap();

    assert_eq!(
        "<html>Hi world</html>",
        hbs.render("page", &json!({"name": "world"})).unwrap()
    );
    // removed member is gone from the public surface
    assert!(!hbs.has_template("footer"));
    let err = hbs.render("footer", &json!({})).unwrap_err();
    assert!(err.to_string().contains("footer"));
}

#[test]
fn test_bundle_replaces_templates_registered_one_by_one() {
    let mut hbs = Handlebars::new();
    hbs.register_template_string("loose", "loose {{v}}")
        .unwrap();

    hbs.register_template_bundle(&page_bundle()).unwrap();

    assert!(!hbs.has_template("loose"));
    assert_eq!(
        "<html>Hello w|(c) ACME</html>",
        hbs.render("page", &json!({"name": "w"})).unwrap()
    );
}

#[test]
fn test_bundle_replay_is_idempotent() {
    let mut hbs = Handlebars::new();
    hbs.register_template_bundle(&page_bundle()).unwrap();
    let first = hbs.render("page", &json!({"name": "world"})).unwrap();

    // replay the exact same content
    hbs.register_template_bundle(&page_bundle()).unwrap();
    assert_eq!(
        first,
        hbs.render("page", &json!({"name": "world"})).unwrap()
    );
    assert!(hbs.has_template("header"));
    assert!(hbs.has_template("footer"));

    // switch away and replay the first version again
    let v2 = TemplateBundle::new()
        .template("page", "v2 {{> header}}")
        .partial("header", "H {{name}}");
    hbs.register_template_bundle(&v2).unwrap();
    hbs.register_template_bundle(&page_bundle()).unwrap();
    assert_eq!(
        first,
        hbs.render("page", &json!({"name": "world"})).unwrap()
    );
}

#[test]
fn test_bundle_keeps_helpers_and_escape_fn() {
    let mut hbs = Handlebars::new();
    hbs.register_helper(
        "shout",
        Box::new(
            |h: &handlebars::Helper,
             _: &Handlebars,
             _: &handlebars::Context,
             _: &mut handlebars::RenderContext,
             out: &mut dyn handlebars::Output|
             -> handlebars::HelperResult {
                let value = h.param(0).unwrap().value().as_str().unwrap().to_uppercase();
                out.write(&value)?;
                Ok(())
            },
        ),
    );

    let bundle = TemplateBundle::new().template("page", "{{shout name}} {{markup}}");
    hbs.register_template_bundle(&bundle).unwrap();

    // helper registered before the commit still works, html escaping intact
    assert_eq!(
        "WORLD &lt;b&gt;",
        hbs.render("page", &json!({"name": "world", "markup": "<b>"}))
            .unwrap()
    );
}

#[test]
fn test_bundle_dev_mode_stale_file_source_purged() {
    let dir = tempfile::tempdir().unwrap();
    let file_path = dir.path().join("page.hbs");
    std::fs::write(&file_path, "from file v1").unwrap();

    let mut hbs = Handlebars::new();
    hbs.set_dev_mode(true);
    hbs.register_template_file("page", &file_path).unwrap();
    assert_eq!("from file v1", hbs.render("page", &json!({})).unwrap());

    // dev mode reloads the template from its file source
    std::fs::write(&file_path, "from file v2").unwrap();
    assert_eq!("from file v2", hbs.render("page", &json!({})).unwrap());

    // a bundle that does not contain "page" removes it together with its
    // file source: the file on disk must not resurrect the deleted member
    hbs.register_template_bundle(&TemplateBundle::new().template("other", "other {{v}}"))
        .unwrap();
    assert!(!hbs.has_template("page"));
    assert!(hbs.render("page", &json!({})).is_err());
    std::fs::write(&file_path, "from file v3").unwrap();
    assert!(hbs.render("page", &json!({})).is_err());

    // a bundle member with the same name as a file-backed template wins
    // over the stale source and is not reloaded from disk afterwards
    hbs.register_template_bundle(&TemplateBundle::new().template("page", "from bundle {{v}}"))
        .unwrap();
    assert_eq!(
        "from bundle 1",
        hbs.render("page", &json!({"v": 1})).unwrap()
    );
    std::fs::write(&file_path, "from file v4").unwrap();
    assert_eq!(
        "from bundle 2",
        hbs.render("page", &json!({"v": 2})).unwrap()
    );
}

#[test]
fn test_bundle_commit_in_dev_mode_renders_from_memory() {
    let mut hbs = Handlebars::new();
    hbs.set_dev_mode(true);
    hbs.register_template_bundle(&page_bundle()).unwrap();

    assert_eq!(
        "<html>Hello d|(c) ACME</html>",
        hbs.render("page", &json!({"name": "d"})).unwrap()
    );
}
