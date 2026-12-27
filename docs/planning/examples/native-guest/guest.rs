{
    let line = kaji.grep("fn rejects_extra_arguments")?;
    let page = kaji.read(line, 3)?;
    Ok(page)
}
