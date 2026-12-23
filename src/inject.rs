//! Injections into functions: at their edges (`head`, `tail`, `replace`) and at landmarks inside
//! them (calls, field reads and writes, literals).

use anyhow::{Result, bail};
use quote::ToTokens;
use syn::visit::{self, Visit};
use syn::{AttrStyle, BinOp, Expr, UnOp};

use crate::config::{At, Injection};
use crate::edit::{Edit, LineIndex};

/// One injection, ready to weave.
pub struct Hook<'a> {
    pub inj: &'a Injection,
    /// Full path of the mod's hook function, as seen from the target file.
    pub path: String,
    /// Path of the generated helpers module (`crate::mods`), as seen from the target file.
    pub helpers: String,
    pub rank: usize,
    pub owner: String,
}

pub struct FnRef<'a> {
    pub sig: &'a syn::Signature,
    pub block: &'a syn::Block,
    attrs: &'a [syn::Attribute],
}

/// Finds `function`, `Type::method` (the inherent method, or the only trait method of that name),
/// `<Type as Trait>::method`, or `Trait::method` (a trait's default body, which every type that doesn't
/// override it runs), at the top level of the file or in inline modules.
pub fn find_fn<'a>(ast: &'a syn::File, target: &str) -> Result<FnRef<'a>> {
    let (ty, tr, name) = if let Some(rest) = target.strip_prefix('<') {
        let Some((inner, method)) = rest.split_once(">::") else { bail!("can't read target `{target}`") };
        let Some((ty, tr)) = inner.split_once(" as ") else { bail!("can't read target `{target}`") };
        (Some(ty.trim()), Some(tr.trim()), method)
    } else {
        match target.rsplit_once("::") {
            Some((ty, method)) => (Some(ty), None, method),
            None => (None, None, target),
        }
    };
    let mut inherent = Vec::new();
    let mut traits: Vec<(String, FnRef)> = Vec::new();
    let mut bodiless = false;
    collect_fns(&ast.items, ty, name, &mut inherent, &mut traits, &mut bodiless);
    if bodiless && inherent.is_empty() {
        bail!("`{target}` is a trait method without a default body: hook the types' own methods (`<Type as Trait>::{name}`)");
    }
    let not_found = || anyhow::anyhow!("`{target}` not found (the server may have renamed or moved it)");
    let Some(ty) = ty else {
        return match inherent.len() {
            0 => Err(not_found()),
            1 => Ok(inherent.remove(0)),
            n => bail!("`{target}` is ambiguous ({n} matches)"),
        };
    };
    // Like Rust itself: `Type::method` means the inherent method when there is one.
    if tr.is_none() {
        match inherent.len() {
            0 => {}
            1 => return Ok(inherent.remove(0)),
            n => bail!("`{target}` is ambiguous ({n} matches)"),
        }
    }
    let mut matching: Vec<_> = traits.into_iter().filter(|(t, _)| tr.is_none_or(|tr| t == tr)).collect();
    match matching.len() {
        0 => Err(not_found()),
        1 => Ok(matching.remove(0).1),
        _ => {
            let options: Vec<_> = matching.iter().map(|(t, _)| format!("`<{ty} as {t}>::{name}`")).collect();
            bail!("`{target}` is ambiguous; pick one of {}", options.join(", "))
        }
    }
}

fn collect_fns<'a>(
    items: &'a [syn::Item],
    ty: Option<&str>,
    name: &str,
    inherent: &mut Vec<FnRef<'a>>,
    traits: &mut Vec<(String, FnRef<'a>)>,
    bodiless: &mut bool,
) {
    for item in items {
        match item {
            syn::Item::Fn(f) if ty.is_none() && f.sig.ident == name => {
                inherent.push(FnRef { sig: &f.sig, block: &f.block, attrs: &f.attrs });
            }
            syn::Item::Impl(imp) if ty.is_some() => {
                let syn::Type::Path(tp) = &*imp.self_ty else { continue };
                if tp.path.segments.last().is_none_or(|s| s.ident != ty.unwrap()) {
                    continue;
                }
                for it in &imp.items {
                    let syn::ImplItem::Fn(f) = it else { continue };
                    if f.sig.ident != name {
                        continue;
                    }
                    let found = FnRef { sig: &f.sig, block: &f.block, attrs: &f.attrs };
                    match &imp.trait_ {
                        None => inherent.push(found),
                        Some((_, path, _)) => {
                            let t = path.segments.last().map(|s| s.ident.to_string()).unwrap_or_default();
                            traits.push((t, found));
                        }
                    }
                }
            }
            // `Trait::method`: the default body counts as the method itself (there is no inherent one to prefer).
            syn::Item::Trait(t) if ty.is_some_and(|ty| t.ident == ty) => {
                for it in &t.items {
                    let syn::TraitItem::Fn(f) = it else { continue };
                    if f.sig.ident != name {
                        continue;
                    }
                    match &f.default {
                        Some(block) => inherent.push(FnRef { sig: &f.sig, block, attrs: &f.attrs }),
                        None => *bodiless = true,
                    }
                }
            }
            syn::Item::Mod(m) => {
                if let Some((_, items)) = &m.content {
                    collect_fns(items, ty, name, inherent, traits, bodiless);
                }
            }
            _ => {}
        }
    }
}

/// The edits for one injection into one function.
pub fn edits(text: &str, ast: &syn::File, h: &Hook) -> Result<Vec<Edit>> {
    let f = find_fn(ast, &h.inj.target)?;
    match (f.sig.constness.is_some(), h.inj.is_const) {
        (true, false) => bail!(
            "`{}` is a `const fn`, which can only call a hook that is one too (make the hook a `const fn` and add `const = true`)",
            h.inj.target
        ),
        (false, true) => bail!("`const = true` needs a target that is a `const fn`, and `{}` isn't", h.inj.target),
        (true, true) if matches!(h.inj.at, At::Tail | At::Wrap) => {
            bail!("`{}` needs a closure, which a `const fn` like `{}` can't call", h.inj.at.name(), h.inj.target)
        }
        _ => {}
    }
    if h.inj.is_async {
        if !matches!(h.inj.at, At::Head | At::Before) {
            bail!("`async = true` is for `head` and `before` hooks (`{}` gets its result awaited already, or has none)", h.inj.at.name());
        }
        if f.sig.asyncness.is_none() {
            bail!("`async = true` needs an async target, and `{}` isn't async", h.inj.target);
        }
    }
    if h.inj.fn_args_mut && !h.inj.fn_args {
        bail!("`fn_args_mut` goes with `fn_args = true`");
    }
    if (h.inj.fn_args || h.inj.call_args) && !matches!(h.inj.at, At::Before | At::After) {
        bail!("`fn_args` and `call_args` are for `before` and `after` hooks");
    }
    let lines = LineIndex::new(text);
    // `self`, `mut self` and `self: Box<Self>` are by value; `&self`, `&mut self` and a typed reference such as
    // `self: &Arc<Self>` are not.
    let by_value_self = f.sig.receiver().is_some_and(|r| r.reference.is_none() && !matches!(*r.ty, syn::Type::Reference(_)));
    let has_self = f.sig.receiver().is_some();
    match h.inj.at {
        At::Head | At::Replace => edge_edits(&lines, &f, h, by_value_self),
        At::Tail => {
            if by_value_self {
                bail!("`tail` on a method taking `self` by value isn't supported (it's used up by then)");
            }
            Ok(tail_edits(&lines, &f, h, has_self))
        }
        _ => {
            if by_value_self && matches!(h.inj.at, At::Before | At::After) {
                bail!("`{}` on a method taking `self` by value isn't supported", h.inj.at.name());
            }
            landmark_edits(text, &lines, &f, h, has_self)
        }
    }
}

/// Where statements can go at the start of the body: after `{` and any inner attributes.
fn body_start(lines: &LineIndex, f: &FnRef) -> usize {
    let open = lines.offset(f.block.brace_token.span.open().start()) + 1;
    f.attrs
        .iter()
        .filter(|a| matches!(a.style, AttrStyle::Inner(_)))
        .map(|a| lines.range(a).1)
        .filter(|&end| end > open)
        .max()
        .unwrap_or(open)
}

fn edge_edits(lines: &LineIndex, f: &FnRef, h: &Hook, by_value_self: bool) -> Result<Vec<Edit>> {
    let at = h.inj.at;
    let mut edits = Vec::new();
    let mut args = Vec::new();
    for input in &f.sig.inputs {
        match input {
            syn::FnArg::Receiver(_) => {
                if by_value_self && at == At::Head {
                    bail!("`head` on a method taking `self` by value isn't supported yet");
                }
                args.push("self".to_string());
            }
            syn::FnArg::Typed(pt) => {
                let syn::Pat::Ident(pi) = &*pt.pat else {
                    bail!("only plain parameter names are supported, found a pattern");
                };
                let name = pi.ident.to_string();
                if at == At::Head {
                    if pi.mutability.is_none() && pi.by_ref.is_none() {
                        edits.push(Edit::open(lines.offset(pi.ident.span().start()), "mut ", h.rank, &h.owner));
                    }
                    args.push(format!("&mut {name}"));
                } else {
                    args.push(name);
                }
            }
        }
    }
    let call = format!("{}({}){}", h.path, args.join(", "), if h.inj.is_async { ".await" } else { "" });
    if at == At::Head {
        let text = format!(" if let Some(__weld_ret) = {call} {{ return __weld_ret; }}");
        edits.push(Edit::open(body_start(lines, f), text, h.rank, &h.owner));
    } else {
        let (open, close) = lines.range(f.block);
        let awaited = if f.sig.asyncness.is_some() { ".await" } else { "" };
        edits.push(Edit::replace(open, close, format!("{{ {call}{awaited} }}"), h.rank, &h.owner));
    }
    Ok(edits)
}

/// The function's return type, for a turbofish (`_` where it can't be named).
fn return_type(sig: &syn::Signature) -> String {
    match &sig.output {
        syn::ReturnType::Default => "()".into(),
        syn::ReturnType::Type(_, ty) => {
            let text = ty.to_token_stream().to_string();
            if text.split_whitespace().any(|t| t == "impl") { "_".into() } else { text }
        }
    }
}

/// The `tail` helpers, defined inside the function when the generated ones can't be reached.
const LOCAL_HELPERS: &str = " #[allow(dead_code)] #[inline(always)] \
    fn __weld_sync<R, F: FnOnce() -> R>(f: F) -> F { f } \
    #[allow(dead_code)] #[inline(always)] \
    fn __weld_async<R, F: ::core::future::Future<Output = R>>(f: F) -> F { f }";

/// Runs the body in a closure (or async block), so every `return` and `?` lands in one place,
/// then hands the hook `&mut` to the result.
fn tail_edits(lines: &LineIndex, f: &FnRef, h: &Hook, has_self: bool) -> Vec<Edit> {
    let ret = return_type(f.sig);
    let start = body_start(lines, f);
    let close = lines.offset(f.block.brace_token.span.close().start());
    // Files outside the core crate may sit in crates below it, which can't reach `crate::mods`:
    // there the helper is defined right here instead (it only pins the body's type).
    let (local, prefix) = if h.helpers.is_empty() {
        (LOCAL_HELPERS, String::new())
    } else {
        ("", format!("{}::", h.helpers))
    };
    let (open, end) = if f.sig.asyncness.is_some() {
        (format!("{local} let mut __weld_r = {prefix}__weld_async::<{ret}, _>(async {{"), "}).await;")
    } else {
        (format!("{local} let mut __weld_r = {prefix}__weld_sync::<{ret}, _>(|| {{"), "})();")
    };
    let self_arg = if has_self { "self, " } else { "" };
    let end = format!("{end} {}({self_arg}&mut __weld_r); __weld_r ", h.path);
    Edit::around(start, close, &open, &end, h.rank, &h.owner).into()
}

enum Want<'a> {
    Call(Vec<&'a str>),
    Field(&'a str),
    Const(&'a str),
}

enum SiteKind {
    /// `receiver_calls`: the method call's receiver contains a call (or `await`), so its arguments can't be
    /// moved before it.
    Call { args: Vec<((usize, usize), bool)>, receiver_calls: bool },
    Read,
    Write { compound: bool, lhs: (usize, usize), rhs: (usize, usize) },
    Const,
}

struct Site {
    start: usize,
    end: usize,
    /// End of `.await` when the call is awaited right away.
    await_end: Option<usize>,
    in_closure: bool,
    kind: SiteKind,
}

struct Finder<'a> {
    want: Want<'a>,
    lines: &'a LineIndex<'a>,
    sites: Vec<Site>,
    /// (call start, call end, end of `.await`).
    awaits: Vec<(usize, usize, usize)>,
    depth: usize,
}

impl Finder<'_> {
    fn push(&mut self, (start, end): (usize, usize), kind: SiteKind) {
        self.sites.push(Site { start, end, await_end: None, in_closure: self.depth > 0, kind });
    }

    fn is_call(&self, e: &Expr) -> bool {
        let Want::Call(want) = &self.want else { return false };
        match e {
            Expr::Call(c) => {
                let Expr::Path(p) = &*c.func else { return false };
                let segs: Vec<String> = p.path.segments.iter().map(|s| s.ident.to_string()).collect();
                segs.len() >= want.len() && segs[segs.len() - want.len()..].iter().zip(want).all(|(a, b)| a == b)
            }
            Expr::MethodCall(m) => want.last().is_some_and(|w| m.method == w),
            _ => false,
        }
    }

    fn is_field(&self, f: &syn::ExprField) -> bool {
        match (&self.want, &f.member) {
            (Want::Field(w), syn::Member::Named(n)) => n == w,
            // Tuple fields: `field = "0"` matches `x.0`.
            (Want::Field(w), syn::Member::Unnamed(i)) => i.index.to_string() == *w,
            _ => false,
        }
    }

    fn is_const(&self, lit: &syn::ExprLit, negative: bool) -> bool {
        let Want::Const(want) = self.want else { return false };
        let sign = if negative { "-" } else { "" };
        let text = format!("{sign}{}", lit.lit.to_token_stream());
        let digits = match &lit.lit {
            syn::Lit::Int(i) => Some(format!("{sign}{}", i.base10_digits())),
            syn::Lit::Float(f) => Some(format!("{sign}{}", f.base10_digits())),
            _ => None,
        };
        text == want || digits.is_some_and(|d| d == want)
    }

    /// An expression used as a place (assigned to, borrowed, a method receiver, indexed): the
    /// field itself isn't read there, but its parts may contain reads.
    fn visit_place(&mut self, e: &Expr) {
        match e {
            Expr::Field(f) => self.visit_place(&f.base),
            Expr::Paren(p) => self.visit_place(&p.expr),
            Expr::Index(i) => {
                self.visit_place(&i.expr);
                self.visit_expr(&i.index);
            }
            Expr::Unary(u) if matches!(u.op, UnOp::Deref(_)) => self.visit_place(&u.expr),
            _ => self.visit_expr(e),
        }
    }

    fn assign(&mut self, whole: &Expr, left: &Expr, right: &Expr, compound: bool) {
        if let Expr::Field(f) = left
            && self.is_field(f)
        {
            let (lhs, rhs) = (self.lines.range(left), self.lines.range(right));
            self.push(self.lines.range(whole), SiteKind::Write { compound, lhs, rhs });
        }
        self.visit_place(left);
        self.visit_expr(right);
    }
}

fn is_compound(op: &BinOp) -> bool {
    matches!(
        op,
        BinOp::AddAssign(_)
            | BinOp::SubAssign(_)
            | BinOp::MulAssign(_)
            | BinOp::DivAssign(_)
            | BinOp::RemAssign(_)
            | BinOp::BitXorAssign(_)
            | BinOp::BitAndAssign(_)
            | BinOp::BitOrAssign(_)
            | BinOp::ShlAssign(_)
            | BinOp::ShrAssign(_)
    )
}

impl<'ast> Visit<'ast> for Finder<'_> {
    fn visit_expr(&mut self, e: &'ast Expr) {
        match e {
            Expr::Call(c) => {
                if self.is_call(e) {
                    let args = c.args.iter().map(|a| (self.lines.range(a), is_plain(a))).collect();
                    self.push(self.lines.range(e), SiteKind::Call { args, receiver_calls: false });
                }
                visit::visit_expr_call(self, c);
            }
            Expr::MethodCall(m) => {
                if self.is_call(e) {
                    let args = m.args.iter().map(|a| (self.lines.range(a), is_plain(a))).collect();
                    let receiver_calls = has_call(&m.receiver);
                    self.push(self.lines.range(e), SiteKind::Call { args, receiver_calls });
                }
                self.visit_place(&m.receiver);
                m.args.iter().for_each(|a| self.visit_expr(a));
            }
            Expr::Await(a) => {
                if self.is_call(&a.base) {
                    let (start, end) = self.lines.range(&*a.base);
                    self.awaits.push((start, end, self.lines.range(e).1));
                }
                self.visit_expr(&a.base);
            }
            Expr::Field(f) => {
                if self.is_field(f) {
                    self.push(self.lines.range(e), SiteKind::Read);
                }
                self.visit_place(&f.base);
            }
            Expr::Assign(a) => self.assign(e, &a.left, &a.right, false),
            Expr::Binary(b) if is_compound(&b.op) => self.assign(e, &b.left, &b.right, true),
            Expr::Reference(r) => self.visit_place(&r.expr),
            Expr::Index(i) => {
                self.visit_place(&i.expr);
                self.visit_expr(&i.index);
            }
            Expr::Unary(u) if matches!(u.op, UnOp::Deref(_)) => self.visit_place(&u.expr),
            Expr::Unary(u) if matches!((&u.op, &*u.expr), (UnOp::Neg(_), Expr::Lit(l)) if self.is_const(l, true)) => {
                self.push(self.lines.range(e), SiteKind::Const);
            }
            Expr::Lit(l) => {
                if self.is_const(l, false) {
                    self.push(self.lines.range(e), SiteKind::Const);
                }
            }
            Expr::Closure(c) => {
                self.depth += 1;
                self.visit_expr(&c.body);
                self.depth -= 1;
            }
            Expr::Async(a) => {
                self.depth += 1;
                self.visit_block(&a.block);
                self.depth -= 1;
            }
            // Must stay constant, so no hook can go there.
            Expr::Const(_) => {}
            Expr::Repeat(r) => self.visit_expr(&r.expr),
            _ => visit::visit_expr(self, e),
        }
    }

    // Nested items are other functions; patterns, types and macro bodies have no expressions we
    // can change.
    fn visit_item(&mut self, _: &'ast syn::Item) {}
    fn visit_pat(&mut self, _: &'ast syn::Pat) {}
    fn visit_type(&mut self, _: &'ast syn::Type) {}
    fn visit_macro(&mut self, _: &'ast syn::Macro) {}
}

/// Whether an expression contains a call, a method call or an `await`.
fn has_call(e: &Expr) -> bool {
    struct Calls(bool);
    impl<'ast> Visit<'ast> for Calls {
        fn visit_expr(&mut self, e: &'ast Expr) {
            if matches!(e, Expr::Call(_) | Expr::MethodCall(_) | Expr::Await(_) | Expr::Macro(_)) {
                self.0 = true;
            }
            visit::visit_expr(self, e);
        }
    }
    let mut c = Calls(false);
    c.visit_expr(e);
    c.0
}

/// `&name` for each of the function's arguments (`fn_args`), after `self`.
/// A plain local name or a literal: lent to a `call_args` hook in place instead of moved into a local.
fn is_plain(e: &Expr) -> bool {
    match e {
        Expr::Lit(_) => true,
        Expr::Path(p) => p.qself.is_none() && p.path.get_ident().is_some(),
        _ => false,
    }
}

/// With `fn_args_mut`, `&mut name` instead, and the edits making each parameter `mut`.
fn fn_arg_refs(f: &FnRef, h: &Hook, lines: &LineIndex) -> Result<(String, Vec<Edit>)> {
    let (mut out, mut edits) = (String::new(), Vec::new());
    for input in &f.sig.inputs {
        if let syn::FnArg::Typed(pt) = input {
            let syn::Pat::Ident(pi) = &*pt.pat else {
                bail!("`fn_args` needs plain parameter names, and `{}` has a pattern", h.inj.target);
            };
            if h.inj.fn_args_mut {
                if pi.mutability.is_none() && pi.by_ref.is_none() {
                    edits.push(Edit::open(lines.offset(pi.ident.span().start()), "mut ", h.rank, &h.owner));
                }
                out.push_str(&format!("&mut {}, ", pi.ident));
            } else {
                out.push_str(&format!("&{}, ", pi.ident));
            }
        }
    }
    Ok((out, edits))
}

fn landmark_edits(text: &str, lines: &LineIndex, f: &FnRef, h: &Hook, has_self: bool) -> Result<Vec<Edit>> {
    let inj = h.inj;
    let (want, what) = if let Some(call) = &inj.call {
        (Want::Call(call.split("::").collect()), format!("call `{call}`"))
    } else if let Some(field) = &inj.field {
        // `.0` appears all over a function on values of any type, so the count must say which.
        if field.parse::<usize>().is_ok() && inj.count.is_none() {
            bail!("tuple field `{field}` in `{}` needs `count` (how many `.{field}` the function has)", inj.target);
        }
        (Want::Field(field), format!("field `{field}`"))
    } else {
        let value = inj.value.as_deref().unwrap_or_default();
        (Want::Const(value), format!("literal `{value}`"))
    };
    let mut finder = Finder { want, lines, sites: Vec::new(), awaits: Vec::new(), depth: 0 };
    finder.visit_block(f.block);
    let mut sites = finder.sites;
    for site in &mut sites {
        site.await_end =
            finder.awaits.iter().find(|(s, e, _)| (*s, *e) == (site.start, site.end)).map(|(_, _, end)| *end);
    }
    // Reads only count where the field is read, writes only where it's written.
    sites.retain(|s| match inj.at {
        At::Read => matches!(s.kind, SiteKind::Read),
        At::Write => matches!(s.kind, SiteKind::Write { .. }),
        _ => true,
    });
    sites.sort_by_key(|s| s.start);
    let found = sites.len();
    if let Some(count) = inj.count
        && count != found
    {
        bail!("expected {count} {what} in `{}`, found {found} (the server's code changed?)", inj.target);
    }
    if found == 0 {
        bail!("no {what} in `{}` (the server's code changed?)", inj.target);
    }
    if let Some(n) = inj.ordinal {
        if n >= found {
            bail!("`ordinal = {n}` but `{}` has only {found} {what}", inj.target);
        }
        sites = vec![sites.swap_remove(n)];
    }

    let hook = &h.path;
    if inj.call_args && inj.call.is_none() {
        bail!("`call_args` needs a `call`");
    }
    let (fn_refs, mut edits) = if inj.fn_args { fn_arg_refs(f, h, lines)? } else { (String::new(), Vec::new()) };
    let (self_only, self_first) = if has_self { ("self", "self, ") } else { ("", "") };
    for s in sites {
        let end = s.await_end.unwrap_or(s.end);
        // The call's arguments as locals (`call_args`): `let`s opened before the call, each argument replaced
        // by its local, and the hook given `&` to each.
        let (mut lets, mut call_refs) = (String::new(), String::new());
        if inj.call_args {
            let SiteKind::Call { args, receiver_calls } = &s.kind else { unreachable!("call_args needs a call") };
            if *receiver_calls {
                bail!(
                    "`call_args`: the receiver of this {what} in `{}` contains a call, so its arguments can't be moved before it",
                    inj.target
                );
            }
            for (i, &((a, b), plain)) in args.iter().enumerate() {
                // A plain name or literal is lent where it is: nothing to evaluate early, and no edit inside the
                // call for another injection to clash with.
                if plain {
                    call_refs.push_str(&format!("&{}, ", &text[a..b]));
                    continue;
                }
                lets.push_str(&format!("let __weld_a{i} = {}; ", &text[a..b]));
                call_refs.push_str(&format!("&__weld_a{i}, "));
                edits.push(Edit::replace(a, b, format!("__weld_a{i}"), h.rank, &h.owner));
            }
        }
        let extra = format!("{fn_refs}{call_refs}");
        let mut around = |start, end, open: &str, close: &str| {
            edits.extend(Edit::around(start, end, open, close, h.rank, &h.owner));
        };
        match (inj.at, &s.kind) {
            (At::Before, _) => {
                if s.in_closure {
                    bail!("this {what} is inside a closure or async block, so `before` can't return from `{}`; use `wrap`", inj.target);
                }
                let awaited = if inj.is_async { ".await" } else { "" };
                let args = format!("{self_first}{extra}");
                let args = if args.is_empty() { self_only.to_owned() } else { args.trim_end_matches(", ").to_owned() };
                let open = format!("{{ {lets}if let Some(__weld_ret) = {hook}({args}){awaited} {{ return __weld_ret; }} ");
                around(s.start, end, &open, " }");
            }
            (At::After, _) => {
                let close = format!("; {hook}({self_first}{extra}&mut __weld_v); __weld_v }}");
                around(s.start, end, &format!("{{ {lets}let mut __weld_v = "), &close);
            }
            (At::Wrap, _) => around(s.start, s.end, &format!("{hook}(|| "), ")"),
            (At::Arg, SiteKind::Call { args, .. }) => {
                let i = inj.arg.unwrap_or_default();
                let Some(&((a, b), _)) = args.get(i) else {
                    bail!("`arg = {i}`, but a {what} in `{}` has only {} argument(s)", inj.target, args.len());
                };
                around(a, b, &format!("{hook}("), ")");
            }
            (At::Write, SiteKind::Write { compound: false, rhs, .. }) => {
                around(rhs.0, rhs.1, &format!("{hook}("), ")");
            }
            (At::Write, SiteKind::Write { compound: true, lhs, .. }) => {
                let place = &text[lhs.0..lhs.1];
                around(s.start, s.end, "{ ", &format!("; {place} = {hook}({place}); }}"));
            }
            _ => around(s.start, s.end, &format!("{hook}("), ")"),
        }
    }
    Ok(edits)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = r#"
struct Food { level: f32, timer: i32 }
struct Id(pub u16);
impl Id { fn raw(&self) -> u32 { u32::from(self.0) } fn nested(p: ((u8, u8), u8)) -> u8 { p.0.1 + p.1 } }

impl Food {
    pub fn tick(&mut self, amount: f32) -> i32 {
        #![allow(unused)]
        self.level = self.level.min(20.0) - amount;
        self.timer += 1;
        let x = helper(self.level, 2.5);
        if self.timer > 10 {
            return self.other(x);
        }
        let y = self.other(-1);
        y + 1
    }

    async fn load(&self, id: u32) -> Result<String, Error> {
        let raw = fetch(id).await?;
        Ok(raw)
    }
}

trait Tick { fn tick(&mut self, amount: f32) -> i32; }
trait Living {
    fn hurt(&self, world: &World, amount: f32) -> bool {
        if self.is_sleeping() {
            self.wake();
        }
        self.die(world);
        true
    }
}
impl Tick for Food { fn tick(&mut self, amount: f32) -> i32 { 0 } }
impl Id { fn chain(&self) -> u32 { self.raw().max(1) } }
impl Id { fn shared(self: &Arc<Self>, n: i32) -> bool { n > 0 } }
"#;

    fn weave(toml: &str) -> Result<String> {
        let inj: Injection = toml::from_str(toml).unwrap();
        let ast = syn::parse_file(SOURCE).unwrap();
        let hook = Hook { inj: &inj, path: "m::hook".into(), helpers: "crate::mods".into(), rank: 0, owner: "test".into() };
        let out = crate::edit::apply(SOURCE, edits(SOURCE, &ast, &hook)?)?;
        syn::parse_file(&out).map_err(|e| anyhow::anyhow!("woven code doesn't parse: {e}\n{out}"))?;
        Ok(out)
    }

    fn base(at: &str, extra: &str) -> String {
        format!("file = \"f.rs\"\ntarget = \"Food::tick\"\nat = \"{at}\"\nhook = \"hook\"\n{extra}")
    }

    #[test]
    fn before_and_after_can_get_the_function_and_call_arguments() {
        // `helper(self.level, 2.5)`: `self.level` becomes a local, evaluated once, that the call and the hook share;
        // the literal is lent where it is.
        let out = weave(&base("before", "call = \"helper\"\ncall_args = true")).unwrap();
        assert!(
            out.contains("{ let __weld_a0 = self.level; if let Some(__weld_ret) = m::hook(self, &__weld_a0, &2.5) { return __weld_ret; } helper(__weld_a0, 2.5) }"),
            "{out}"
        );
        let out = weave(&base("after", "call = \"helper\"\nfn_args = true\ncall_args = true")).unwrap();
        assert!(
            out.contains("{ let __weld_a0 = self.level; let mut __weld_v = helper(__weld_a0, 2.5); m::hook(self, &amount, &__weld_a0, &2.5, &mut __weld_v); __weld_v }"),
            "{out}"
        );
        let out = weave(&base("before", "call = \"helper\"\nfn_args = true")).unwrap();
        assert!(out.contains("if let Some(__weld_ret) = m::hook(self, &amount) { return __weld_ret; } helper(self.level, 2.5)"), "{out}");
        // A method call's plain argument: `self.other(x)` lends `x` in place, so the call is left untouched.
        let out = weave(&base("before", "call = \"other\"\nordinal = 0\ncall_args = true")).unwrap();
        assert!(out.contains("{ if let Some(__weld_ret) = m::hook(self, &x) { return __weld_ret; } self.other(x) }"), "{out}");
        // Only for before/after, call_args only with a call, and not when the receiver calls something.
        // `fn_args_mut`: `&mut` to each argument, the parameter made `mut`.
        let out = weave(&base("before", "call = \"helper\"\nfn_args = true\nfn_args_mut = true")).unwrap();
        assert!(out.contains("fn tick(&mut self, mut amount: f32)"), "{out}");
        assert!(out.contains("m::hook(self, &mut amount)"), "{out}");
        let err = weave(&base("before", "call = \"helper\"\nfn_args_mut = true")).unwrap_err().to_string();
        assert!(err.contains("goes with"), "{err}");
        let err = weave(&base("head", "fn_args = true")).unwrap_err().to_string();
        assert!(err.contains("are for `before` and `after`"), "{err}");
        let err = weave(&base("after", "field = \"timer\"\ncall_args = true")).unwrap_err().to_string();
        assert!(err.contains("needs a `call`"), "{err}");
        let err = weave(&base("before", "call = \"max\"\ncall_args = true").replace("Food::tick", "Id::chain")).unwrap_err().to_string();
        assert!(err.contains("receiver of this call `max`"), "{err}");
    }

    /// Every kind of hook a `const fn` can have, woven and given to the compiler: only it knows what is allowed there.
    #[test]
    fn hooks_in_const_fns_compile() {
        let source = "pub struct Id(pub u16);
impl Id {
    pub const fn get(&self, id: u16) -> u16 { let n = self.0 + 7; twice(n + id) }
    pub fn plain(&self) -> u16 { self.0 }
}
const fn twice(n: u16) -> u16 { n * 2 }
";
        let weave = |target: &str, at: &str, extra: &str| -> Result<String> {
            let inj: Injection =
                toml::from_str(&format!("file = \"f.rs\"\ntarget = \"{target}\"\nat = \"{at}\"\nhook = \"h\"\n{extra}")).unwrap();
            let hook = Hook { inj: &inj, path: "hook".into(), helpers: String::new(), rank: 0, owner: "test".into() };
            crate::edit::apply(source, edits(source, &syn::parse_file(source).unwrap(), &hook)?)
        };
        let twice = "const = true\ncall = \"twice\"\n";
        // The hook, and what `Id(1).get(2)` (20 without a hook) becomes, worked out by the compiler.
        let cases = [
            ("head", "const = true\n", "(_: &Id, id: &mut u16) -> Option<u16> { *id += 1; if *id > 9 { Some(0) } else { None } }", 22),
            ("replace", "const = true\n", "(_: &Id, id: u16) -> u16 { id }", 2),
            ("before", twice, "(id: &Id) -> Option<u16> { Some(id.0) }", 1),
            ("after", twice, "(_: &Id, v: &mut u16) { *v += 1 }", 21),
            ("arg", "const = true\ncall = \"twice\"\narg = 0\n", "(n: u16) -> u16 { n + 1 }", 22),
            ("read", "const = true\nfield = \"0\"\ncount = 1\n", "(n: u16) -> u16 { n + 1 }", 22),
            ("constant", "const = true\nvalue = \"7\"\n", "(n: u16) -> u16 { n + 1 }", 22),
        ];
        let mut code = String::new();
        for (at, extra, hook, want) in cases {
            let woven = weave("Id::get", at, extra).unwrap();
            code += &format!("pub mod {at} {{ {woven} const fn hook{hook}\nconst _: () = assert!(Id(1).get(2) == {want}); }}\n");
        }
        let dir = std::env::temp_dir().join(format!("weld-const-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("lib.rs"), &code).unwrap();
        let out = std::process::Command::new("rustc")
            .args(["--edition=2024", "--crate-type=lib", "--emit=metadata", "lib.rs"])
            .current_dir(&dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}\n{code}", String::from_utf8_lossy(&out.stderr));
        std::fs::remove_dir_all(&dir).unwrap();

        let refused = |target: &str, at: &str, extra: &str| weave(target, at, extra).unwrap_err().to_string();
        assert!(refused("Id::get", "head", "").contains("add `const = true`"));
        assert!(refused("Id::plain", "head", "const = true\n").contains("`Id::plain` isn't"));
        assert!(refused("Id::get", "tail", "const = true\n").contains("needs a closure"));
        assert!(refused("Id::get", "wrap", twice).contains("needs a closure"));
    }

    #[test]
    fn a_method_taking_a_typed_self_reference_can_be_hooked() {
        // `self: &Arc<Self>` (SteelMC's `World` methods) is a reference, not `self` by value.
        let head = weave(&base("head", "").replace("Food::tick", "Id::shared")).unwrap();
        assert!(head.contains("if let Some(__weld_ret) = m::hook(self, &mut n) { return __weld_ret; }"), "{head}");
        let tail = weave(&base("tail", "").replace("Food::tick", "Id::shared")).unwrap();
        assert!(tail.contains("m::hook(self, &mut __weld_r)"), "{tail}");
    }

    #[test]
    fn two_mods_moving_the_same_call_argument_are_refused_with_both_named() {
        // Both move `self.level` out of `helper(..)`: the second can't edit text the first replaced.
        let inj: Injection = toml::from_str(&base("before", "call = \"helper\"\ncall_args = true")).unwrap();
        let ast = syn::parse_file(SOURCE).unwrap();
        let hook = |owner: &str| Hook { inj: &inj, path: "m::hook".into(), helpers: "crate::mods".into(), rank: 0, owner: owner.into() };
        let mut all = edits(SOURCE, &ast, &hook("mod_a")).unwrap();
        all.extend(edits(SOURCE, &ast, &hook("mod_b")).unwrap());
        let err = crate::edit::apply(SOURCE, all).unwrap_err().to_string();
        assert!(err.contains("mod_a") && err.contains("mod_b") && err.contains("can't both apply"), "{err}");
    }

    /// 9b-1: a trait's default body (SteelMC's `LivingEntity::default_hurt_server`, the one body every living
    /// entity's damage runs) can be hooked by `Trait::method`, at every kind, with the function's arguments.
    #[test]
    fn a_trait_default_method_can_be_hooked() {
        let living = |at: &str, extra: &str| weave(&base(at, extra).replace("Food::tick", "Living::hurt"));
        let out = living("head", "").unwrap();
        assert!(out.contains("fn hurt(&self, mut world: &World, mut amount: f32) -> bool {"), "{out}");
        assert!(out.contains("if let Some(__weld_ret) = m::hook(self, &mut world, &mut amount) { return __weld_ret; }"), "{out}");
        let out = living("before", "call = \"is_sleeping\"\ncount = 1\nfn_args = true\nfn_args_mut = true").unwrap();
        assert!(out.contains("if { if let Some(__weld_ret) = m::hook(self, &mut world, &mut amount) { return __weld_ret; } self.is_sleeping() } {"), "{out}");
        let out = living("after", "call = \"die\"\ncall_args = true").unwrap();
        assert!(out.contains("m::hook(self, &world"), "{out}");
        let out = living("tail", "").unwrap();
        assert!(out.contains("m::hook(self, &mut __weld_r)"), "{out}");
        // A trait method without a body has nothing to weave into: refused by name, with what to do instead.
        let err = weave(&base("head", "").replace("Food::tick", "Tick::tick")).unwrap_err().to_string();
        assert!(err.contains("`Tick::tick` is a trait method without a default body"), "{err}");
        // `Type::method` still finds the type's own methods, as before.
        assert!(weave(&base("head", "")).unwrap().contains("pub fn tick(&mut self, mut amount: f32)"));
    }

    #[test]
    fn head_takes_every_argument_mutably() {
        let out = weave(&base("head", "")).unwrap();
        assert!(out.contains("mut amount: f32"));
        assert!(out.contains("#![allow(unused)] if let Some(__weld_ret) = m::hook(self, &mut amount)"));
    }

    #[test]
    fn async_head_and_before_are_awaited() {
        let load = |at: &str, extra: &str| weave(&base(at, &format!("async = true\n{extra}")).replace("Food::tick", "Food::load"));
        let out = load("head", "").unwrap();
        assert!(out.contains("if let Some(__weld_ret) = m::hook(self, &mut id).await { return __weld_ret; }"), "{out}");
        let out = load("before", "call = \"fetch\"").unwrap();
        assert!(out.contains("{ if let Some(__weld_ret) = m::hook(self).await { return __weld_ret; } fetch(id).await }?"), "{out}");
        // Only on async targets, and only for the kinds whose hook result the function waits for.
        let err = weave(&base("head", "async = true")).unwrap_err().to_string();
        assert!(err.contains("needs an async target"), "{err}");
        let err = load("tail", "").unwrap_err().to_string();
        assert!(err.contains("is for `head` and `before`"), "{err}");
    }

    #[test]
    fn tail_wraps_the_body() {
        let out = weave(&base("tail", "")).unwrap();
        assert!(out.contains("crate::mods::__weld_sync::<i32, _>(|| {"));
        assert!(out.contains("})(); m::hook(self, &mut __weld_r); __weld_r"));
        let out = weave(&base("tail", "").replace("Food::tick", "Food::load")).unwrap();
        assert!(out.contains("__weld_async::<Result < String , Error >, _>(async {"));
        assert!(out.contains("}).await; m::hook(self, &mut __weld_r)"));
    }

    #[test]
    fn trait_methods_need_the_trait_named_only_when_ambiguous() {
        assert!(weave(&base("head", "").replace("Food::tick", "<Food as Tick>::tick")).unwrap().contains("{ if let Some"));
        let inherent = weave(&base("replace", "")).unwrap();
        assert!(inherent.contains("-> i32 { m::hook(self, amount) }"), "{inherent}");
    }

    #[test]
    fn before_and_after_a_call() {
        let out = weave(&base("before", "call = \"other\"\nordinal = 1")).unwrap();
        assert!(out.contains("let y = { if let Some(__weld_ret) = m::hook(self) { return __weld_ret; } self.other(-1) };"));
        let out = weave(&base("after", "call = \"helper\"")).unwrap();
        assert!(out.contains("{ let mut __weld_v = helper(self.level, 2.5); m::hook(self, &mut __weld_v); __weld_v }"));
        let out = weave(&base("after", "call = \"fetch\"").replace("Food::tick", "Food::load")).unwrap();
        assert!(out.contains("{ let mut __weld_v = fetch(id).await; m::hook(self, &mut __weld_v); __weld_v }?"), "{out}");
    }

    #[test]
    fn crossing_edits_are_refused() {
        // `wrap` closes at the call, `after` at its `.await`: with `wrap` outer they'd cross.
        let src = "async fn f() -> u8 { g().await } async fn g() -> u8 { 1 }";
        let ast = syn::parse_file(src).unwrap();
        let wrap: Injection = toml::from_str("file = \"f.rs\"
target = \"f\"
at = \"wrap\"
call = \"g\"
hook = \"w\"").unwrap();
        let after: Injection = toml::from_str("file = \"f.rs\"
target = \"f\"
at = \"after\"
call = \"g\"
hook = \"a\"").unwrap();
        let hook = |inj, rank| Hook { inj, path: "m::h".into(), helpers: "crate::mods".into(), rank, owner: format!("rank {rank}") };
        let mut all = edits(src, &ast, &hook(&wrap, 1)).unwrap();
        all.extend(edits(src, &ast, &hook(&after, 2)).unwrap());
        let err = crate::edit::apply(src, all).unwrap_err();
        assert!(err.to_string().contains("doesn't nest"), "{err}");
    }

    #[test]
    fn before_and_after_on_the_same_call_nest() {
        let before: Injection = toml::from_str(&base("before", "call = \"helper\"")).unwrap();
        let after: Injection = toml::from_str(&base("after", "call = \"helper\"")).unwrap();
        let ast = syn::parse_file(SOURCE).unwrap();
        let hook = |inj, path: &str, rank| Hook { inj, path: path.into(), helpers: "crate::mods".into(), rank, owner: "test".into() };
        let mut all = edits(SOURCE, &ast, &hook(&before, "m::open", 1)).unwrap();
        all.extend(edits(SOURCE, &ast, &hook(&after, "m::close", 2)).unwrap());
        let out = crate::edit::apply(SOURCE, all).unwrap();
        syn::parse_file(&out).unwrap_or_else(|e| panic!("{e}
{out}"));
        assert!(out.contains("{ if let Some(__weld_ret) = m::open(self) { return __weld_ret; } { let mut __weld_v = helper(self.level, 2.5); m::close(self, &mut __weld_v); __weld_v } }"), "{out}");
    }

    #[test]
    fn wrap_and_arg() {
        let out = weave(&base("wrap", "call = \"other\"\ncount = 2")).unwrap();
        assert!(out.contains("return m::hook(|| self.other(x));"));
        let out = weave(&base("arg", "call = \"helper\"\narg = 1")).unwrap();
        assert!(out.contains("helper(self.level, m::hook(2.5))"));
        assert!(weave(&base("wrap", "call = \"other\"\ncount = 3")).is_err());
        assert!(weave(&base("arg", "call = \"helper\"\narg = 5")).is_err());
    }

    #[test]
    fn field_reads_and_writes() {
        let out = weave(&base("read", "field = \"level\"")).unwrap();
        // The receiver of `.min()` and the assigned place aren't reads; the argument is.
        assert!(out.contains("self.level = self.level.min(20.0) - amount;"));
        assert!(out.contains("helper(m::hook(self.level), 2.5)"));
        let out = weave(&base("write", "field = \"level\"")).unwrap();
        assert!(out.contains("self.level = m::hook(self.level.min(20.0) - amount);"));
        let out = weave(&base("write", "field = \"timer\"")).unwrap();
        assert!(out.contains("{ self.timer += 1; self.timer = m::hook(self.timer); };"));
    }

    #[test]
    fn tuple_fields() {
        let out = weave(&base("read", "field = \"0\"
count = 1").replace("Food::tick", "Id::raw")).unwrap();
        assert!(out.contains("u32::from(m::hook(self.0))"), "{out}");
        let err = weave(&base("read", "field = \"0\"").replace("Food::tick", "Id::raw")).unwrap_err();
        assert!(err.to_string().contains("needs `count`"), "{err}");
        // In `p.0.1` the inner `.0` is only a place on the way to `.1`; the outer field is hooked.
        let out = weave(&base("read", "field = \"1\"
count = 2").replace("Food::tick", "Id::nested")).unwrap();
        assert!(out.contains("m::hook(p.0.1) + m::hook(p.1)"), "{out}");
    }

    #[test]
    fn tail_outside_the_core_defines_its_helper_in_place() {
        let inj: Injection = toml::from_str(&base("tail", "")).unwrap();
        let ast = syn::parse_file(SOURCE).unwrap();
        let hook = Hook { inj: &inj, path: "m::hook".into(), helpers: String::new(), rank: 0, owner: "test".into() };
        let out = crate::edit::apply(SOURCE, edits(SOURCE, &ast, &hook).unwrap()).unwrap();
        syn::parse_file(&out).unwrap();
        assert!(out.contains("fn __weld_sync<R, F: FnOnce() -> R>(f: F) -> F { f }"));
        assert!(out.contains("let mut __weld_r = __weld_sync::<i32, _>(|| {"), "{out}");
        assert!(!out.contains("crate::mods"));
    }

    #[test]
    fn constants_match_with_or_without_suffix_and_sign() {
        let out = weave(&base("constant", "value = \"20.0\"")).unwrap();
        assert!(out.contains("self.level.min(m::hook(20.0))"));
        let out = weave(&base("constant", "value = \"-1\"")).unwrap();
        assert!(out.contains("self.other(m::hook(-1))"));
    }

    #[test]
    fn missing_landmarks_are_errors() {
        let err = weave(&base("before", "call = \"nothing\"")).unwrap_err().to_string();
        assert!(err.contains("no call `nothing`"), "{err}");
    }
}
