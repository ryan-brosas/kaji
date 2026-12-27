{
    let fallback = kaji.read(1).await?;
    let found = kaji.exists("fn rejects_extra_arguments").await?;
    let page = if found {
        kaji.read(28).await?
    } else {
        fallback
    };
    Ok(page)
}
