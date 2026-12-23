//! `own_address` in `weld.toml`: gives each of a server's constant lists of ids an address of its own.
//!
//! Pumpkin's tags are `const X: Tag = (&["minecraft:oak_log", ..], &[49, ..])`: a function that is handed one can't
//! tell which tag it is, and the compiler may keep two equal lists as one. Here each list becomes a `static`, whose
//! address then says which constant it came from.
//!
//! A `static` alone isn't enough, since empty ones share an address. So each gets one item more than its list, and the
//! constant is the list without it. That item is a number no other list has, so no two are equal and no linker can
//! fold them into one.

use anyhow::{Result, bail};
use quote::ToTokens;
use syn::{Expr, Item};

use crate::config::OwnAddress;
use crate::edit::{Edit, LineIndex};

pub fn edits(text: &str, ast: &syn::File, own: &OwnAddress) -> Result<Vec<Edit>> {
    let lines = LineIndex::new(text);
    let mut out = Vec::new();
    consts(&ast.items, &mut |c| {
        if c.ty.to_token_stream().to_string() != own.ty {
            return Ok(());
        }
        let Some(list) = list(c.expr, own.element) else {
            bail!("`{}` isn't a tuple with a list (`&[..]`) at {}", c.ident, own.element);
        };
        let number = u16::try_from(out.len())?;
        let ids: Vec<String> = list.elems.iter().map(|e| e.to_token_stream().to_string()).chain([number.to_string()]).collect();
        let (start, end) = lines.range(list);
        // The `&` in front of the list stays: `&*` of the shorter slice is that slice.
        let new = format!(
            "*{{ static IDS: [{}; {}] = [{}]; IDS.split_at({}).0 }}",
            own.item,
            ids.len(),
            ids.join(", "),
            ids.len() - 1
        );
        out.push(Edit::replace(start, end, new, 0, "Weld (own_address)"));
        Ok(())
    })?;
    if out.len() != own.count {
        bail!("expected {} constants of type `{}`, found {} (the server's code changed?)", own.count, own.ty, out.len());
    }
    Ok(out)
}

/// Every `const` item, in inline modules and `impl` blocks too.
fn consts<'a>(items: &'a [Item], f: &mut impl FnMut(ConstRef<'a>) -> Result<()>) -> Result<()> {
    for item in items {
        match item {
            Item::Const(c) => f(ConstRef { ident: &c.ident, ty: &c.ty, expr: &c.expr })?,
            Item::Impl(i) => {
                for it in &i.items {
                    if let syn::ImplItem::Const(c) = it {
                        f(ConstRef { ident: &c.ident, ty: &c.ty, expr: &c.expr })?;
                    }
                }
            }
            Item::Mod(m) => {
                if let Some((_, items)) = &m.content {
                    consts(items, f)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

struct ConstRef<'a> {
    ident: &'a syn::Ident,
    ty: &'a syn::Type,
    expr: &'a Expr,
}

fn list(e: &Expr, element: usize) -> Option<&syn::ExprArray> {
    let Expr::Tuple(t) = e else { return None };
    let Expr::Reference(r) = t.elems.get(element)? else { return None };
    match &*r.expr {
        Expr::Array(a) => Some(a),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = r#"
pub type Tag = (&'static [&'static str], &'static [u16]);
pub const NOT_ONE: u16 = 3;
pub mod block {
    use super::Tag;
    pub const LOGS: Tag = (&["oak", "birch"], &[1, 2]);
    pub const SAME: Tag = (&["oak", "birch"], &[1u16, 2]);
    pub const NONE: Tag = (&[], &[]);
}
pub struct Item;
impl Item { pub const NONE: Tag = (&[], &[]); }
"#;

    fn weave(source: &str, count: usize) -> Result<String> {
        let own = OwnAddress { file: String::new(), ty: "Tag".into(), element: 1, item: "u16".into(), count };
        crate::edit::apply(source, edits(source, &syn::parse_file(source).unwrap(), &own)?)
    }

    /// Built without and with optimisation and run: the lists are as before, and no two share an address.
    #[test]
    fn each_list_gets_an_address_of_its_own() {
        let code = weave(SOURCE, 4).unwrap()
            + r#"
static FROM_A_STATIC: &[&Tag] = &[&block::LOGS];
const LEN: usize = block::LOGS.1.len();
fn main() {
    let all = [block::LOGS, block::SAME, block::NONE, Item::NONE];
    let lists: Vec<&[u16]> = all.iter().map(|t| std::hint::black_box(t.1)).collect();
    assert_eq!(lists, [&[1, 2][..], &[1, 2], &[], &[]]);
    let mut at: Vec<_> = lists.iter().map(|l| l.as_ptr() as usize).collect();
    assert_eq!((at[0], LEN), (FROM_A_STATIC[0].1.as_ptr() as usize, 2));
    at.sort();
    at.dedup();
    assert_eq!(at.len(), 4, "two lists share an address");
}
"#;
        let dir = std::env::temp_dir().join(format!("weld-own-address-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("main.rs"), &code).unwrap();
        for (name, level) in [("plain", "-Copt-level=0"), ("optimised", "-Copt-level=3")] {
            let program = dir.join(name).with_extension(std::env::consts::EXE_EXTENSION);
            let built = std::process::Command::new("rustc")
                .args(["--edition=2024", level, "-Ccodegen-units=1", "main.rs", "-o"])
                .arg(&program)
                .current_dir(&dir)
                .output()
                .unwrap();
            assert!(built.status.success(), "{}\n{code}", String::from_utf8_lossy(&built.stderr));
            let ran = std::process::Command::new(&program).output().unwrap();
            assert!(ran.status.success(), "{name}: {}", String::from_utf8_lossy(&ran.stderr));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_changed_server_is_noticed() {
        let err = |source: &str, count| weave(source, count).unwrap_err().to_string();
        assert!(err(SOURCE, 5).contains("expected 5 constants of type `Tag`, found 4"));
        assert!(err(&SOURCE.replace("&[1, 2]);", "OTHER);"), 4).contains("`LOGS` isn't a tuple with a list"));
    }
}
