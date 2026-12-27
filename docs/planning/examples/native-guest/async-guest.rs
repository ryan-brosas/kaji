{
    let start = kaji.grep("fn rejects_extra_arguments").await?;
    let body = kaji.read(start, 3).await?;
    let check = kaji.grep("Some(2)").await?;
    let assertion = kaji.read(check, 1).await?;
    Ok((body, assertion))
}
