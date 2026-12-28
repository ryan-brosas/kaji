//! Resolve the entry block's private declarations. Layouts contain field
//! types in declaration order. Names keep equal-shaped types distinct.
use super::*;
use syn::{Fields, GenericArgument, Generics, Item, Path, PathArguments, Type, Visibility};

#[derive(Default, Clone)]
pub(super) struct Items<'a> {
    data: Vec<Data<'a>>,
    pub functions: Vec<&'a syn::ItemFn>,
}

#[derive(Clone)]
struct Data<'a> {
    span: Range<usize>,
    name: String,
    parameter: Option<String>,
    variants: bool,
    fields: Vec<(String, Option<&'a Type>)>,
}

fn reserved(name: &str) -> bool {
    matches!(
        name,
        "kaji"
            | "Self"
            | "bool"
            | "u64"
            | "String"
            | "Hit"
            | "Page"
            | "File"
            | "ToolError"
            | "Option"
            | "Result"
            | "Ok"
            | "Err"
            | "Some"
            | "None"
            | "Collector"
            | "List"
    )
}

pub(super) fn parameter(g: &Generics) -> Result<Option<String>> {
    let bad = || error("S001", g.span().byte_range());
    if g.where_clause.is_some() {
        return Err(bad());
    }
    if g.params.is_empty() {
        return Ok(None);
    }
    let Some(syn::GenericParam::Type(p)) = g.params.first() else {
        return Err(bad());
    };
    let name = p.ident.to_string();
    if g.params.len() != 1 || !p.bounds.is_empty() || p.default.is_some() || reserved(&name) {
        return Err(bad());
    }
    Ok(Some(name))
}

impl<'a> Items<'a> {
    pub fn parse(declarations: &'a [Stmt]) -> Result<Self> {
        let mut items = Self::default();
        let mut names = HashSet::new();
        for stmt in declarations {
            let bad = |code| error(code, stmt.span().byte_range());
            if names.len() >= 16 {
                return Err(bad("T008"));
            }
            let (ident, vis, generics) = match stmt {
                Stmt::Item(Item::Struct(s)) => (&s.ident, &s.vis, &s.generics),
                Stmt::Item(Item::Enum(e)) => (&e.ident, &e.vis, &e.generics),
                Stmt::Item(Item::Fn(f)) => (&f.sig.ident, &f.vis, &f.sig.generics),
                _ => return Err(bad("S001")),
            };
            let name = ident.to_string();
            let parameter = parameter(generics)?;
            if !matches!(vis, Visibility::Inherited)
                || !ir::valid_label(&name)
                || reserved(&name)
                || !names.insert(name.clone())
            {
                return Err(bad("N002"));
            }
            let mut data = Data {
                span: ident.span().byte_range(),
                name,
                parameter,
                variants: false,
                fields: Vec::new(),
            };
            let mut add = |label: &syn::Ident, ty| {
                let key = label.to_string();
                if !ir::valid_label(&key) || data.fields.iter().any(|(k, _)| *k == key) {
                    return Err(error("N002", label.span().byte_range()));
                }
                data.fields.push((key, ty));
                Ok(())
            };
            match stmt {
                Stmt::Item(Item::Struct(s)) => {
                    for field in &s.fields {
                        if !matches!(field.vis, Visibility::Inherited) {
                            return Err(bad("S001"));
                        }
                        add(
                            field.ident.as_ref().ok_or_else(|| bad("S001"))?,
                            Some(&field.ty),
                        )?;
                    }
                }
                Stmt::Item(Item::Enum(e)) => {
                    data.variants = true;
                    for v in &e.variants {
                        if v.discriminant.is_some() {
                            return Err(bad("S001"));
                        }
                        let ty = match &v.fields {
                            Fields::Unit => None,
                            Fields::Unnamed(fields) if fields.unnamed.len() == 1 => {
                                Some(&fields.unnamed[0].ty)
                            }
                            _ => return Err(bad("S001")),
                        };
                        add(&v.ident, ty)?;
                    }
                }
                Stmt::Item(Item::Fn(f)) => {
                    items.functions.push(f);
                    continue;
                }
                _ => return Err(bad("S001")),
            }
            if !(1..=16).contains(&data.fields.len()) {
                return Err(bad("T008"));
            }
            items.data.push(data);
        }
        for data in &items.data {
            let ty = items.layout(data, &Ty::Param, &mut Vec::new(), &mut 256)?;
            if !ty.bounded(0, &mut 256) {
                return Err(error("T008", data.span.clone()));
            }
            if ty.may_hide_result() {
                return Err(error("T003", data.span.clone()));
            }
            if data.parameter.is_some() && !ty.has_param() {
                return Err(error("T001", data.span.clone()));
            }
        }
        Ok(items)
    }

    fn data(&self, name: &str) -> Option<&Data<'a>> {
        self.data.iter().find(|d| d.name == name)
    }

    fn layout(
        &self,
        data: &Data,
        arg: &Ty,
        stack: &mut Vec<String>,
        left: &mut usize,
    ) -> Result<Ty> {
        stack.push(data.name.clone());
        let fields = data
            .fields
            .iter()
            .map(|(_, t)| match t {
                None => {
                    *left = left
                        .checked_sub(1)
                        .ok_or_else(|| error("T008", data.span.clone()))?;
                    Ok(Ty::Unit)
                }
                Some(t) => self.resolve(t, data.parameter.as_deref(), arg, stack, left),
            })
            .collect::<Result<_>>()?;
        stack.pop();
        Ok(Ty::Named(data.name.clone(), fields))
    }

    pub fn signature(&self, ty: &Type, param: Option<&str>, arg: &Ty) -> Result<Ty> {
        self.resolve(ty, param, arg, &mut Vec::new(), &mut 256)
    }

    // Only the outermost helper input may be a reference. Its referent
    // participates in ordinary generic inference. No Ty can contain a loan.
    pub fn input(&self, ty: &Type, param: Option<&str>, arg: &Ty) -> Result<Ty> {
        let Type::Reference(reference) = ty else {
            return self.signature(ty, param, arg);
        };
        if reference.mutability.is_some() || reference.lifetime.is_some() {
            return Err(error("T005", ty.span().byte_range()));
        }
        let inner = match &*reference.elem {
            Type::Slice(slice) => Ty::List(Box::new(self.signature(&slice.elem, param, arg)?), 32),
            ty => self.signature(ty, param, arg)?,
        };
        if inner.may_hide_result() {
            return Err(error("T003", ty.span().byte_range()));
        }
        Ok(inner)
    }

    fn resolve(
        &self,
        ty: &Type,
        param: Option<&str>,
        arg: &Ty,
        stack: &mut Vec<String>,
        left: &mut usize,
    ) -> Result<Ty> {
        let bad = |code| error(code, ty.span().byte_range());
        *left = left.checked_sub(1).ok_or_else(|| bad("T008"))?;
        if stack.len() >= 16 {
            return Err(bad("T008"));
        }
        let mut child = |t| self.resolve(t, param, arg, stack, left);
        if let Type::Tuple(t) = ty {
            return match t.elems.len() {
                0 => Ok(Ty::Unit),
                2 => Ok(Ty::Pair(
                    child(&t.elems[0])?.into(),
                    child(&t.elems[1])?.into(),
                )),
                _ => Err(bad("S001")),
            };
        }
        let Type::Path(p) = ty else {
            return Err(bad("S001"));
        };
        if p.qself.is_some() || p.path.leading_colon.is_some() || p.path.segments.len() != 1 {
            return Err(bad("S001"));
        }
        let seg = &p.path.segments[0];
        let name = seg.ident.to_string();
        let args = match &seg.arguments {
            PathArguments::None => vec![],
            PathArguments::AngleBracketed(a) => a
                .args
                .iter()
                .map(|t| match t {
                    GenericArgument::Type(t) => child(t),
                    _ => Err(bad("S001")),
                })
                .collect::<Result<Vec<_>>>()?,
            _ => return Err(bad("S001")),
        };
        Ok(match (name.as_str(), args.as_slice()) {
            (n, []) if Some(n) == param => {
                if !arg.bounded(0, left) {
                    return Err(bad("T008"));
                }
                arg.clone()
            }
            ("bool", []) => Ty::Bool,
            ("u64", []) => Ty::Int(65535),
            ("String", []) => Ty::Text {
                find: false,
                grep: false,
            },
            ("Hit", []) => Ty::Hit,
            ("File", []) => Ty::File,
            ("Page", []) => Ty::Page,
            ("ToolError", []) => Ty::Error,
            ("Option", [t]) => Ty::Option(t.clone().into()),
            ("Result", [t, Ty::Error]) => Ty::Result(t.clone().into()),
            _ => {
                let d = self.data(&name).ok_or_else(|| bad("N001"))?;
                if args.len() != usize::from(d.parameter.is_some()) {
                    return Err(bad("T002"));
                }
                if stack.contains(&name) {
                    return Err(bad("N003"));
                }
                self.layout(d, args.first().unwrap_or(&Ty::Unit), stack, left)?
            }
        })
    }
}

impl Ty {
    fn has_param(&self) -> bool {
        match self {
            Self::Param => true,
            Self::Named(_, ts) => ts.iter().any(Self::has_param),
            Self::Pair(a, b) => a.has_param() || b.has_param(),
            Self::Option(t) | Self::Result(t) => t.has_param(),
            _ => false,
        }
    }

    // A declaration can have one rigid, owned type parameter. Only calls and
    // constructors infer a substitution. The declaration itself stays rigid.
    pub(super) fn infer(&self, actual: &Ty, inferred: &mut Ty) -> Option<()> {
        match (self, actual) {
            (_, Self::Unknown) => (),
            (Self::Param, t) => *inferred = inferred.unify(t)?,
            (Self::Named(a, x), Self::Named(b, y)) if a == b => {
                for (l, r) in x.iter().zip(y) {
                    l.infer(r, inferred)?;
                }
            }
            (Self::Option(a), Self::Option(b))
            | (Self::Result(a), Self::Result(b))
            | (Self::List(a, _), Self::List(b, _)) => a.infer(b, inferred)?,
            (Self::Pair(a, b), Self::Pair(x, y)) => {
                a.infer(x, inferred)?;
                b.infer(y, inferred)?;
            }
            _ => {
                self.unify(actual)?;
            }
        }
        Some(())
    }
}

fn path(path: &Path) -> Option<(&syn::Ident, &syn::Ident)> {
    if path.leading_colon.is_some()
        || path.segments.len() != 2
        || path.segments.iter().any(|s| !s.arguments.is_none())
    {
        return None;
    }
    Some((&path.segments[0].ident, &path.segments[1].ident))
}

impl Builder<'_> {
    pub(super) fn record(&mut self, s: &syn::ExprStruct) -> Result<Reg> {
        let name = s
            .path
            .get_ident()
            .ok_or_else(|| self.err("S001"))?
            .to_string();
        let d = self
            .items
            .data(&name)
            .filter(|d| !d.variants)
            .ok_or_else(|| self.err("N001"))?;
        if s.qself.is_some() || s.rest.is_some() || s.fields.len() != d.fields.len() {
            return Err(self.err("T002"));
        }
        // Preserve evaluation order even when fields contain awaited calls.
        let mut regs = HashMap::new();
        for field in &s.fields {
            let syn::Member::Named(key) = &field.member else {
                return Err(self.err("S001"));
            };
            if regs
                .insert(key.to_string(), self.expr(&field.expr)?)
                .is_some()
            {
                return Err(self.err("N002"));
            }
        }
        let d = self.items.data(&name).ok_or_else(|| self.err("N001"))?;
        let fields = d
            .fields
            .iter()
            .map(|(key, _)| {
                let reg = regs.remove(key).ok_or_else(|| self.err("T002"))?;
                Ok((key.clone(), reg))
            })
            .collect::<Result<Vec<_>>>()?;
        let ty = self.construct(d, fields.iter().map(|(_, r)| *r).enumerate())?;
        let dst = self.reg(ty);
        self.emit(Op::Record(dst, fields));
        Ok(dst)
    }

    // Infer the shared parameter first, then revisit empty options with
    // the complete declaration. Preserve narrower counts and text grants.
    fn construct(
        &self,
        data: &Data,
        fields: impl Iterator<Item = (usize, Reg)> + Clone,
    ) -> Result<Ty> {
        let mut arg = Ty::Unknown;
        for (i, r) in fields.clone() {
            let t = data.fields[i].1.ok_or_else(|| self.err("T002"))?;
            let formal = self
                .items
                .signature(t, data.parameter.as_deref(), &Ty::Param)?;
            let actual = self.ty(r);
            if actual.may_hide_result() {
                return Err(self.err("T003"));
            }
            formal
                .infer(actual, &mut arg)
                .ok_or_else(|| self.err("T002"))?;
        }
        let Ty::Named(name, mut types) =
            self.items.layout(data, &arg, &mut Vec::new(), &mut 256)?
        else {
            return Err(self.err("V001"));
        };
        for (i, r) in fields {
            let actual = self.ty(r);
            types[i] = if actual.concrete() {
                actual.clone()
            } else {
                types[i].unify(actual).ok_or_else(|| self.err("T002"))?
            };
        }
        Ok(Ty::Named(name, types))
    }

    // Give every field of a bound record a separate owner. Reassembling
    // the whole record requires all of them on every incoming path.
    pub(super) fn bind_fields(&mut self, src: Reg) -> Result<()> {
        if let Ty::Named(name, _) = self.ty(src)
            && self.items.data(name).is_some_and(|d| !d.variants)
        {
            let (_, fields) = self.unpack(src)?;
            for &(_, child) in &fields {
                self.bind_fields(child)?;
            }
            self.parts.insert(src, fields);
        }
        Ok(())
    }

    fn unpack(&mut self, src: Reg) -> Result<(String, Vec<(String, Reg)>)> {
        let Ty::Named(name, types) = self.ty(src).clone() else {
            return Err(self.err("T002"));
        };
        let data = self
            .items
            .data(&name)
            .filter(|d| !d.variants)
            .ok_or_else(|| self.err("T002"))?;
        let labels: Vec<_> = data.fields.iter().map(|(label, _)| label.clone()).collect();
        let regs: Vec<_> = types.into_iter().map(|ty| self.reg(ty)).collect();
        self.emit(Op::Unpack(src, regs.clone()));
        Ok((name, labels.into_iter().zip(regs).collect()))
    }

    pub(super) fn local_place(&self, expr: &Expr) -> Result<Option<Binding>> {
        match expr {
            Expr::Paren(p) => self.local_place(&p.expr),
            Expr::Field(f) => self.local_field(f),
            _ => Ok(simple(expr).and_then(|name| self.names.get(&name).copied())),
        }
    }

    pub(super) fn local_field(&self, f: &syn::ExprField) -> Result<Option<Binding>> {
        let syn::Member::Named(key) = &f.member else {
            return Err(self.err("S001"));
        };
        if let Some(binding) = self.local_place(&f.base)?
            && let Some(parts) = self.parts.get(&binding.reg)
        {
            let (_, r) = parts
                .iter()
                .find(|(k, _)| key == k)
                .ok_or_else(|| self.err("N001"))?;
            return Ok(Some(Binding { reg: *r, ..binding }));
        }
        Ok(None)
    }

    pub(super) fn field(&mut self, f: &syn::ExprField) -> Result<Reg> {
        if let Some(field) = self.local_field(f)? {
            if field.access == Access::Shared && !self.ty(field.reg).copyable() {
                return Err(self.err("T005"));
            }
            return self.read_local(field.reg);
        }
        let syn::Member::Named(key) = &f.member else {
            return Err(self.err("S001"));
        };
        if let Some(binding) = self.local_place(&f.base)?
            && self.ty(binding.reg) == &Ty::Page
        {
            use ir::PageField;
            let (field, ty) = match key.to_string().as_str() {
                "complete" => (PageField::Complete, Ty::Bool),
                "line" => (PageField::Line, Ty::Int(u64::MAX)),
                "start" => (PageField::Start, Ty::Length),
                "end" => (PageField::End, Ty::Length),
                _ => return Err(error("N001", key.span().byte_range())),
            };
            let dst = self.reg(ty);
            self.emit(Op::PageInfo(dst, binding.reg, field));
            return Ok(dst);
        }
        if key == "line"
            && let Ok(hit) = self.shared_name(&f.base)
            && self.ty(hit) == &Ty::Hit
        {
            let dst = self.reg(Ty::Int(u64::MAX));
            self.emit(Op::Line(dst, hit));
            return Ok(dst);
        }
        let src = self.expr(&f.base)?;
        let (_, fields) = self.unpack(src)?;
        let mut result = None;
        for (name, r) in fields {
            if *key == name {
                result = Some(r);
            } else {
                self.emit(Op::Drop(r));
            }
        }
        result.ok_or_else(|| self.err("N001"))
    }

    pub(super) fn bind_record(
        &mut self,
        p: &syn::PatStruct,
        src: Reg,
        names: &mut HashSet<String>,
    ) -> Result<()> {
        let (name, mut fields) = self.unpack(src)?;
        if p.qself.is_some()
            || !p.path.is_ident(&name)
            || p.rest.is_some()
            || fields.len() != p.fields.len()
        {
            return Err(self.err("T002"));
        }
        for f in &p.fields {
            let syn::Member::Named(key) = &f.member else {
                return Err(self.err("S001"));
            };
            let index = fields
                .iter()
                .position(|(k, _)| key == k)
                .ok_or_else(|| self.err("T002"))?;
            self.bind_part(&f.pat, fields.swap_remove(index).1, names)?;
        }
        Ok(())
    }

    pub(super) fn variant(&mut self, p: &Path, payload: Option<Reg>) -> Result<Reg> {
        let (name, key) = path(p).ok_or_else(|| self.err("S001"))?;
        let data = self
            .items
            .data(&name.to_string())
            .filter(|d| d.variants)
            .ok_or_else(|| self.err("N001"))?;
        let (i, (_, t)) = data
            .fields
            .iter()
            .enumerate()
            .find(|(_, (k, _))| key == k)
            .ok_or_else(|| self.err("N001"))?;
        let tag = match (t, payload) {
            (Some(_), Some(_)) => Tag::Variant(key.to_string()),
            (None, None) => Tag::UnitVariant(key.to_string()),
            _ => return Err(self.err("T002")),
        };
        let ty = self.construct(data, payload.into_iter().map(|r| (i, r)))?;
        let dst = self.reg(ty);
        self.emit(Op::Wrap(dst, tag, payload));
        Ok(dst)
    }

    pub(super) fn variant_pattern(&self, p: &Path, ty: &Ty, unit: bool) -> Result<(Tag, Ty)> {
        let (name, key) = path(p).ok_or_else(|| self.err("S001"))?;
        let Ty::Named(actual, types) = ty else {
            return Err(self.err("T002"));
        };
        let d = self
            .items
            .data(actual)
            .filter(|d| d.variants && name == actual)
            .ok_or_else(|| self.err("T002"))?;
        let i = d
            .fields
            .iter()
            .position(|(k, t)| key == k && t.is_none() == unit)
            .ok_or_else(|| self.err("T002"))?;
        let tag = if unit {
            Tag::UnitVariant(key.to_string())
        } else {
            Tag::Variant(key.to_string())
        };
        Ok((tag, types[i].clone()))
    }
}

impl Items<'_> {
    pub(super) fn variants(&self, name: &str) -> Option<impl Iterator<Item = Tag> + '_> {
        Some(
            self.data(name)
                .filter(|d| d.variants)?
                .fields
                .iter()
                .map(|(key, t)| {
                    if t.is_none() {
                        Tag::UnitVariant(key.clone())
                    } else {
                        Tag::Variant(key.clone())
                    }
                }),
        )
    }
}
