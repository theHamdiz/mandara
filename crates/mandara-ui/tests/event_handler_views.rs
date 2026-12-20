//! `Window::current_view` only answers while a view renders: called from a
//! click, key or timer callback it unwraps an empty stack and the whole shell
//! panics (#423). Views capture their id while they render and hand it to
//! their callbacks instead. This walks every first-party source file and
//! fails on a `current_view()` inside a closure, except a canvas' prepaint
//! and paint callbacks and a returned renderer (`impl Fn(…) -> AnyElement`),
//! which GPUI runs while the view draws. Macro arguments are walked too, and
//! a macro the walker can't read fails the scan rather than hiding a call.

use std::path::{Path, PathBuf};

use syn::punctuated::Punctuated;
use syn::visit::{self, Visit};

/// Free functions (not methods) whose closure arguments run while the view
/// is still drawing. Method callees are recorded with a leading `.`, so a
/// `.canvas(…)` method never matches.
const DRAW_TIME: &[&str] = &["canvas"];

/// Stands for "the renderer this function returns" in the closure stack; no
/// Rust callee can be spelled like this.
const RENDERER: &str = "<returned renderer>";

/// Files worth parsing: any mention, however the call is spelled.
fn mentions_current_view(source: &str) -> bool {
    source.contains("current_view")
}

/// Whether a function returns a renderer: `impl Fn(…) -> AnyElement`.
fn returns_renderer(output: &syn::ReturnType) -> bool {
    let syn::ReturnType::Type(_, ty) = output else { return false };
    let syn::Type::ImplTrait(ty) = &**ty else { return false };
    ty.bounds.iter().any(|bound| {
        let syn::TypeParamBound::Trait(bound) = bound else { return false };
        bound.path.segments.last().is_some_and(|segment| match &segment.arguments {
            syn::PathArguments::Parenthesized(args) if segment.ident == "Fn" => matches!(&args.output,
                syn::ReturnType::Type(_, out) if matches!(&**out, syn::Type::Path(out) if out.path.segments.last().is_some_and(|last| last.ident == "AnyElement"))),
            _ => false,
        })
    })
}

/// Collect Rust sources recursively.
fn rust_sources(dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_sources(&path, files);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            files.push(path);
        }
    }
}

/// Tracks the call each enclosing closure was passed to (`None` when the
/// closure was bound or returned rather than passed straight to a call).
#[derive(Default)]
struct Finder {
    item: String,
    closures: Vec<Option<String>>,
    found: Vec<String>,
}

impl Finder {
    /// Walks a function body; a renderer it returns counts as draw time.
    fn body(&mut self, name: &syn::Ident, output: &syn::ReturnType, block: &syn::Block) {
        let outer = std::mem::replace(&mut self.item, name.to_string());
        let renderer = returns_renderer(output);
        for (index, stmt) in block.stmts.iter().enumerate() {
            match stmt {
                syn::Stmt::Expr(syn::Expr::Closure(closure), None) if renderer && index + 1 == block.stmts.len() => {
                    self.closures.push(Some(RENDERER.to_owned()));
                    self.visit_expr(&closure.body);
                    self.closures.pop();
                }
                stmt => self.visit_stmt(stmt),
            }
        }
        self.item = outer;
    }

    /// Records a `current_view()` reached inside a callback.
    fn called(&mut self) {
        if let Some(callee) = self.closures.last()
            && !callee.as_deref().is_some_and(|callee| callee == RENDERER || DRAW_TIME.contains(&callee))
        {
            let within = callee.as_deref().map_or_else(|| "a closure kept for later".to_owned(), |callee| format!("a callback passed to {callee}"));
            self.found.push(format!("{} (in {within})", self.item));
        }
    }

    fn args<'a>(&mut self, callee: Option<String>, args: impl Iterator<Item = &'a syn::Expr>) {
        for arg in args {
            if let syn::Expr::Closure(closure) = arg {
                self.closures.push(callee.clone());
                self.visit_expr(&closure.body);
                self.closures.pop();
            } else {
                self.visit_expr(arg);
            }
        }
    }
}

impl<'ast> Visit<'ast> for Finder {
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        self.body(&item.sig.ident, &item.sig.output, &item.block);
    }

    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        self.body(&item.sig.ident, &item.sig.output, &item.block);
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        self.visit_expr(&call.func);
        let callee = match &*call.func {
            syn::Expr::Path(path) => path.path.segments.last().map(|segment| segment.ident.to_string()),
            _ => None,
        };
        if callee.as_deref() == Some("current_view") {
            self.called();
        }
        self.args(callee, call.args.iter());
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if call.method == "current_view" {
            self.called();
        }
        self.visit_expr(&call.receiver);
        self.args(Some(format!(".{}", call.method)), call.args.iter());
    }

    /// The default visitor skips macro tokens: parse them as comma-separated
    /// expressions (`vec![…]`, `format!(…)`, `assert!(…)`) and walk those.
    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        if !mentions_current_view(&mac.tokens.to_string()) {
            return;
        }
        match mac.parse_body_with(Punctuated::<syn::Expr, syn::Token![,]>::parse_terminated) {
            Ok(exprs) => exprs.iter().for_each(|expr| Visit::visit_expr(self, expr)),
            Err(_) => {
                let name = mac.path.segments.last().map_or_else(String::new, |segment| segment.ident.to_string());
                self.found.push(format!("{} (in the {name}! macro, which the scan cannot read)", self.item));
            }
        }
    }

    fn visit_expr_closure(&mut self, closure: &'ast syn::ExprClosure) {
        self.closures.push(None);
        visit::visit_expr_closure(self, closure);
        self.closures.pop();
    }
}

#[test]
fn callbacks_never_ask_for_the_current_view() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    for entry in std::fs::read_dir(root.join("crates")).unwrap() {
        let src = entry.unwrap().path().join("src");
        if src.is_dir() {
            rust_sources(&src, &mut files);
        }
    }
    let mut found = Vec::new();
    let mut scanned = 0;
    for file in &files {
        let source = std::fs::read_to_string(file).unwrap();
        if !mentions_current_view(&source) {
            continue;
        }
        scanned += 1;
        let parsed = syn::parse_file(&source).unwrap_or_else(|error| panic!("{}: {error}", file.display()));
        let mut finder = Finder::default();
        finder.visit_file(&parsed);
        let path = file.strip_prefix(&root).unwrap().display();
        found.extend(finder.found.into_iter().map(|at| format!("{path}: {at}")));
    }
    assert!(scanned > 0, "no source calls current_view(): the scan is looking in the wrong place");
    assert!(
        found.is_empty(),
        "capture `window.current_view()` while the view renders and pass the id to the callback:\n{}",
        found.join("\n")
    );
}

/// The walker itself: a click handler is caught, render-time and canvas
/// paint calls are not.
#[test]
fn the_walker_tells_callbacks_from_render_time() {
    let source = r#"
        fn panel(window: &mut Window, cx: &mut App) -> AnyElement {
            let view = window.current_view();
            let rows = items.iter().map(|item| row(item, view));
            canvas(|b, window, _| (), move |b, _, window, _| seen.set(window.current_view()));
            pill_button("forget", move |window, cx| cx.notify(window.current_view()));
            div().on_click(move |_, window, cx| cx.notify(window.current_view()));
            row.render(move |_, window, cx| cx.notify(window.current_view()));
            menu.canvas(move |window, cx| cx.notify(window.current_view()));
            let handlers = vec![pill_button("x", move |window, cx| cx.notify(window.current_view()))];
            let label = format!("{:?}", window.current_view());
            odd!(window.current_view(); move |window, cx| ());
            pill_button("y", move |window, cx| cx.notify(Window::current_view(window)));
        }
        fn renderer() -> impl Fn(&MandaraPalette, &mut Window, &mut App) -> AnyElement {
            move |palette, window, cx| row(window.current_view())
        }
        fn later(window: &mut Window) {
            let callback = move |window: &mut Window, cx: &mut App| cx.notify(window.current_view());
        }
    "#;
    let mut finder = Finder::default();
    finder.visit_file(&syn::parse_file(source).unwrap());
    assert_eq!(finder.found, [
        "panel (in a callback passed to pill_button)",
        "panel (in a callback passed to .on_click)",
        "panel (in a callback passed to .render)",
        "panel (in a callback passed to .canvas)",
        "panel (in a callback passed to pill_button)",
        "panel (in the odd! macro, which the scan cannot read)",
        "panel (in a callback passed to pill_button)",
        "later (in a closure kept for later)",
    ]);
}

/// Any spelling of the call gets the file parsed, not just `current_view()`.
#[test]
fn files_are_picked_by_any_mention() {
    assert!(mentions_current_view("div().on_click(move |_, window, cx| cx.notify(window.current_view(/* view */)))"));
    assert!(mentions_current_view("let view = Window::current_view (window);"));
    assert!(!mentions_current_view("cx.notify(view)"));
}
