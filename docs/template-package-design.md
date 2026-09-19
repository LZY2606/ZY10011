# Template package updates

`Registry::update_templates` applies a `TemplatePackage` — a set of named
templates and partials, plus optional deletions — as one version switch.

## Commit point

`update_templates` runs in two phases:

1. **Prepare (no visible mutation).** Every package member is compiled into a
   local map with the registry's current `prevent_indent` setting. Then the
   committed state is *simulated*:
   - the visible template set is the current `templates` map minus the removed
     names plus the freshly compiled members;
   - hard partial references (`{{> name}}`) are collected by walking the
     compiled AST. Inline partials (`{{#*inline}}`) and soft block references
     (`{{#> name}}…{{/name}}`, which render their block body when the partial
     is absent) are excluded;
   - every hard reference must resolve inside the simulated set;
   - the reference graph is checked for strongly connected components
     (Tarjan) that contain a package member, i.e. cycles the update would
     introduce. Cross-template cycles currently abort rendering with a stack
     overflow, so they are rejected up front.
2. **Commit (single swap).** Only when the prepare phase produced zero errors
   are the existing entries removed and the new compiled templates inserted,
   and the dev mode `template_sources` adjusted (see below).

Because all validation happens on local data and mutation happens only at the
end, a rejected package changes nothing the registry can observe: renders
still see the previous version. There is no window where some members are new
and others are old.

## Error aggregation

Compile errors, missing dependencies, cycles and unsafe deletions are all
collected into one `TemplatePackageError`, keyed by member name and presented
in sorted order, instead of returning the first failure encountered.

## Idempotency

Re-applying an unchanged package recompiles the same sources and installs
identical templates, so repeated calls leave rendering equivalent. Deleting
and re-adding the same name within one package results in the addition
winning.

## Dev mode sources

In dev mode a template registered from a file is reloaded from disk on every
visit. Committing a package therefore also:

- removes the file source for every deleted name (a deleted member cannot be
  silently reloaded from its old path);
- removes the file source for every replaced name (packaged content is the
  new source of truth and later disk edits do not resurrect the file
  binding).

## Concurrency

No async runtime and no new global lock are introduced. `Registry` mutation
requires `&mut self`, while rendering borrows `&self`: Rust's borrow checker
already guarantees a render can never observe a registry mid-update.
