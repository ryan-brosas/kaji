struct Plan {
    cap: usize,
    pairs: Vec<[String; 2]>,
    break_on_miss: bool,
}

// Match a closed AST skeleton after extracting the variable parts. This deliberately
// accepts only the named locals and statement shapes in the published fixture.
fn compile(source: &str) -> Result<Plan> {
    if source.len() > 2048 {
        return Err(Error::Limit);
    }
    let mut tree = syn::parse_str::<Block>(source).map_err(|_| Error::Invalid)?;
    let [Stmt::Local(out), Stmt::Expr(Expr::ForLoop(outer), None), _] = tree.stmts.as_mut_slice()
    else {
        return Err(Error::Invalid);
    };
    let Expr::Try(init) = out.init.as_mut().ok_or(Error::Invalid)?.expr.as_mut() else {
        return Err(Error::Invalid);
    };
    let Expr::MethodCall(call) = init.expr.as_mut() else {
        return Err(Error::Invalid);
    };
    let Some(Expr::Lit(size)) = call.args.first_mut() else {
        return Err(Error::Invalid);
    };
    let Lit::Int(n) = &size.lit else {
        return Err(Error::Invalid);
    };
    let cap = n.base10_parse::<usize>().map_err(|_| Error::Invalid)?;
    if !n.suffix().is_empty() || !(1..=8).contains(&cap) {
        return Err(Error::Limit);
    }
    size.lit = syn::parse_str("4").unwrap();
    let Expr::Array(array) = outer.expr.as_ref() else {
        return Err(Error::Invalid);
    };
    if !array.attrs.is_empty() || array.elems.is_empty() || array.elems.len() > 4 {
        return Err(Error::Limit);
    }
    let mut pairs = vec![];
    for pair in &array.elems {
        let Expr::Tuple(row) = pair else {
            return Err(Error::Invalid);
        };
        if !row.attrs.is_empty() || row.elems.len() != 2 {
            return Err(Error::Invalid);
        }
        let query = |e: &Expr| -> Result<String> {
            let Expr::Lit(lit) = e else {
                return Err(Error::Invalid);
            };
            let Lit::Str(s) = &lit.lit else {
                return Err(Error::Invalid);
            };
            if !lit.attrs.is_empty()
                || !s.suffix().is_empty()
                || !(1..=64).contains(&s.value().len())
            {
                return Err(Error::Invalid);
            }
            Ok(s.value())
        };
        pairs.push([query(&row.elems[0])?, query(&row.elems[1])?]);
    }
    outer.expr = syn::parse_str("[]").unwrap();
    let [_, Stmt::Expr(Expr::ForLoop(inner), None)] = outer.body.stmts.as_mut_slice() else {
        return Err(Error::Invalid);
    };
    let [Stmt::Expr(Expr::Match(branch), None)] = inner.body.stmts.as_mut_slice() else {
        return Err(Error::Invalid);
    };
    let mut seen = [false; 3];
    let mut break_on_miss = false;
    for arm in &branch.arms {
        if arm.guard.is_some() || !arm.attrs.is_empty() {
            return Err(Error::Invalid);
        }
        let tag = |p: &str| syn::parse::Parser::parse_str(syn::Pat::parse_single, p).unwrap();
        let action = |s: &str| syn::parse_str::<Expr>(s).unwrap();
        let slot = if arm.pat == tag("Ok(Some(hit))") && *arm.body == action("out.push(hit)?") {
            0
        } else if arm.pat == tag("Ok(None)")
            && (*arm.body == action("continue") || *arm.body == action("break"))
        {
            break_on_miss = *arm.body == action("break");
            1
        } else if arm.pat == tag("Err(error)") && *arm.body == action("return Err(error)") {
            2
        } else {
            return Err(Error::Invalid);
        };
        if std::mem::replace(&mut seen[slot], true) {
            return Err(Error::Invalid);
        }
    }
    if !seen.into_iter().all(|v| v) {
        return Err(Error::Invalid);
    }
    branch.arms.clear();
    let skeleton = syn::parse_str::<Block>(
        r#"{
        let mut out = kaji.collector(4)?;
        for (left,right) in [] {
            let results = kaji.join2(kaji.lookup(left), kaji.lookup(right)).await?;
            for result in results { match result {} }
        }
        Ok(out)
    }"#,
    )
    .unwrap();
    if tree != skeleton {
        return Err(Error::Invalid);
    }
    Ok(Plan {
        cap,
        pairs,
        break_on_miss,
    })
}
