//! Atomic template package updates: a whole set of templates and partials is
//! applied only when every member compiles and the package is dependency
//! closed. See `docs/template-package-design.md` for the design notes.

use handlebars::{Handlebars, TemplatePackage};
use serde_json::json;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut hbs = Handlebars::new();

    let package = TemplatePackage::from([
        ("page", "<h1>{{> title}}</h1><body>{{> body}}</body>"),
        ("title", "{{heading}}"),
        ("body", "dear {{user}}"),
    ]);
    hbs.update_templates(package)?;

    let rendered = hbs.render("page", &json!({"heading": "Welcome", "user": "Ada"}))?;
    assert_eq!(rendered, "<h1>Welcome</h1><body>dear Ada</body>");
    println!("{rendered}");

    // A broken package (references a partial that does not exist) is rejected
    // and the registry keeps serving the previous version.
    let broken = TemplatePackage::from([("page", "{{> missing}}")]);
    assert!(hbs.update_templates(broken).is_err());
    assert_eq!(
        hbs.render("page", &json!({"heading": "Still here", "user": "Grace"}),)?,
        "<h1>Still here</h1><body>dear Grace</body>"
    );
    println!("rolled back, old version still renders");

    Ok(())
}
